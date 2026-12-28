// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "xjar_core.h"
#include <cmath>

namespace display {
struct Mode {
    unsigned width = 0, height = 0;
    double hz = 0;
    bool hdrSupported = false, hdrActive = false;
    bool fast() const { return hz >= 119 && hz <= 121; }
    bool uhd() const { return width >= 3840 && height >= 2160; }
};

inline void observe(XjarDisplayInfo& d, Mode m, bool current = false) {
    if (current) {
        d.width = m.width;
        d.height = m.height;
        d.refresh_hz = static_cast<unsigned>(std::round(m.hz));
        d.hdr_active = m.hdrActive;
    }
    d.supports_120hz |= m.fast();
    d.supports_4k |= m.uhd() && m.hz >= 59;
    d.supports_4k120 |= m.uhd() && m.fast();
    d.supports_hdr |= m.hdrSupported;
}

inline int rank(Mode m, int fps, int height, bool hdr = false) {
    if (!height || m.hz < 59) return -1;
    if (hdr && !m.hdrSupported) return -1;
    if (height >= 2160) {
        if (!m.uhd()) return -1;
        if (m.fast()) return 4;
        return m.hz <= 61 ? 3 : -1;
    }
    if (fps > 60) {
        if (!m.fast()) return -1;
        return m.uhd() ? 4 : m.height >= 1440 ? 3 : m.height >= 1080 ? 2 : 1;
    }
    if (!hdr || m.hz > 61) return -1;
    return m.uhd() ? 4 : m.height >= 1440 ? 3 : m.height >= 1080 ? 2 : 1;
}
} // namespace display
