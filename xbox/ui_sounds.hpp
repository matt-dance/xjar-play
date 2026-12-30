// SPDX-License-Identifier: GPL-3.0-only
// Polyphonic XAudio2 player for soft UI/UX cues (48 kHz 16-bit stereo WAV).
#pragma once
#include "xjar_core.h"
#include <array>
#include <atomic>
#include <cstdint>
#include <vector>
#include <winrt/base.h>
#include <xaudio2.h>

class UiSounds final : private IXAudio2EngineCallback {
public:
    UiSounds() = default;
    ~UiSounds() { shutdown(); }
    UiSounds(const UiSounds&) = delete;
    UiSounds& operator=(const UiSounds&) = delete;

    void init();
    void play(std::uint32_t cue) noexcept;
    void suspend() noexcept;
    void resume() noexcept;
    void shutdown() noexcept;
    // Any thread: the default audio device changed, reopen on it with the next sound.
    void deviceChanged() noexcept { deviceLost_.store(true, std::memory_order_release); }

private:
    static constexpr unsigned kVoiceCount = 6;
    static constexpr unsigned kCueCount = XJAR_SOUND_ERROR_SOFT + 1;

    bool open() noexcept;
    void close() noexcept;

    void STDMETHODCALLTYPE OnProcessingPassStart() noexcept override {}
    void STDMETHODCALLTYPE OnProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnCriticalError(HRESULT) noexcept override {
        deviceLost_.store(true, std::memory_order_release);
    }

    winrt::com_ptr<IXAudio2> engine_;
    IXAudio2MasteringVoice* master_ = nullptr;
    std::array<IXAudio2SourceVoice*, kVoiceCount> voices_{};
    std::array<std::vector<std::uint8_t>, kCueCount> clips_{};
    unsigned nextVoice_ = 0;
    bool ready_ = false;
    std::atomic_bool deviceLost_{false};
};
