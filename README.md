# XJAR Play

[![Build](https://github.com/matt-dance/xjar-play/actions/workflows/build.yml/badge.svg)](https://github.com/matt-dance/xjar-play/actions/workflows/build.yml)
[![License: GPL-3.0-only](https://img.shields.io/badge/License-GPL--3.0--only-blue.svg)](LICENSE)

**XJAR Play** is an open-source **Moonlight / Sunshine / Apollo / Rubylight** PC game streaming client for **Xbox Series X|S** and **Xbox One** (UWP Dev Mode). It combines [Nightjar](https://github.com/RamazanKara/nightjar)'s Rust streaming engine with a purpose-built Xbox TV interface (`egui`) and a thin C++/WinRT + D3D11VA hardware shell.

## Features

- **Zero-copy D3D11VA hardware decode** — H.264, HEVC (8-bit and 10-bit P010), and hardware AV1 probing on Xbox Series X|S via FFmpeg with Xbox-safe `D3DERR_WASSTILLDRAWING` retry handling.
- **Native 4K / 120 Hz / HDR10 / VRR presentation** — DXGI Flip Discard with `DXGI_PRESENT_ALLOW_TEARING` VRR support, native `R10G10B10A2_UNORM` BT.2020 PQ HDR10 swapchain, HDMI display mode switching, automatic D3D11 device-lost recovery, HDR-to-SDR tone mapping, and Catmull-Rom luma upscaling when streaming below screen resolution.
- **Low-latency multistream audio with auto-recovery** — Per-stream XAudio2 + `libopus` pull-model queue supporting Stereo, 5.1, and 7.1 surround (with stereo downmix fallback and packet-loss concealment), automatic recovery after HDMI mode switches, and on-screen/log diagnostics pinpointing where audio stops if a stream is silent.
- **250 Hz multi-controller & peripheral input** — Dedicated high-resolution polling thread for up to 4 Xbox controllers (`Windows.Gaming.Input`) with main motor and impulse trigger rumble, USB keyboard & mouse passthrough, and native Xbox on-screen keyboard (`CoreTextEditContext` / `InputPane`).
- **Zero-config LAN discovery & Wake-on-LAN** — Pure-UDP `_nvstream._tcp.local` mDNS discovery with zero desktop Bonjour/Win32 dependencies, Sunshine/Apollo/Rubylight PIN pairing, direct game library loading, favorites, search, and cover art caching.
- **Console-first TV UI** — Clean 1920×1080 controller-driven interface with 12 Xbox-focused settings, live stream telemetry overlay, sliding Quick Menu, and Alt-Tab window switcher.

## Requirements

- **Console**: Xbox Series X, Xbox Series S, or Xbox One running in **Developer Mode** (Dev Mode).
- **Host PC**: [Sunshine](https://github.com/LizardByte/Sunshine), [Apollo](https://github.com/ClassicOldSong/Apollo), [Rubylight](https://github.com/RamazanKara/nightjar), or another Moonlight-compatible streaming host on your LAN.

## Installing on Xbox (Dev Mode)

1. Download the latest **`XJAR-Play.msix`** and its **`Microsoft.VCLibs.x64.14.00.appx`** dependency from the [GitHub Releases](https://github.com/matt-dance/xjar-play/releases) page (or build from source — see [Building from Source](docs/BUILDING.md)).
2. Switch your Xbox to **Dev Mode** and note the Xbox Device Portal URL shown on Dev Home (`https://<xbox-ip>:11443`).
3. Open Xbox Device Portal in a browser on your PC or phone and go to **My games & apps → Add**.
4. Select `XJAR-Play.msix`, click **Next**, and add `Microsoft.VCLibs.x64.14.00.appx` as a dependency if prompted.
5. Click **Start** to install, then launch **XJAR Play** from Dev Home.
6. Ensure your PC host is running on the same network. Your PC should appear automatically via mDNS (or add it manually by IP/hostname), then pair with the 4-digit PIN shown on your TV.

> [!TIP]
> To update an existing installation without losing paired hosts or settings, install the newer `XJAR-Play.msix` directly through Xbox Device Portal — CI and release builds increment the package version automatically so Xbox upgrades in place.

## Controller Shortcuts

| Input | Action |
|---|---|
| **Hold `View` + `Menu` (2 s)** | Open / close the in-stream **Quick Menu** (stats, audio/display controls, disconnect, quit app) |
| **Hold `LB` + `RB` + `View`** | Open the interactive **Alt-Tab Window Switcher** on the host PC |

## Architecture

- **Rust Engine & TV UI (`rust/xjar-core/` + vendored `nightjar/`)**
  - Compiles `xjar_core.lib` as a `staticlib` for `x86_64-uwp-windows-msvc`, wrapping `nightjar-core`, `nightjar-policy`, and `nightjar-desktop-config`.
  - Pure-UDP mDNS discovery (`rust/xjar-core/src/mdns.rs`), RTSP/ENet/FEC streaming bridge (`rust/xjar-core/src/stream.rs`), and 1920×1080 `egui 0.37` TV UI (`rust/xjar-core/src/ui/`).
  - UWP-compliant `windows-link` and `windows-targets` shims (`rust/vendor/`) routing imports through `WindowsApp.lib`.
- **Xbox C++/WinRT Shell (`xbox/`)**
  - Zero-copy D3D11VA hardware video decoder (`xbox/video_decoder.{hpp,cpp}`).
  - Pure D3D11 SDR/HDR10 + VRR video & direct-to-PQ `egui` renderer (`xbox/renderer.{hpp,cpp}`, `xbox/egui_painter.{hpp,cpp}`, `xbox/shaders/{direct,egui}.hlsl`).
  - Pull-model XAudio2 + Opus multistream audio engine (`xbox/audio_output.{hpp,cpp}`, `xbox/audio_playout.hpp`) and UI sound cues (`xbox/ui_sounds.{hpp,cpp}`).
  - 250 Hz `Windows.Gaming.Input` polling, HDMI display mode switching (`xbox/console.{hpp,cpp}`), native OSK (`xbox/native_keyboard.{hpp,cpp}`), and diagnostic logging (`xbox/diagnostics.{hpp,cpp}`).

## Documentation

- [Building from Source](docs/BUILDING.md) — Running cross-platform unit tests and building/signing `XJAR-Play.msix` on Windows.
- [Troubleshooting & Logs](docs/TROUBLESHOOTING.md) — Collecting `xjar.log` and host logs, fixing silent audio, and diagnosing Wi-Fi hitching or HDR/VRR issues.
- [Contributing](CONTRIBUTING.md) — Development workflow, UWP compliance rules, and pull request checklist.
- [Security Policy](SECURITY.md) — Reporting security vulnerabilities.
- [Upstream Nightjar Tracking](nightjar/UPSTREAM.md) — Exact vendored commit and UWP patches.

## Acknowledgments & License

XJAR Play is licensed under **GNU General Public License v3.0 only (`GPL-3.0-only`)**.

This project stands on the shoulders of the open-source game streaming community, including [Nightjar](https://github.com/RamazanKara/nightjar), [XNOW Play](https://github.com/matt-dance/xnow-play), [Moonlight](https://github.com/moonlight-stream), [Sunshine](https://github.com/LizardByte/Sunshine), [FFmpeg](https://ffmpeg.org/), [Opus](https://opus-codec.org/), and [egui](https://github.com/emilk/egui).

See [`LICENSE`](LICENSE), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), and [`nightjar/UPSTREAM.md`](nightjar/UPSTREAM.md) for full license terms and third-party attributions.
