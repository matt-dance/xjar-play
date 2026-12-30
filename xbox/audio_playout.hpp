// SPDX-License-Identifier: GPL-3.0-only
// Platform-independent audio playout logic, tested on any host by tests/audio_playout_test.cpp.
#pragma once
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace xjar::audio {

inline constexpr unsigned kMaxChannels = 8;

// Copies one interleaved frame, downmixing 5.1 / 7.1 to stereo when the output is stereo.
// Channel order: FL FR C LFE RL RR [SL SR].
inline void writeOutputFrame(const std::int16_t* in, unsigned inCh, std::int16_t* out, unsigned outCh) noexcept {
    if (inCh == outCh) {
        std::copy_n(in, outCh, out);
        return;
    }
    if (inCh == 1 && outCh == 2) {
        out[0] = out[1] = in[0];
        return;
    }
    if (outCh == 2 && (inCh == 6 || inCh == 8)) {
        constexpr float side = 0.7071f;
        const bool seven = inCh == 8;
        float left = in[0] + side * in[2] + side * in[4];
        float right = in[1] + side * in[2] + side * in[5];
        if (seven) {
            left += side * in[6];
            right += side * in[7];
        }
        const float scale = 1.0f / (1.0f + side * (seven ? 3.0f : 2.0f));
        out[0] = static_cast<std::int16_t>(std::clamp(left * scale, -32768.0f, 32767.0f));
        out[1] = static_cast<std::int16_t>(std::clamp(right * scale, -32768.0f, 32767.0f));
        return;
    }
    std::fill_n(out, outCh, static_cast<std::int16_t>(0));
    std::copy_n(in, std::min(inCh, outCh), out);
}

// Low-latency jitter buffer between the network thread (push) and the audio device (pop).
// Not thread-safe: the caller holds one lock around both.
class PlayoutQueue {
public:
    static constexpr unsigned kBlockFrames = 240;      // 5 ms @ 48 kHz, one Opus packet
    static constexpr unsigned kCapacityFrames = 9600;  // 200 ms
    static constexpr unsigned kBaseTargetFrames = 480; // 10 ms initial jitter target
    static constexpr unsigned kMaxTargetFrames = 1920; // 40 ms adaptive ceiling
    static constexpr unsigned kRecoverFrames = 48000 * 15;
    static constexpr unsigned kBlendFrames = 64;       // 1.3 ms, hides the step at a gap or skip

    void open(unsigned inputChannels, unsigned outputChannels, unsigned packetFrames) {
        inCh_ = std::clamp(inputChannels, 1u, kMaxChannels);
        outCh_ = std::clamp(outputChannels, 1u, kMaxChannels);
        packetFrames_ = packetFrames;
        ring_.assign(static_cast<std::size_t>(kCapacityFrames) * outCh_, 0);
        read_ = used_ = cleanFrames_ = dropped_ = underruns_ = primes_ = blendLeft_ = 0;
        target_ = kBaseTargetFrames;
        primed_ = false;
        last_.fill(0);
    }

    void push(const std::int16_t* pcm, unsigned frames) noexcept {
        if (!pcm || !frames || frames > kCapacityFrames || ring_.empty()) return;
        packetFrames_ = frames;
        const unsigned limit = std::min(kCapacityFrames, std::max(target_ * 2u, frames));
        if (used_ + frames > limit) {
            const unsigned excess = used_ + frames - limit;
            read_ = (read_ + excess) % kCapacityFrames;
            used_ -= excess;
            dropped_ += excess;
            blendLeft_ = kBlendFrames;
        }
        for (unsigned i = 0; i < frames; ++i) {
            writeOutputFrame(pcm + static_cast<std::size_t>(i) * inCh_, inCh_, at(used_ + i), outCh_);
        }
        used_ += frames;
    }

    // Always fills exactly kBlockFrames frames.
    void pop(std::int16_t* out) noexcept {
        if (!primed_ && !ring_.empty()) {
            const unsigned primeAt = std::min(std::max(target_ * 2u, packetFrames_), target_ + packetFrames_);
            if (used_ >= std::min(kCapacityFrames, primeAt)) {
                primed_ = true;
                ++primes_;
                blendLeft_ = kBlendFrames;
            }
        }
        const unsigned count = primed_ ? std::min(used_, kBlockFrames) : 0;
        for (unsigned i = 0; i < count; ++i) {
            const std::int16_t* src = at(i);
            std::int16_t* dst = out + static_cast<std::size_t>(i) * outCh_;
            for (unsigned c = 0; c < outCh_; ++c) {
                dst[c] = blendLeft_ ? mix(last_[c], src[c], kBlendFrames - blendLeft_) : src[c];
            }
            // Blending always starts from the last sample heard, so last_ holds still meanwhile.
            if (!blendLeft_ || --blendLeft_ == 0) std::copy_n(dst, outCh_, last_.begin());
        }
        if (count < kBlockFrames) decayToSilence(out, count);
        read_ = (read_ + count) % kCapacityFrames;
        used_ -= count;
        if (!primed_) return;
        if (count < kBlockFrames) {
            primed_ = false;
            cleanFrames_ = 0;
            ++underruns_;
            target_ = std::min(kMaxTargetFrames, target_ + kBaseTargetFrames);
        } else if (target_ > kBaseTargetFrames) {
            cleanFrames_ += kBlockFrames;
            if (cleanFrames_ >= kRecoverFrames) {
                target_ = std::max(kBaseTargetFrames, target_ - kBaseTargetFrames);
                cleanFrames_ = 0;
            }
        }
    }

    bool primed() const noexcept { return primed_; }
    unsigned used() const noexcept { return used_; }
    unsigned target() const noexcept { return target_; }
    unsigned dropped() const noexcept { return dropped_; }
    unsigned underruns() const noexcept { return underruns_; }
    unsigned primes() const noexcept { return primes_; }

private:
    std::int16_t* at(unsigned offset) noexcept {
        return ring_.data() + static_cast<std::size_t>((read_ + offset) % kCapacityFrames) * outCh_;
    }

    static std::int16_t mix(int from, int to, unsigned step) noexcept {
        return static_cast<std::int16_t>(from + (to - from) * static_cast<int>(step) / static_cast<int>(kBlendFrames));
    }

    void decayToSilence(std::int16_t* out, unsigned from) noexcept {
        if (from > 0) std::copy_n(out + static_cast<std::size_t>(from - 1) * outCh_, outCh_, last_.begin());
        for (unsigned i = from; i < kBlockFrames; ++i) {
            const unsigned step = std::min(i - from + 1, kBlendFrames);
            for (unsigned c = 0; c < outCh_; ++c) {
                out[static_cast<std::size_t>(i) * outCh_ + c] = mix(last_[c], 0, step);
            }
        }
        std::copy_n(out + static_cast<std::size_t>(kBlockFrames - 1) * outCh_, outCh_, last_.begin());
        blendLeft_ = 0;
    }

    std::vector<std::int16_t> ring_;
    std::array<std::int16_t, kMaxChannels> last_{};
    unsigned inCh_ = 2, outCh_ = 2;
    unsigned read_ = 0, used_ = 0, target_ = kBaseTargetFrames, packetFrames_ = kBlockFrames;
    unsigned cleanFrames_ = 0, dropped_ = 0, underruns_ = 0, primes_ = 0, blendLeft_ = 0;
    bool primed_ = false;
};

// Decides when the audio device has to be reopened: it was reported lost, it never opened, or it
// stopped asking for blocks. Retries back off so a device that stays away costs nothing.
class OutputWatchdog {
public:
    static constexpr std::uint64_t kStallUs = 500'000;
    static constexpr std::uint64_t kFirstRetryUs = 250'000;
    static constexpr std::uint64_t kMaxRetryUs = 8'000'000;

    // The stream begins, or the device was just reopened (`callbacks` as counted so far).
    void opened(std::uint64_t callbacks, std::uint64_t nowUs) noexcept {
        callbacks_ = callbacks;
        progressAtUs_ = nowUs;
    }

    void reset(std::uint64_t callbacks, std::uint64_t nowUs) noexcept {
        opened(callbacks, nowUs);
        retryAtUs_ = 0;
        retryUs_ = kFirstRetryUs;
        healthy_ = false;
    }

    // Whether to reopen the device now. `lost`: reported lost or not open at all.
    bool shouldReopen(bool lost, std::uint64_t callbacks, std::uint64_t nowUs) noexcept {
        if (callbacks != callbacks_) {
            callbacks_ = callbacks;
            progressAtUs_ = nowUs;
            if (!lost) {
                healthy_ = true;
                retryUs_ = kFirstRetryUs;
            }
        }
        if (!lost && nowUs - progressAtUs_ < kStallUs) return false;
        healthy_ = false;
        if (nowUs < retryAtUs_) return false;
        retryAtUs_ = nowUs + retryUs_;
        retryUs_ = std::min(retryUs_ * 2, kMaxRetryUs);
        return true;
    }

    // The device is open and has asked for audio since.
    bool healthy() const noexcept { return healthy_; }

private:
    std::uint64_t callbacks_ = 0, progressAtUs_ = 0, retryAtUs_ = 0, retryUs_ = kFirstRetryUs;
    bool healthy_ = false;
};

} // namespace xjar::audio
