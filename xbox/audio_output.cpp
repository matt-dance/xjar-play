// SPDX-License-Identifier: GPL-3.0-only
#include "audio_output.hpp"
#include "diagnostics.hpp"
#include <algorithm>
#include <cstdio>
#include <mmreg.h>
#include <opus/opus_multistream.h>

namespace {
DWORD channelMaskFor(std::uint32_t channels) noexcept {
    switch (channels) {
        case 6: return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER |
                       SPEAKER_LOW_FREQUENCY | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
        case 8: return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER |
                       SPEAKER_LOW_FREQUENCY | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT |
                       SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;
        default: return SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
    }
}
} // namespace

bool AudioOutput::init(const XjarAudioConfig& config) {
    stop();
    std::lock_guard guard(lock_);

    const std::uint32_t sampleRate = config.sample_rate ? config.sample_rate : 48000;
    channels_ = std::clamp(config.channels, 1u, kMaxChannels);
    samplesPerFrame_ = std::clamp(config.samples_per_frame ? config.samples_per_frame : 240u,
                                  120u, kMaxSamplesPerFrame);
    const int streams = config.streams ? static_cast<int>(config.streams) : 1;
    const int coupled = static_cast<int>(config.coupled_streams);

    int err = OPUS_OK;
    opus_ = opus_multistream_decoder_create(
        static_cast<opus_int32>(sampleRate),
        static_cast<int>(channels_),
        streams,
        coupled,
        config.channel_mapping,
        &err);
    if (!opus_ || err != OPUS_OK) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO opus_multistream_decoder_create failed err=%d", err);
        xjar::logNote(note);
        if (opus_) {
            opus_multistream_decoder_destroy(opus_);
            opus_ = nullptr;
        }
        return false;
    }

    WAVEFORMATEXTENSIBLE wf{};
    wf.Format.wFormatTag = channels_ > 2 ? WAVE_FORMAT_EXTENSIBLE : WAVE_FORMAT_PCM;
    wf.Format.nChannels = static_cast<WORD>(channels_);
    wf.Format.nSamplesPerSec = sampleRate;
    wf.Format.wBitsPerSample = 16;
    wf.Format.nBlockAlign = static_cast<WORD>(channels_ * 2);
    wf.Format.nAvgBytesPerSec = sampleRate * wf.Format.nBlockAlign;
    if (channels_ > 2) {
        wf.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
        wf.Samples.wValidBitsPerSample = 16;
        wf.dwChannelMask = channelMaskFor(channels_);
        wf.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    }

    HRESULT hr = XAudio2Create(engine_.put(), 0, XAUDIO2_DEFAULT_PROCESSOR);
    if (SUCCEEDED(hr)) hr = engine_->CreateMasteringVoice(&master_, XAUDIO2_DEFAULT_CHANNELS, sampleRate);
    if (SUCCEEDED(hr)) {
        hr = engine_->CreateSourceVoice(
            &voice_, reinterpret_cast<const WAVEFORMATEX*>(&wf), XAUDIO2_VOICE_NOPITCH, 1.0f, this);
    }
    if (SUCCEEDED(hr)) hr = voice_->Start(0);

    if (FAILED(hr)) {
        char note[96];
        std::snprintf(note, sizeof(note), "AUDIO XAudio2 init failed hr=0x%08lx ch=%u",
            static_cast<unsigned long>(hr), channels_);
        xjar::logNote(note);
        if (voice_) { voice_->DestroyVoice(); voice_ = nullptr; }
        if (master_) { master_->DestroyVoice(); master_ = nullptr; }
        engine_ = nullptr;
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
        return false;
    }

    for (auto& slot : ring_) {
        slot.assign(static_cast<std::size_t>(kMaxSamplesPerFrame) * channels_, 0);
    }
    writeSlot_ = 0;
    queued_.store(0, std::memory_order_release);
    running_.store(true, std::memory_order_release);

    char note[96];
    std::snprintf(note, sizeof(note), "AUDIO XAudio2 + Opus started %u Hz %u ch (%d/%d streams)",
        sampleRate, channels_, streams, coupled);
    xjar::logNote(note);
    return true;
}

void AudioOutput::playPacket(const std::uint8_t* opusData, std::size_t len) {
    if (!running_.load(std::memory_order_acquire)) return;
    std::lock_guard guard(lock_);
    if (!opus_ || !voice_) return;

    // Keep latency bounded (~20-25 ms max): drop oldest/skip if hardware queue is already backed up.
    if (queued_.load(std::memory_order_acquire) >= kRingSlots - 1) return;

    auto& pcm = ring_[writeSlot_];
    const int frameSize = static_cast<int>(samplesPerFrame_);
    const int decoded = opus_multistream_decode(
        opus_,
        opusData,
        opusData ? static_cast<opus_int32>(len) : 0,
        pcm.data(),
        opusData ? static_cast<int>(kMaxSamplesPerFrame) : frameSize,
        0);
    if (decoded <= 0) return;

    XAUDIO2_BUFFER buf{};
    buf.AudioBytes = static_cast<UINT32>(decoded * static_cast<int>(channels_) * 2);
    buf.pAudioData = reinterpret_cast<const BYTE*>(pcm.data());
    if (SUCCEEDED(voice_->SubmitSourceBuffer(&buf))) {
        queued_.fetch_add(1, std::memory_order_acq_rel);
        writeSlot_ = (writeSlot_ + 1) % kRingSlots;
    }
}

void AudioOutput::OnBufferEnd(void*) noexcept {
    auto prev = queued_.load(std::memory_order_acquire);
    while (prev > 0 && !queued_.compare_exchange_weak(prev, prev - 1, std::memory_order_acq_rel)) {}
}

void AudioOutput::stop() {
    running_.store(false, std::memory_order_release);
    std::lock_guard guard(lock_);
    if (voice_) {
        voice_->Stop(0);
        voice_->FlushSourceBuffers();
        voice_->DestroyVoice();
        voice_ = nullptr;
    }
    if (master_) {
        master_->DestroyVoice();
        master_ = nullptr;
    }
    engine_ = nullptr;
    if (opus_) {
        opus_multistream_decoder_destroy(opus_);
        opus_ = nullptr;
    }
    queued_.store(0, std::memory_order_release);
}
