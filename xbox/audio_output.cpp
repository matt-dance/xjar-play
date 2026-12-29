// SPDX-License-Identifier: GPL-3.0-only
#include "audio_output.hpp"
#include "diagnostics.hpp"
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <mmreg.h>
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

void writeOutputFrame(const std::int16_t* in, std::uint32_t inCh,
                      std::int16_t* out, std::uint32_t outCh) noexcept {
    if (inCh == 1 && outCh == 2) {
        out[0] = in[0];
        out[1] = in[0];
        return;
    }
    if (inCh == outCh) {
        std::copy_n(in, outCh, out);
        return;
    }
    if (outCh == 2 && (inCh == 6 || inCh == 8)) {
        // Moonlight / nightjar-core channel order matches Windows SMPTE:
        // 5.1: FL(0) FR(1) C(2) LFE(3) RL(4) RR(5)
        // 7.1: FL(0) FR(1) C(2) LFE(3) RL(4) RR(5) SL(6) SR(7)
        constexpr float side = 0.7071f;
        const bool seven = (inCh == 8);
        float left = static_cast<float>(in[0]) + side * static_cast<float>(in[2]) +
                     side * static_cast<float>(in[4]);
        float right = static_cast<float>(in[1]) + side * static_cast<float>(in[2]) +
                      side * static_cast<float>(in[5]);
        if (seven) {
            left += side * static_cast<float>(in[6]);
            right += side * static_cast<float>(in[7]);
        }
        const float scale = 1.0f / (1.0f + side * (seven ? 3.0f : 2.0f));
        out[0] = static_cast<std::int16_t>(std::clamp(left * scale, -32768.0f, 32767.0f));
        out[1] = static_cast<std::int16_t>(std::clamp(right * scale, -32768.0f, 32767.0f));
        return;
    }
    std::fill_n(out, outCh, static_cast<std::int16_t>(0));
    const std::uint32_t copy = std::min(inCh, outCh);
    std::copy_n(in, copy, out);
}
} // namespace

void AudioOutput::ensureEngineLocked() noexcept {
    if (engine_) return;
    // If init() is invoked from a Rust worker thread where WinRT/COM was not initialized, initialize MTA first.
    try {
        winrt::init_apartment(winrt::apartment_type::multi_threaded);
    } catch (const winrt::hresult_error&) {
        // Already initialized on this thread (e.g. CoreWindow UI thread STA).
    }
    HRESULT hr = XAudio2Create(engine_.put(), 0, XAUDIO2_DEFAULT_PROCESSOR);
    if (FAILED(hr)) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO XAudio2Create failed hr=0x%08lx",
            static_cast<unsigned long>(hr));
        xjar::logNote(note);
        engine_ = nullptr;
        return;
    }
    hr = engine_->CreateMasteringVoice(&master_, 2, 48000);
    if (SUCCEEDED(hr)) {
        masterChannels_ = 2;
        masterSampleRate_ = 48000;
        xjar::logNote("AUDIO XAudio2 engine ready (48000 Hz, 2 ch master)");
    } else {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO CreateMasteringVoice(2,48000) failed hr=0x%08lx",
            static_cast<unsigned long>(hr));
        xjar::logNote(note);
        master_ = nullptr;
        masterChannels_ = 0;
        masterSampleRate_ = 0;
    }
}

