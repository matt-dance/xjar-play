# Third-Party Notices

XJAR Play incorporates and adapts code, shaders, fonts, and libraries from the following open-source projects:

- **Nightjar** (`https://github.com/RamazanKara/nightjar`) — GPL-3.0-only. Vendored Rust engine crates (`nightjar/`), HLSL video shader (`xbox/shaders/direct.hlsl`), and HDR10 PQ UI shader concepts. See `nightjar/UPSTREAM.md` for the exact upstream commit and UWP patches.
- **XNOW Play** (`https://github.com/matt-dance/xnow-play`) — GPL-3.0-or-later. Xbox UWP C++/WinRT shell patterns (`console`, `video_decoder`, `renderer`, `audio_output`, `ui_sounds`, `native_keyboard`, `vcpkg-overlays/ffmpeg/9900-check-d3derr-wasstilldrawing.patch`, and UI sound cues).
- **Figtree Font** — SIL Open Font License 1.1 (`licenses/Figtree-OFL.txt`).
- **FFmpeg** — LGPL-2.1-or-later / GPL-2.0-or-later (built via `vcpkg` for UWP D3D11VA hardware decode).
- **Opus** — BSD-3-Clause (built via `vcpkg` for multistream audio decode).
- **egui / epaint** — MIT / Apache-2.0.
- **ring / rustls / rusty_enet** — ISC / MIT / Apache-2.0.
