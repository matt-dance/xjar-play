## Summary

<!-- Briefly describe what this PR changes and why. -->

## Testing

- [ ] `cargo test -p xjar-core -- --nocapture` passes
- [ ] `tests/audio_playout_test.cpp` passes with `-Wall -Wextra -Werror`
- [ ] Tested on Xbox hardware (optional — note console model & host software if tested)

## Checklist

- [ ] Preserves strict Xbox UWP import compliance (zero desktop Win32 DLLs in `XJAR.exe`)
- [ ] Preserves `Package.appxmanifest.in` identity (`Name="XJAR"`, `Publisher="CN=XJAR"`, `MinVersion="10.0.17763.0"`)
- [ ] New source files include `SPDX-License-Identifier: GPL-3.0-only`
- [ ] Updated `nightjar/UPSTREAM.md` or `THIRD_PARTY_NOTICES.md` if vendored code or dependencies changed
