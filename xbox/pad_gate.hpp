// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstdint>

// Moonlight / XInput button bitmask constants matching nightjar_policy::gamepad_constants::button.
namespace xjar::pad {
constexpr std::uint32_t kUp    = 0x0001;
constexpr std::uint32_t kDown  = 0x0002;
constexpr std::uint32_t kLeft  = 0x0004;
constexpr std::uint32_t kRight = 0x0008;
constexpr std::uint32_t kStart = 0x0010; // Menu
constexpr std::uint32_t kBack  = 0x0020; // View
constexpr std::uint32_t kLS    = 0x0040;
constexpr std::uint32_t kRS    = 0x0080;
constexpr std::uint32_t kLB    = 0x0100;
constexpr std::uint32_t kRB    = 0x0200;
constexpr std::uint32_t kGuide = 0x0400;
constexpr std::uint32_t kA     = 0x1000;
constexpr std::uint32_t kB     = 0x2000;
constexpr std::uint32_t kX     = 0x4000;
constexpr std::uint32_t kY     = 0x8000;
constexpr std::uint32_t kChord = kBack | kStart;
constexpr std::uint32_t kAltTabChord = kLB | kRB | kBack;
} // namespace xjar::pad

// Blocks View+Menu / LB+RB+View chords and buttons held across menu exit from leaking into the streamed game.
class PadGate {
public:
    void open(std::uint32_t buttonsDown) noexcept {
        open_ = true;
        held_ = buttonsDown;
    }
    void close() noexcept { open_ = false; }
    bool isOpen() const noexcept { return open_; }

    std::uint32_t filter(std::uint32_t buttons) noexcept {
        held_ &= buttons;
        if ((buttons & xjar::pad::kChord) == xjar::pad::kChord) held_ |= xjar::pad::kChord;
        if ((buttons & xjar::pad::kAltTabChord) == xjar::pad::kAltTabChord) held_ |= xjar::pad::kAltTabChord;
        return buttons & ~held_;
    }

private:
    bool open_ = false;
    std::uint32_t held_ = 0;
};
