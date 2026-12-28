// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "xjar_core.h"
#include <cstdint>

struct DisplaySize {
    std::uint32_t width = 1920;
    std::uint32_t height = 1080;
};

// UI thread only. Recheck after startup and during HDMI mode switches.
XjarDisplayInfo detectDisplayInfo();
void refreshDisplayInfo(XjarDisplayInfo& info);
DisplaySize clampedDisplaySize(const XjarDisplayInfo& info);
// Request HDMI mode matching stream fps/height/hdr; (0, 0, false) restores default console mode.
void matchDisplay(int fps, int height, bool hdr = false);
