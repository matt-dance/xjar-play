// SPDX-License-Identifier: GPL-3.0-only
#include "audio_output.hpp"
#include "diagnostics.hpp"
#include <algorithm>
#include <cstdarg>
#include <cstdio>
#include <mmreg.h>
#include <new>
#include <opus/opus_multistream.h>

namespace {
DWORD channelMaskFor(std::uint32_t channels) noexcept {
    switch (channels) {
        case 6:
            return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER |
                   SPEAKER_LOW_FREQUENCY | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
        case 8:
            return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER |
                   SPEAKER_LOW_FREQUENCY | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT |
                   SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;
        default:
            return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
    }
}

void note(const char* format, ...) noexcept {
    char line[288];
    va_list args;
    va_start(args, format);
    std::vsnprintf(line, sizeof(line), format, args);
    va_end(args);
    xjar::logNote(line);
}

// The first few of a repeating error, then one in 500.
bool worthLogging(unsigned count) noexcept { return count <= 5 || count % 500 == 0; }

// nightjar-core's worker threads have no COM apartment until they join the MTA here.
void ensureComInitialized() noexcept {
    try {
        winrt::init_apartment(winrt::apartment_type::multi_threaded);
    } catch (const winrt::hresult_error&) {
        // This thread already has an apartment.
    }
}
} // namespace

bool AudioOutput::init(const XjarAudioConfig& config) {
    stop();
    std::lock_guard guard(streamLock_);

    sampleRate_ = config.sample_rate ? config.sample_rate : 48000u;
    inputChannels_ = std::clamp(config.channels, 1u, kMaxChannels);
    samplesPerFrame_ = std::clamp(config.samples_per_frame ? config.samples_per_frame : 240u,
                                  120u, kMaxDecodeFrames);
    const int streams = config.streams ? static_cast<int>(config.streams) : 1;
    const int coupled = static_cast<int>(config.coupled_streams);

    int err = OPUS_OK;
    opus_ = opus_multistream_decoder_create(
        static_cast<opus_int32>(sampleRate_), static_cast<int>(inputChannels_),
        streams, coupled, config.channel_mapping, &err);
    if (!opus_ || err != OPUS_OK) {
        const auto* m = config.channel_mapping;
        note("AUDIO opus_multistream_decoder_create failed err=%d rate=%u ch=%u s=%d cs=%d map=[%u,%u,%u,%u,%u,%u,%u,%u]",
            err, sampleRate_, inputChannels_, streams, coupled, m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7]);
        if (opus_) opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
        return false;
    }
    decodeBuf_.assign(static_cast<std::size_t>(kMaxDecodeFrames) * inputChannels_, 0);

    packetsDecoded_.store(0, std::memory_order_relaxed);
    audiblePackets_.store(0, std::memory_order_relaxed);
    callbacksEnded_.store(0, std::memory_order_relaxed);
    voiceErrors_.store(0, std::memory_order_relaxed);
    deviceLost_.store(false, std::memory_order_release);
    maxPeak_ = decodeErrors_ = reopens_ = 0;

    const bool opened = openOutputLocked();
    const auto now = xjar::clockUs();
    lastHealthLogUs_ = now;
    watchdog_.reset(callbacksEnded_.load(std::memory_order_relaxed), now);
    playing_.store(false, std::memory_order_relaxed);
    note("AUDIO %s %u Hz in=%u out=%u ch (%d/%d streams) spf=%u",
        opened ? "started" : "waiting for a device,", sampleRate_, inputChannels_, outputChannels_,
        streams, coupled, samplesPerFrame_);
    return true;
}

