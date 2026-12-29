# XJAR Play

**XJAR Play** is a modern **Moonlight / Sunshine / Apollo / Rubylight** game streaming client for **Xbox Series X|S** and **Xbox One** (UWP Dev Mode), powered by [Nightjar](https://github.com/RamazanKara/nightjar)'s Rust streaming engine, TV UI, and HLSL shaders layered on a thin Xbox C++/WinRT + D3D11VA shell.

## Architecture

- **Rust Engine (`rust/xjar-core` + vendored `nightjar/`)**
  - Reuses `nightjar-core`, `nightjar-policy`, `nightjar-desktop-config`, and `nightjar-desktop-ui` (with an `xbox-tv` feature profile) compiled as a `staticlib` for `x86_64-uwp-windows-msvc`.
  - Pure-UDP `_nvstream._tcp.local` mDNS LAN discovery (`rust/xjar-core/src/mdns.rs`) requiring zero Bonjour/Win32 desktop APIs.
  - Full Sunshine / Apollo / Rubylight pairing (PIN & OTP), RTSP/ENet/FEC streaming, Wake-on-LAN, cover art LRU cache, and Xbox TV-tailored `egui 0.37` interface.
- **Xbox C++/WinRT Shell (`xbox/`)**
  - **Zero-copy D3D11VA decode** (`xbox/video_decoder.cpp`): H.264, HEVC (8-bit & 10-bit P010), and hardware AV1 probe on Xbox Series X|S via FFmpeg + `9900-check-d3derr-wasstilldrawing.patch`.
  - **Pure D3D11 HDR10 + VRR + Upscaling renderer** (`xbox/renderer.cpp`, `xbox/egui_painter.cpp`): DXGI Flip Discard + `DXGI_PRESENT_ALLOW_TEARING` VRR, native `R10G10B10A2_UNORM` BT.2020 PQ HDR10 swapchain, Nightjar's `direct.hlsl` (with native Xbox PQ passthrough and HDR-to-SDR tone mapping) and `upscale.hlsl` (**FSR1 EASU+RCAS** and **SGSR1**), and a direct-to-PQ `egui` painter with zero Direct2D/DirectWrite overhead.
  - **Low-latency Audio** (`xbox/audio_output.cpp`): XAudio2 + `libopus` multistream decoding (Stereo, 5.1, 7.1) with packet loss concealment.
  - **250 Hz Multi-Controller Input** (`xbox/main.cpp`): Dedicated high-resolution waitable timer thread polling up to 4 Xbox gamepads via `Windows.Gaming.Input` with main motor + impulse trigger rumble, hold `View + Menu` (2 seconds) Control Center chord, USB keyboard & mouse passthrough, and native Xbox on-screen keyboard (`CoreTextEditContext` / `InputPane`).
  - **HDMI 4K / 120 Hz / HDR10 Mode Switching** (`xbox/console.cpp`) and automatic D3D11 device-lost recovery.

## Building

### Rust Unit Tests (Linux / macOS / Windows)

```bash
cargo test -p xjar-core
```

### Xbox MSIX Package (Windows 10/11 + Visual Studio 2022 + Nightly Rust)

See [`.github/workflows/build.yml`](.github/workflows/build.yml) for the exact reproducible pipeline:

1. Build `xjar_core.lib` for `x86_64-uwp-windows-msvc` with `-Z build-std=std,panic_abort`.
2. Install UWP `opus` and `ffmpeg[avcodec]` via `vcpkg` using `triplets/x64-uwp-release.cmake` and `vcpkg-overlays/ffmpeg`.
3. Configure CMake with `-DCMAKE_SYSTEM_NAME=WindowsStore -DCMAKE_SYSTEM_VERSION=10.0.26100.0 -DCMAKE_VS_WINDOWS_TARGET_PLATFORM_MIN_VERSION=10.0.17763.0 -DXJAR_CORE_LIB=...`.
4. Build and sign `XJAR-Play.msix`, then verify with `dumpbin /IMPORTS` that zero desktop-only DLLs (`KERNEL32.dll`, `ADVAPI32.dll`, `SHELL32.dll`, `USER32.dll`, `IPHLPAPI.dll`, `USERENV.dll`) are imported.

## License

Licensed under **GPL-3.0-only**. See [`LICENSE`](LICENSE), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), and [`nightjar/UPSTREAM.md`](nightjar/UPSTREAM.md).
