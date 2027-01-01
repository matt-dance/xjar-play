# Third-Party Notices

XJAR Play is licensed under **GNU General Public License v3.0 only (`GPL-3.0-only`)**. It incorporates and adapts code, shaders, fonts, patches, and libraries from the following open-source projects:

- **Nightjar** (`https://github.com/RamazanKara/nightjar`) — **GPL-3.0-only**
  - Vendored Rust engine crates (`nightjar/core`, `nightjar/native-api`, `nightjar/policy`, `nightjar/wire`, `nightjar/traverse`, `nightjar/client`, `nightjar/desktop-config`), HLSL video shader (`xbox/shaders/direct.hlsl`), and HDR10 PQ UI shader (`xbox/shaders/egui.hlsl`).
  - See [`nightjar/UPSTREAM.md`](nightjar/UPSTREAM.md) for the exact upstream commit and UWP compatibility patches.
- **XNOW Play** (`https://github.com/matt-dance/xnow-play`) — **GPL-3.0-or-later**
  - Xbox UWP C++/WinRT shell patterns (`xbox/console.*`, `xbox/video_decoder.*`, `xbox/renderer.*`, `xbox/audio_output.*`, `xbox/ui_sounds.*`, `xbox/native_keyboard.*`), UI sound cues (`xbox/Assets/Sounds/`), 1920×1080 TV UI layout geometry, and `vcpkg-overlays/ffmpeg/9900-check-d3derr-wasstilldrawing.patch`.
- **Moonlight** (`https://github.com/moonlight-stream`) — **GPL-3.0-or-later**
  - GameStream / Sunshine / Apollo protocol ecosystem and Xbox D3D11VA frame pool patterns (`moonlight-xbox`).
- **rusty_enet** (`https://github.com/jabuwu/rusty_enet`, based on ENet by Lee Salzman) — **MIT** (`licenses/rusty_enet-MIT.txt`, `nightjar/vendor/rusty_enet/LICENSE`)
  - Vendored under `nightjar/vendor/rusty_enet` with Nightjar/Rubylight protocol adjustments.
- **windows-rs (`windows-link`, `windows-targets`)** (`https://github.com/microsoft/windows-rs`) — **MIT OR Apache-2.0** (`licenses/windows-rs-MIT.txt`)
  - Patched UWP shims under `rust/vendor/windows-link` and `rust/vendor/windows-targets` routing `target_vendor = "uwp"` imports through `WindowsApp.lib`.
- **Figtree Font** (`https://github.com/erikdkennedy/figtree`) — **SIL Open Font License 1.1** (`licenses/Figtree-OFL.txt`)
  - Embedded TTF weights (`assets/fonts/Figtree-{400,600,700}.ttf`).
- **FFmpeg** (`https://ffmpeg.org/`) — **LGPL-2.1-or-later / GPL-2.0-or-later**
  - Built via `vcpkg` (`vcpkg-overlays/ffmpeg`, adapted from the MIT-licensed Microsoft `vcpkg` port) with D3D11VA hardware decode enabled for UWP and `9900-check-d3derr-wasstilldrawing.patch`.
- **Opus** (`https://opus-codec.org/`) — **BSD-3-Clause**
  - Built via `vcpkg` for multistream (Stereo / 5.1 / 7.1) audio decoding.
- **egui / epaint** (`https://github.com/emilk/egui`) — **MIT OR Apache-2.0**
- **ring / rustls** — **ISC / MIT / Apache-2.0**

Full license texts for XJAR Play, bundled fonts, vendored MIT crates, and all `vcpkg`-compiled native dependencies are assembled automatically into `LICENSES.txt` inside every built `XJAR-Play.msix` package.