bool AudioOutput::openOutputLocked() noexcept {
    ensureComInitialized();
    HRESULT hr = XAudio2Create(engine_.put(), 0, XAUDIO2_DEFAULT_PROCESSOR);
    if (SUCCEEDED(hr)) hr = engine_->RegisterForCallbacks(this);
    if (FAILED(hr)) {
        note("AUDIO XAudio2Create failed hr=0x%08lx", static_cast<unsigned long>(hr));
        closeOutputLocked();
        return false;
    }

    outputChannels_ = inputChannels_ > 2 ? inputChannels_ : 2u;
    hr = engine_->CreateMasteringVoice(&master_, outputChannels_, sampleRate_);
    if (FAILED(hr) && outputChannels_ > 2) {
        note("AUDIO surround output (%u ch) failed hr=0x%08lx; mixing down to stereo",
            outputChannels_, static_cast<unsigned long>(hr));
        master_ = nullptr;
        outputChannels_ = 2;
        hr = engine_->CreateMasteringVoice(&master_, outputChannels_, sampleRate_);
    }
    if (FAILED(hr)) {
        note("AUDIO CreateMasteringVoice failed hr=0x%08lx rate=%u ch=%u",
            static_cast<unsigned long>(hr), sampleRate_, outputChannels_);
        master_ = nullptr;
        closeOutputLocked();
        return false;
    }

    WAVEFORMATEXTENSIBLE wf{};
    wf.Format.wFormatTag = outputChannels_ > 2 ? WAVE_FORMAT_EXTENSIBLE : WAVE_FORMAT_PCM;
    wf.Format.nChannels = static_cast<WORD>(outputChannels_);
    wf.Format.nSamplesPerSec = sampleRate_;
    wf.Format.wBitsPerSample = 16;
    wf.Format.nBlockAlign = static_cast<WORD>(outputChannels_ * 2);
    wf.Format.nAvgBytesPerSec = sampleRate_ * wf.Format.nBlockAlign;
    if (outputChannels_ > 2) {
        wf.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
        wf.Samples.wValidBitsPerSample = 16;
        wf.dwChannelMask = channelMaskFor(outputChannels_);
        wf.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    }
    hr = engine_->CreateSourceVoice(
        &voice_, reinterpret_cast<const WAVEFORMATEX*>(&wf), XAUDIO2_VOICE_NOPITCH, 1.0f, this);
    if (FAILED(hr)) {
        note("AUDIO CreateSourceVoice failed hr=0x%08lx rate=%u ch=%u",
            static_cast<unsigned long>(hr), sampleRate_, outputChannels_);
        voice_ = nullptr;
        closeOutputLocked();
        return false;
    }

    try {
        std::lock_guard qg(queueLock_);
        queue_.open(inputChannels_, outputChannels_, samplesPerFrame_);
    } catch (const std::bad_alloc&) {
        closeOutputLocked();
        return false;
    }
    // Every block is queued before Start(), so each OnBufferEnd() finds the next one waiting.
    pumping_.store(true, std::memory_order_release);
    for (unsigned i = 0; i < kBlocks; ++i) submitBlock(i);
    hr = voice_->Start(0);
    if (FAILED(hr)) {
        note("AUDIO voice Start failed hr=0x%08lx", static_cast<unsigned long>(hr));
        closeOutputLocked();
        return false;
    }
    return true;
}

void AudioOutput::closeOutputLocked() noexcept {
    pumping_.store(false, std::memory_order_release);
    playing_.store(false, std::memory_order_relaxed);
    if (voice_) {
        voice_->Stop(0);
        voice_->FlushSourceBuffers();
        voice_->DestroyVoice(); // blocks until any in-flight OnBufferEnd returns
        voice_ = nullptr;
    }
    if (master_) {
        master_->DestroyVoice();
        master_ = nullptr;
    }
    if (engine_) {
        engine_->UnregisterForCallbacks(this);
        engine_ = nullptr;
    }
}

void AudioOutput::serviceOutputLocked(std::uint64_t nowUs) noexcept {
    const bool lost = deviceLost_.load(std::memory_order_acquire) || !voice_;
    if (watchdog_.shouldReopen(lost, callbacksEnded_.load(std::memory_order_relaxed), nowUs)) {
        ++reopens_;
        logSummaryLocked(lost ? "device lost, reopening:" : "device stalled, reopening:");
        closeOutputLocked();
        deviceLost_.store(false, std::memory_order_release);
        if (openOutputLocked()) note("AUDIO reopened out=%u ch", outputChannels_);
        watchdog_.opened(callbacksEnded_.load(std::memory_order_relaxed), xjar::clockUs());
    }
    playing_.store(watchdog_.healthy(), std::memory_order_relaxed);
}

void AudioOutput::submitBlock(unsigned index) noexcept {
    if (!pumping_.load(std::memory_order_acquire) || !voice_ || index >= kBlocks) return;
    std::int16_t* pcm = blocks_[index].data();
    {
        std::lock_guard qg(queueLock_);
        queue_.pop(pcm);
    }
    XAUDIO2_BUFFER buffer{};
    buffer.AudioBytes = static_cast<UINT32>(kBlockFrames * outputChannels_ * sizeof(std::int16_t));
    buffer.pAudioData = reinterpret_cast<const BYTE*>(pcm);
    buffer.pContext = reinterpret_cast<void*>(static_cast<std::uintptr_t>(index));
    const HRESULT hr = voice_->SubmitSourceBuffer(&buffer);
    if (FAILED(hr)) {
        const unsigned count = voiceErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (worthLogging(count)) {
            note("AUDIO SubmitSourceBuffer failed hr=0x%08lx count=%u", static_cast<unsigned long>(hr), count);
        }
    }
}