bool AudioOutput::ensureMasteringVoiceLocked(std::uint32_t sampleRate, std::uint32_t desiredCh,
                                             std::uint32_t& outCh) noexcept {
    if (!engine_) return false;
    const std::uint32_t wantCh = (desiredCh > 2) ? desiredCh : 2u;
    if (master_ && masterChannels_ == wantCh && masterSampleRate_ == sampleRate) {
        outCh = wantCh;
        return true;
    }
    // Keep existing UI-thread 48 kHz stereo mastering voice intact for stereo/mono streams.
    if (wantCh == 2 && master_ && masterChannels_ == 2 && masterSampleRate_ == 48000 && sampleRate == 48000) {
        outCh = 2;
        return true;
    }

    // Try desired surround/rate mastering voice; fall back cleanly to 2 ch @ 48 kHz with downmix.
    if (master_) {
        master_->DestroyVoice();
        master_ = nullptr;
        masterChannels_ = 0;
        masterSampleRate_ = 0;
    }
    HRESULT hr = engine_->CreateMasteringVoice(&master_, wantCh, sampleRate);
    if (SUCCEEDED(hr)) {
        masterChannels_ = wantCh;
        masterSampleRate_ = sampleRate;
        outCh = wantCh;
        return true;
    }
    char note[128];
    std::snprintf(note, sizeof(note),
        "AUDIO surround master (%u ch, %u Hz) failed hr=0x%08lx; falling back to 2 ch stereo downmix",
        wantCh, sampleRate, static_cast<unsigned long>(hr));
    xjar::logNote(note);

    hr = engine_->CreateMasteringVoice(&master_, 2, 48000);
    if (SUCCEEDED(hr)) {
        masterChannels_ = 2;
        masterSampleRate_ = 48000;
        outCh = 2;
        return true;
    }
    std::snprintf(note, sizeof(note), "AUDIO fallback master (2 ch, 48000 Hz) failed hr=0x%08lx",
        static_cast<unsigned long>(hr));
    xjar::logNote(note);
    return false;
}

void AudioOutput::initEngine() {
    std::lock_guard guard(decodeLock_);
    ensureEngineLocked();
}

void AudioOutput::suspend() noexcept {
    stop();
    std::lock_guard guard(decodeLock_);
    if (engine_) engine_->StopEngine();
}

void AudioOutput::resume() noexcept {
    std::lock_guard guard(decodeLock_);
    if (engine_) (void)engine_->StartEngine();
}

void AudioOutput::shutdown() noexcept {
    stop();
    std::lock_guard guard(decodeLock_);
    if (master_) {
        master_->DestroyVoice();
        master_ = nullptr;
        masterChannels_ = 0;
        masterSampleRate_ = 0;
    }
    engine_ = nullptr;
}

bool AudioOutput::init(const XjarAudioConfig& config) {
    stop();
    std::lock_guard guard(decodeLock_);

    sampleRate_ = config.sample_rate ? config.sample_rate : 48000u;
    inputChannels_ = std::clamp(config.channels, 1u, kMaxChannels);
    samplesPerFrame_ = std::clamp(config.samples_per_frame ? config.samples_per_frame : 240u,
                                  120u, kMaxDecodeFrames);
    const int streams = config.streams ? static_cast<int>(config.streams) : 1;
    const int coupled = static_cast<int>(config.coupled_streams);

    int err = OPUS_OK;
    opus_ = opus_multistream_decoder_create(
        static_cast<opus_int32>(sampleRate_),
        static_cast<int>(inputChannels_),
        streams,
        coupled,
        config.channel_mapping,
        &err);
    if (!opus_ || err != OPUS_OK) {
        char note[192];
        std::snprintf(note, sizeof(note),
            "AUDIO opus_multistream_decoder_create failed err=%d rate=%u ch=%u s=%d cs=%d map=[%u,%u,%u,%u,%u,%u,%u,%u]",
            err, sampleRate_, inputChannels_, streams, coupled,
            config.channel_mapping[0], config.channel_mapping[1],
            config.channel_mapping[2], config.channel_mapping[3],
            config.channel_mapping[4], config.channel_mapping[5],
            config.channel_mapping[6], config.channel_mapping[7]);
        xjar::logNote(note);
        if (opus_) {
            opus_multistream_decoder_destroy(opus_);
            opus_ = nullptr;
        }
        return false;
    }

    ensureEngineLocked();
    std::uint32_t outCh = 2;
    if (!engine_ || !ensureMasteringVoiceLocked(sampleRate_, inputChannels_, outCh)) {
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
        return false;
    }
    outputChannels_ = outCh;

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

    HRESULT hr = engine_->CreateSourceVoice(
        &voice_, reinterpret_cast<const WAVEFORMATEX*>(&wf), XAUDIO2_VOICE_NOPITCH, 1.0f, this);
    if (FAILED(hr) || !voice_) {
        char note[128];
        std::snprintf(note, sizeof(note), "AUDIO CreateSourceVoice failed hr=0x%08lx rate=%u out=%u ch",
            static_cast<unsigned long>(hr), sampleRate_, outputChannels_);
        xjar::logNote(note);
        voice_ = nullptr;
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
        return false;
    }

    {
        std::lock_guard qg(queueLock_);
        ring_.assign(static_cast<std::size_t>(kCapacityFrames) * outputChannels_, 0);
        decodeBuf_.assign(static_cast<std::size_t>(kMaxDecodeFrames) * inputChannels_, 0);
        resetQueueLocked();
        packetFrames_ = samplesPerFrame_;
    }

    firstPacketLogged_.store(false, std::memory_order_relaxed);
    decodeErrors_.store(0, std::memory_order_relaxed);
    voiceErrors_.store(0, std::memory_order_relaxed);
    running_.store(true, std::memory_order_release);

    // Pre-submit all pull-model silence blocks before Start() so XAudio2 drives a seamless callback pump.
    for (unsigned i = 0; i < kBlocks; ++i) {
        submitBlock(i);
    }
    (void)engine_->StartEngine();
    hr = voice_->Start(0);
    if (FAILED(hr)) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO voice Start failed hr=0x%08lx",
            static_cast<unsigned long>(hr));
        xjar::logNote(note);
        running_.store(false, std::memory_order_release);
        voice_->Stop(0);
        voice_->FlushSourceBuffers();
        voice_->DestroyVoice();
        voice_ = nullptr;
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
        return false;
    }

    char note[128];
    std::snprintf(note, sizeof(note),
        "AUDIO started %u Hz in=%u out=%u ch (%d/%d streams) spf=%u",
        sampleRate_, inputChannels_, outputChannels_, streams, coupled, samplesPerFrame_);
    xjar::logNote(note);
    return true;
}

