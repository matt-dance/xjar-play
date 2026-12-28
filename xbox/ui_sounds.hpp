// SPDX-License-Identifier: GPL-3.0-only
// Polyphonic XAudio2 player for soft UI/UX cues (48 kHz 16-bit stereo WAV).
#pragma once
#include "xjar_core.h"
#include <array>
#include <cstdint>
#include <vector>
#include <winrt/base.h>
#include <xaudio2.h>

class UiSounds {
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

private:
    static constexpr unsigned kVoiceCount = 6;
    static constexpr unsigned kCueCount = XJAR_SOUND_ERROR_SOFT + 1;

    winrt::com_ptr<IXAudio2> engine_;
    IXAudio2MasteringVoice* master_ = nullptr;
    std::array<IXAudio2SourceVoice*, kVoiceCount> voices_{};
    std::array<std::vector<std::uint8_t>, kCueCount> clips_{};
    unsigned nextVoice_ = 0;
    bool ready_ = false;
};
