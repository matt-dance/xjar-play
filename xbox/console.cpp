// SPDX-License-Identifier: GPL-3.0-only
// Ported from xnow-play (GPL-3.0-or-later) for XJAR Play.
#include "console.hpp"
#include "diagnostics.hpp"
#include "display_modes.hpp"
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <utility>
#include <windows.h>
#include <gamingdeviceinformation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Graphics.Display.Core.h>

using namespace winrt::Windows::Graphics::Display::Core;

namespace {
using winrt::Windows::Foundation::AsyncStatus;

winrt::Windows::Foundation::IAsyncOperation<bool> g_pending{nullptr};
bool g_switched = false;
unsigned g_attempts = 0;
int g_lastFps = 0;
int g_lastHeight = 0;
bool g_lastHdr = false;

const char* consoleName(std::uint32_t kind) noexcept {
    switch (kind) {
        case XJAR_CONSOLE_SERIES_X: return "Xbox Series X";
        case XJAR_CONSOLE_SERIES_S: return "Xbox Series S";
        case XJAR_CONSOLE_XBOX_ONE: return "Xbox One";
        default: return "Xbox";
    }
}

display::Mode readMode(const HdmiDisplayMode& m) {
    const bool hdrCap = m.IsSmpte2084Supported();
    const bool hdrNow = hdrCap && m.ColorSpace() == HdmiDisplayColorSpace::BT2020;
    return {
        m.ResolutionWidthInRawPixels(),
        m.ResolutionHeightInRawPixels(),
        m.RefreshRate(),
        hdrCap,
        hdrNow,
    };
}

void report(const char* what, const winrt::hresult_error& e) {
    char note[128];
    std::snprintf(note, sizeof(note), "DISPLAY %s hr=0x%08x", what, static_cast<unsigned>(e.code().value));
    xjar::logNote(note);
}
} // namespace

XjarDisplayInfo detectDisplayInfo() {
    XjarDisplayInfo info{};
    info.width = 1920;
    info.height = 1080;
    info.refresh_hz = 60;
    info.console_kind = XJAR_CONSOLE_UNKNOWN;

    GAMING_DEVICE_MODEL_INFORMATION model{};
    if (SUCCEEDED(GetGamingDeviceModelInformation(&model))) {
        const auto id = static_cast<unsigned long>(model.deviceId);
        if (id == 0x1D27FABB) {
            info.console_kind = XJAR_CONSOLE_SERIES_S;
        } else if (id == 0x2F7A3DFF || id == 0xDE8A5661) {
            info.console_kind = XJAR_CONSOLE_SERIES_X;
        } else if (model.vendorId == GAMING_DEVICE_VENDOR_ID_MICROSOFT) {
            info.console_kind = XJAR_CONSOLE_XBOX_ONE;
        }
    }
    refreshDisplayInfo(info);
    return info;
}

void refreshDisplayInfo(XjarDisplayInfo& info) try {
    const auto hdmi = HdmiDisplayInformation::GetForCurrentView();
    if (!hdmi) return;

    XjarDisplayInfo next = info;
    next.supports_4k = false;
    next.supports_120hz = false;
    next.supports_4k120 = false;
    next.supports_hdr = false;
    next.hdr_active = false;
    next.width = 0;
    next.height = 0;
    next.refresh_hz = 0;

    unsigned count = 0;
    try {
        const auto current = hdmi.GetCurrentDisplayMode();
        if (current) display::observe(next, readMode(current), true);
    } catch (const winrt::hresult_error& e) {
        report("active mode failed", e);
    }
    try {
        for (const auto& m : hdmi.GetSupportedDisplayModes()) {
            ++count;
            display::observe(next, readMode(m));
        }
    } catch (const winrt::hresult_error& e) {
        report("mode enumeration failed", e);
        count = 0;
    }

    if (!count) {
        // An empty list during a mode switch is not a negative capability report.
        next.supports_4k |= info.supports_4k;
        next.supports_120hz |= info.supports_120hz;
        next.supports_4k120 |= info.supports_4k120;
        next.supports_hdr |= info.supports_hdr;
    }
    if (!count && !next.height) return;
    if (!next.width) next.width = info.width ? info.width : 1920;
    if (!next.height) next.height = info.height ? info.height : 1080;
    if (!next.refresh_hz) next.refresh_hz = info.refresh_hz ? info.refresh_hz : 60;

    if (std::memcmp(&next, &info, sizeof(info)) != 0) {
        info = next;
        char note[200];
        std::snprintf(note, sizeof(note),
            "DEVICE %s output=%ux%u@%u%s modes=%u 120Hz=%d 4K=%d 4K120=%d HDR=%d VRR=%d AV1=%d",
            consoleName(info.console_kind), info.width, info.height, info.refresh_hz,
            info.hdr_active ? " HDR" : "", count,
            info.supports_120hz ? 1 : 0, info.supports_4k ? 1 : 0, info.supports_4k120 ? 1 : 0,
            info.supports_hdr ? 1 : 0, info.supports_vrr ? 1 : 0, info.supports_av1 ? 1 : 0);
        xjar::logNote(note);
    }
} catch (const winrt::hresult_error& e) {
    report("read failed", e);
}