void AudioOutput::playPacket(const std::uint8_t* opusData, std::size_t len) {
    std::lock_guard guard(streamLock_);
    if (!opus_) return;
    const auto now = xjar::clockUs();
    serviceOutputLocked(now);

    const int decoded = opus_multistream_decode(
        opus_, opusData, opusData ? static_cast<opus_int32>(len) : 0, decodeBuf_.data(),
        static_cast<int>(opusData ? kMaxDecodeFrames : samplesPerFrame_), 0);
    if (decoded <= 0) {
        if (worthLogging(++decodeErrors_)) {
            note("AUDIO opus decode err=%d len=%zu plc=%d count=%u", decoded, len, opusData ? 0 : 1, decodeErrors_);
        }
        return;
    }

    if (opusData) {
        int low = 0, high = 0;
        const std::size_t samples = static_cast<std::size_t>(decoded) * inputChannels_;
        for (std::size_t i = 0; i < samples; ++i) {
            low = std::min<int>(low, decodeBuf_[i]);
            high = std::max<int>(high, decodeBuf_[i]);
        }
        const auto peak = static_cast<unsigned>(std::max(-low, high));
        maxPeak_ = std::max(maxPeak_, peak);
        const auto total = packetsDecoded_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (total == 1) note("AUDIO first packet decoded=%d frames bytes=%zu peak=%u", decoded, len, peak);
        if (peak > kAudiblePeak && audiblePackets_.fetch_add(1, std::memory_order_relaxed) == 0) {
            note("AUDIO first audible packet peak=%u after=%llu total", peak, static_cast<unsigned long long>(total));
        }
    }

    if (voice_) {
        std::lock_guard qg(queueLock_);
        queue_.push(decodeBuf_.data(), static_cast<unsigned>(decoded));
    }
    if (now - lastHealthLogUs_ >= 10'000'000ULL) {
        lastHealthLogUs_ = now;
        logSummaryLocked("health");
    }
}

void AudioOutput::logSummaryLocked(const char* what) noexcept {
    unsigned used = 0, primes = 0, underruns = 0, dropped = 0, target = 0;
    {
        std::lock_guard qg(queueLock_);
        used = queue_.used();
        primes = queue_.primes();
        underruns = queue_.underruns();
        dropped = queue_.dropped();
        target = queue_.target();
    }
    note("AUDIO %s decoded=%llu audible=%llu peak=%u cb_end=%llu primed=%u used=%u underruns=%u drops=%u target=%u dec_err=%u voice_err=%u reopens=%u",
        what,
        static_cast<unsigned long long>(packetsDecoded_.load(std::memory_order_relaxed)),
        static_cast<unsigned long long>(audiblePackets_.load(std::memory_order_relaxed)),
        maxPeak_,
        static_cast<unsigned long long>(callbacksEnded_.load(std::memory_order_relaxed)),
        primes, used, underruns, dropped, target, decodeErrors_,
        voiceErrors_.load(std::memory_order_relaxed), reopens_);
}

AudioOutput::Status AudioOutput::status() const noexcept {
    return {
        packetsDecoded_.load(std::memory_order_relaxed),
        audiblePackets_.load(std::memory_order_relaxed),
        playing_.load(std::memory_order_relaxed),
    };
}

void AudioOutput::OnBufferEnd(void* context) noexcept {
    callbacksEnded_.fetch_add(1, std::memory_order_relaxed);
    submitBlock(static_cast<unsigned>(reinterpret_cast<std::uintptr_t>(context)));
}

void AudioOutput::OnVoiceError(void*, HRESULT hr) noexcept {
    const unsigned count = voiceErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
    if (worthLogging(count)) note("AUDIO OnVoiceError hr=0x%08lx count=%u", static_cast<unsigned long>(hr), count);
}

void AudioOutput::OnCriticalError(HRESULT hr) noexcept {
    note("AUDIO OnCriticalError hr=0x%08lx", static_cast<unsigned long>(hr));
    deviceLost_.store(true, std::memory_order_release);
}

void AudioOutput::stop() {
    std::lock_guard guard(streamLock_);
    if (opus_) logSummaryLocked("stopped");
    closeOutputLocked();
    if (opus_) {
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
    }
}