void AudioOutput::resetQueueLocked() noexcept {
    read_ = 0;
    used_ = 0;
    targetFrames_ = kBaseTargetFrames;
    packetFrames_ = samplesPerFrame_;
    cleanFrames_ = 0;
    droppedFrames_ = 0;
    underruns_ = 0;
    primed_ = false;
}

void AudioOutput::pushPcmLocked(const std::int16_t* pcm, unsigned frames) noexcept {
    if (!pcm || !frames || frames > kCapacityFrames || ring_.empty()) return;
    packetFrames_ = frames;
    const unsigned limit = std::min(kCapacityFrames, std::max(targetFrames_ * 2u, frames));
    if (used_ + frames > limit) {
        const unsigned excess = used_ + frames - limit;
        read_ = (read_ + excess) % kCapacityFrames;
        used_ -= excess;
        droppedFrames_ += excess;
    }
    for (unsigned i = 0; i < frames; ++i) {
        std::int16_t* dst = ring_.data() + static_cast<std::size_t>((read_ + used_ + i) % kCapacityFrames) * outputChannels_;
        writeOutputFrame(pcm + static_cast<std::size_t>(i) * inputChannels_, inputChannels_, dst, outputChannels_);
    }
    used_ += frames;
}

void AudioOutput::popBlockLocked(std::int16_t* out) noexcept {
    const std::size_t samples = static_cast<std::size_t>(kBlockFrames) * outputChannels_;
    std::fill_n(out, samples, static_cast<std::int16_t>(0));
    if (ring_.empty()) return;
    if (!primed_) {
        const unsigned primeAt = std::min(
            std::min(kCapacityFrames, std::max(targetFrames_ * 2u, packetFrames_)),
            targetFrames_ + packetFrames_);
        if (used_ >= primeAt) {
            primed_ = true;
        }
    }
    if (!primed_) return;

    const unsigned count = std::min(used_, kBlockFrames);
    for (unsigned i = 0; i < count; ++i) {
        const std::int16_t* src = ring_.data() + static_cast<std::size_t>((read_ + i) % kCapacityFrames) * outputChannels_;
        std::copy_n(src, outputChannels_, out + static_cast<std::size_t>(i) * outputChannels_);
    }
    read_ = (read_ + count) % kCapacityFrames;
    used_ -= count;
    if (count < kBlockFrames) {
        primed_ = false;
        cleanFrames_ = 0;
        ++underruns_;
        targetFrames_ = std::min(kMaxTargetFrames, targetFrames_ + kBaseTargetFrames);
    } else if (targetFrames_ > kBaseTargetFrames) {
        cleanFrames_ += kBlockFrames;
        if (cleanFrames_ >= kRecoverFrames) {
            targetFrames_ = std::max(kBaseTargetFrames, targetFrames_ - kBaseTargetFrames);
            cleanFrames_ = 0;
        }
    }
}