DisplaySize clampedDisplaySize(const XjarDisplayInfo& info) {
    return {
        std::clamp(info.width, 1920u, 3840u),
        std::clamp(info.height, 1080u, 2160u),
    };
}

// Poll on the UI thread, never block on HDMI or mutate state from a completion thread.
void matchDisplay(int fps, int height, bool hdr) try {
    const bool restore = !height || (!hdr && height < 2160 && fps <= 60);
    if (fps != g_lastFps || height != g_lastHeight || hdr != g_lastHdr) {
        g_attempts = 0;
        g_lastFps = fps;
        g_lastHeight = height;
        g_lastHdr = hdr;
    }
    if (g_pending) {
        const auto status = g_pending.Status();
        if (status == AsyncStatus::Started && !restore) return;
        auto op = std::exchange(g_pending, nullptr);
        if (status == AsyncStatus::Started) {
            op.Cancel();
            g_switched = true;
        } else if (status == AsyncStatus::Completed && op.GetResults()) {
            g_switched = true;
            xjar::logNote("DISPLAY switch accepted");
        } else {
            xjar::logNote("DISPLAY switch refused");
        }
    }
    if (restore) g_attempts = 0;
    if (restore && !g_switched) return;
    if (!restore && g_attempts >= 3) return;

    const auto hdmi = HdmiDisplayInformation::GetForCurrentView();
    if (!hdmi) return;
    if (restore) {
        hdmi.SetDefaultDisplayModeAsync();
        g_switched = false;
        xjar::logNote("DISPLAY restoring console mode");
        return;
    }

    const auto current = hdmi.GetCurrentDisplayMode();
    const auto active = current ? readMode(current) : display::Mode{};
    const bool hdrOk = hdr ? active.hdrActive : !active.hdrActive;
    if (hdrOk) {
        if (height >= 2160 && active.uhd() && active.hz >= 59 && (fps <= 60 || active.fast())) return;
        if (height < 2160 && fps > 60 && active.fast() && static_cast<int>(active.height) >= height) return;
        if (height < 2160 && fps <= 60 && active.hz >= 59 && static_cast<int>(active.height) >= height) return;
    }

    HdmiDisplayMode best{nullptr};
    int score = hdrOk ? display::rank(active, fps, height, hdr) * 4 : -1;
    for (const auto& m : hdmi.GetSupportedDisplayModes()) {
        const auto mode = readMode(m);
        if (fps <= 60 && mode.fast()) continue;
        const int rank = display::rank(mode, fps, height, hdr);
        if (rank < 0) continue;
        const int value = hdr
            ? rank * 4 + (m.ColorSpace() == HdmiDisplayColorSpace::BT2020 ? 2 : 0) + (m.BitsPerPixel() >= 30 ? 1 : 0)
            : rank * 4 - (m.IsSmpte2084Supported() ? 1 : 0) - (m.ColorSpace() == HdmiDisplayColorSpace::BT2020 ? 2 : 0);
        if (value > score) {
            score = value;
            best = m;
        }
    }
    if (!best) return;

    char note[144];
    ++g_attempts;
    std::snprintf(note, sizeof(note), "DISPLAY requesting %ux%u at %.2f Hz%s attempt %u",
        best.ResolutionWidthInRawPixels(), best.ResolutionHeightInRawPixels(),
        best.RefreshRate(), hdr ? " HDR10" : "", g_attempts);
    xjar::logNote(note);
    g_pending = hdmi.RequestSetCurrentDisplayModeAsync(
        best, hdr ? HdmiDisplayHdrOption::Eotf2084 : HdmiDisplayHdrOption::None);
} catch (const winrt::hresult_error& e) {
    report("change failed", e);
}
