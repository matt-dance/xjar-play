// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "xjar_core.h"
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <vector>
#include <winrt/base.h>
#include <xaudio2.h>

struct OpusMSDecoder;

// Low-latency XAudio2 + libopus multistream audio decoder (Stereo / 5.1 / 7.1, 48 kHz s16).
class AudioOutput final : private IXAudio2VoiceCallback {
public:
    ~AudioOutput() { stop(); }

    bool init(const XjarAudioConfig& config);
    // Called from nightjar-core's audio thread. opusData == nullptr triggers Opus PLC.
    void playPacket(const std::uint8_t* opusData, std::size_t len);
    void stop();

private:
    static constexpr unsigned kRingSlots = 8;
    static constexpr unsigned kMaxChannels = 8;
    static constexpr unsigned kMaxSamplesPerFrame = 960; // up to 20 ms @ 48 kHz

    void STDMETHODCALLTYPE OnBufferEnd(void* context) noexcept override;
    void STDMETHODCALLTYPE OnVoiceProcessingPassStart(UINT32) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnStreamEnd() noexcept override {}
    void STDMETHODCALLTYPE OnBufferStart(void*) noexcept override {}
    void STDMETHODCALLTYPE OnLoopEnd(void*) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceError(void*, HRESULT) noexcept override {}

    std::mutex lock_;
    OpusMSDecoder* opus_ = nullptr;
    winrt::com_ptr<IXAudio2> engine_;
    IXAudio2MasteringVoice* master_ = nullptr;
    IXAudio2SourceVoice* voice_ = nullptr;
    std::uint32_t channels_ = 2;
    std::uint32_t samplesPerFrame_ = 240;
    std::atomic_bool running_{false};
    std::atomic<unsigned> queued_{0};
    unsigned writeSlot_ = 0;
    std::array<std::vector<std::int16_t>, kRingSlots> ring_{};
};