void AudioOutput::submitBlock(unsigned index) noexcept {
    if (!running_.load(std::memory_order_acquire) || !voice_ || index >= kBlocks) return;
    std::int16_t* dst = blocks_[index].data();
    UINT32 bytes = 0;
    {
        std::lock_guard qg(queueLock_);
        popBlockLocked(dst);
        bytes = static_cast<UINT32>(kBlockFrames * outputChannels_ * sizeof(std::int16_t));
    }
    XAUDIO2_BUFFER buffer{};
    buffer.AudioBytes = bytes;
    buffer.pAudioData = reinterpret_cast<const BYTE*>(dst);
    buffer.pContext = reinterpret_cast<void*>(static_cast<std::uintptr_t>(index));
    const HRESULT hr = voice_->SubmitSourceBuffer(&buffer);
    if (FAILED(hr)) {
        const unsigned count = voiceErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (count <= 5 || count % 500 == 0) {
            char note[96];
            std::snprintf(note, sizeof(note), "AUDIO SubmitSourceBuffer failed hr=0x%08lx count=%u",
                static_cast<unsigned long>(hr), count);
            xjar::logNote(note);
        }
    }
}

void AudioOutput::playPacket(const std::uint8_t* opusData, std::size_t len) {
    if (!running_.load(std::memory_order_acquire)) return;
    std::lock_guard guard(decodeLock_);
    if (!opus_ || !voice_ || decodeBuf_.empty()) return;

    const int frameSize = static_cast<int>(samplesPerFrame_);
    const int decoded = opus_multistream_decode(
        opus_,
        opusData,
        opusData ? static_cast<opus_int32>(len) : 0,
        decodeBuf_.data(),
        opusData ? static_cast<int>(kMaxDecodeFrames) : frameSize,
        0);
    if (decoded <= 0) {
        const unsigned count = decodeErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (count <= 5 || count % 500 == 0) {
            char note[112];
            std::snprintf(note, sizeof(note), "AUDIO opus decode err=%d len=%zu plc=%d count=%u",
                decoded, len, opusData == nullptr ? 1 : 0, count);
            xjar::logNote(note);
        }
        return;
    }

    if (!firstPacketLogged_.exchange(true, std::memory_order_relaxed)) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO first packet decoded=%d frames bytes=%zu",
            decoded, len);
        xjar::logNote(note);
    }

    std::lock_guard qg(queueLock_);
    pushPcmLocked(decodeBuf_.data(), static_cast<unsigned>(decoded));
}

void AudioOutput::OnBufferEnd(void* context) noexcept {
    if (running_.load(std::memory_order_acquire)) {
        submitBlock(static_cast<unsigned>(reinterpret_cast<std::uintptr_t>(context)));
    }
}

void AudioOutput::OnVoiceError(void*, HRESULT hr) noexcept {
    const unsigned count = voiceErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
    if (count <= 5 || count % 500 == 0) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO OnVoiceError hr=0x%08lx count=%u",
            static_cast<unsigned long>(hr), count);
        xjar::logNote(note);
    }
}

void AudioOutput::stop() {
    running_.store(false, std::memory_order_release);
    std::lock_guard guard(decodeLock_);
    if (voice_) {
        voice_->Stop(0);
        voice_->FlushSourceBuffers();
        voice_->DestroyVoice(); // blocks until any in-flight OnBufferEnd returns
        voice_ = nullptr;
    }
    if (opus_) {
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
    }
    {
        std::lock_guard qg(queueLock_);
        if (underruns_ || droppedFrames_) {
            char note[112];
            std::snprintf(note, sizeof(note), "AUDIO stopped underruns=%u dropped_frames=%u target_frames=%u",
                underruns_, droppedFrames_, targetFrames_);
            xjar::logNote(note);
        }
        resetQueueLocked();
    }
}
