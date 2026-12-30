# XJAR Play — Local Machine Handoff (Build #11)

This guide brings you up to speed to debug the remaining Xbox streaming issues (**missing game audio** and **Wi-Fi / host hitching**) directly on the Windows laptop running the streaming host.

---

## 1. Project Overview & Repo State

- **Repository**: `matt-dance/xjar-play` (private, branch `main`, license `GPL-3.0-only`)
- **Reference sibling repo**: `matt-dance/xnow-play` (proven Xbox shell, pull-model XAudio2, D3D11VA decode, and DXGI swapchain patterns)
- **Architecture**:
  - `rust/xjar-core/`: Rust FFI static library (`xjar_core.lib`) wrapping `nightjar/client` (`nightjar-core`) + simplified `egui` TV UI (12 Xbox-focused settings).
  - `xbox/`: Thin C++/WinRT UWP shell (D3D11 renderer + egui painter, D3D11VA zero-copy FFmpeg hardware video decoder, Opus multistream + XAudio2 audio output, UI sounds, Gamepad/Keyboard input, `xjar.log` diagnostics).
- **Controller shortcuts** (do not break):
  - **Hold View + Menu (2 s)**: Open/close Quick Menu
  - **Hold LB + RB + View (0.25 s)**: Alt-Tab window switcher
- **Standing hard rules**:
  - Only run **`cargo test -p xjar-core`** — do **not** run workspace-wide `cargo test` (upstream Nightjar crates omit test fixtures).
  - Keep strict **Xbox UWP API compliance**: zero imports from `KERNEL32.dll`, `ADVAPI32.dll`, `SHELL32.dll`, `USER32.dll`, `IPHLPAPI.dll`, `USERENV.dll`, or `GDI32.dll` (enforced by CI via `dumpbin /IMPORTS`).
  - Keep `<Identity Name="XJAR" Publisher="CN=XJAR"` and `MinVersion="10.0.17763.0"` in `Package.appxmanifest.in`.
  - Keep GPL-3.0-only license compliance (`LICENSES.txt` bundled in MSIX).

---

## 2. What Build #11 Just Fixed

1. **Removed self-inflicted Wi-Fi IDR storms (`rust/xjar-core/src/stream.rs`)**:
   - Changed `decode_queue_bound` from `1` → `0` (restores `nightjar-core`'s default queue bound of `15`).
   - Bound `1` overflowed on normal Wi-Fi 2-frame bursts, causing `depacketizer.rs` to flush, drop P-frames, and request IDR keyframes repeatedly. `VideoDecoder::publish()` already replaces superseded decoded frames after decode, keeping display latency at 0–1 frame without breaking the P-frame chain.
2. **Tuned Auto bitrates for Wi-Fi & modest laptops (`rust/xjar-core/src/stream.rs`)**:
   - `4K`: `70 Mb/s` (>60 fps) / `45 Mb/s` (≤60 fps) (was `120 / 80`)
   - `1440p`: `45 Mb/s` (>60 fps) / `30 Mb/s` (≤60 fps) (was `80 / 50`)
   - `1080p`: `30 Mb/s` (>60 fps) / `20 Mb/s` (≤60 fps) (was `50 / 30`)
   - `<1080p`: `18 Mb/s` (>60 fps) / `12 Mb/s` (≤60 fps) (was `25 / 15`)
   - Manual bitrate override in Settings still supports up to `150 Mb/s`.
3. **Clean D3D11VA recovery & error logging (`xbox/video_decoder.{hpp,cpp}`)**:
   - Removed `AV_CODEC_FLAG2_FAST` (keeps `AV_CODEC_FLAG_LOW_DELAY` + `thread_count = 1`, matching `xnow-play`).
   - Flushes FFmpeg buffers cleanly on the next IDR after any decode error/corrupt frame.
   - Rate-limit logs exact `DECODER send_packet ...` and `DECODER receive_frame ...` errors to `xjar.log`.
4. **Frame wakeup & thread priority cleanup (`xbox/main.cpp`, `xbox/diagnostics.cpp`)**:
   - Restored `decoder_->waitForFrame(4u)` while streaming (matches `xnow-play`; wakes immediately on decoded frame, caps idle event/chord latency at 4 ms).
   - Fixed `xjar::raiseThreadPriority(0)` to restore `THREAD_PRIORITY_NORMAL` (was leaving threads at `THREAD_PRIORITY_ABOVE_NORMAL`).
5. **Audio worker-thread COM init, explicit volume & deep telemetry (`xbox/audio_output.{hpp,cpp}`)**:
   - Always initializes COM MTA (`winrt::init_apartment(multi_threaded)`) on the `xjar-launch` worker thread at the start of `AudioOutput::init()` (previously skipped when `engine_` was pre-created on the UI thread).
   - Explicitly calls `SetVolume(1.0f)` on both mastering and source voices.
   - Tracks and logs peak PCM sample amplitude, audible packet count, XAudio2 `OnBufferEnd` callback count, queue prime count, underruns, drops, and errors:
     - `AUDIO first packet decoded=... bytes=... peak=...`
     - `AUDIO first audible packet peak=... after=... total`
     - `AUDIO health ...` every 10 seconds while streaming
     - `AUDIO stopped ...` on every stream stop

---

### After Build #11

- **Audio output** is now one XAudio2 engine per stream, built on one thread as in `xnow-play` (Build #11's persistent UI-thread engine is gone). It reopens on `OnCriticalError`, when the default audio device changes, or when the device takes no block for 500 ms. Look for `AUDIO device lost, reopening:`, `AUDIO device stalled, reopening:`, and `reopens=` in `xjar.log`.
- **The app names the missing layer itself**: a pill in the stream, a `Sound` line in the Quick Menu, and `STREAM audio problem: ...` in the log (`PC sends no audio`, `PC is silent`, or `Xbox cannot play it`).
- **Settings > PC speakers** sends `localAudioPlayMode=1`, so the host captures its normal playback device rather than its virtual sink. Builds #9-#11 always sent `0`. Try it first when the log says `PC is silent`.

---

## 3. Open Issues to Finish Locally

1. **Missing game audio**: UI sounds work on Xbox, but game audio was silent across 2 different games in both Build #8 (push-model XAudio2) and Builds #9–#10 (pull-model XAudio2). Test Build #11 first (COM MTA fix may already help); if still silent, the new `AUDIO health` line + host log will pinpoint the exact layer immediately.
2. **Remaining hitching / lag spikes**: Test Build #11 on your Wi-Fi setup first to see how much removing `decode_queue_bound: 1` and lowering Auto bitrates improved smoothness. If hitches remain, use `STREAM stats` + host logs below.

---

## 4. Exact Logs to Collect First

### Xbox Dev Mode (`xjar.log`)
Open Xbox Device Portal in a browser:
1. Go to `https://<xbox-ip>:11443`
2. Open **System → File Explorer**
3. Navigate to `LocalAppData\XJAR\LocalState\`
4. Download:
   - `xjar.log` (most recent launch)
   - `xjar.log.prev` (previous launch, if relevant)

### Windows Host PC Logs
First check which host server is actually running (Sunshine, Apollo, or Rubylight / Nightjar):
- **Sunshine**: `C:\Program Files\Sunshine\config\sunshine.log` (or `%ProgramData%\Sunshine\sunshine.log`, or Web UI → *Troubleshooting → Logs*).
- **Apollo**: `C:\Program Files\Apollo\config\sunshine.log`
- **Rubylight / Nightjar host**: `%LOCALAPPDATA%\Rubylight\logs`, `%APPDATA%\Rubylight`, or `%LOCALAPPDATA%\Nightjar\logs`

---

## 5. Diagnostic Decision Trees

### A. Missing Game Audio (`xjar.log`: `STREAM audio_init`, `STREAM stats`, `AUDIO health` / `AUDIO stopped`)

| What `xjar.log` shows | Meaning | Next step |
|---|---|---|
| `aud_rx=0` or no `Received first audio packet` | Host is not sending UDP audio, or firewall / host audio capture failed | Check host log for WASAPI / virtual audio sink errors and verify UDP audio port is allowed in Windows Firewall. |
| `aud_rx > 0` and (`aud_dec_fail > 0` or `aud_inv > 0`) | Encryption / AEAD or RTP framing mismatch between host and `nightjar-core` | Compare `STREAM audio_init` & `STREAM launch` (`enc=`) against host cipher/AEAD negotiation logs. |
| `decoded > 0`, `audible=0`, `peak=0` | **Host is streaming digital silence** | Turn on **Settings > PC speakers** and restart the stream. If that is still silent, check Windows playback device while streaming, virtual audio sink (Steam Streaming Speakers / Virtual Audio Cable / Sunshine or Apollo sink), and whether the game is routed to laptop speakers instead of the capture sink. |
| `decoded > 0`, `audible > 0`, `cb_end=0` or `reopens` keeps rising | **XAudio2 source voice is not pumping callbacks on Xbox** (possibly a dual-engine conflict with `UiSounds`) | Share `UiSounds`'s single `IXAudio2` engine (creating/owning the voice on one thread). |
| `decoded > 0`, `audible > 0`, `cb_end > 0`, `primed > 0`, still silent | Voice is running and decoding non-zero audio, yet Xbox outputs nothing | Check `STREAM audio_init` (`out=` channels vs Xbox audio output mode — Stereo vs 5.1/7.1), try sharing `UiSounds`'s `IXAudio2` engine, and verify Xbox audio output / HDMI settings. |

### B. Hitching / Lag Spikes (`xjar.log`: `STREAM stats`, `DECODER ...`, `Audio arrival over 10 s`)

| What `xjar.log` / host log shows | Meaning | Next step |
|---|---|---|
| High `drops`, `fec_rec`, `need_idr`, or `Audio arrival` late spikes | Wi-Fi congestion, interference, or host UDP burstiness | Compare wired Ethernet vs Wi-Fi, lower bitrate or drop to 1080p60, or tune host encoder packet pacing / FEC. |
| High `dec_drops` or `DECODER send_packet` / `receive_frame` errors | Xbox D3D11VA decode issue or bitstream incompatibility | Check which codec (`H.264`, `HEVC`, `AV1`) was negotiated and inspect the exact FFmpeg error codes in `xjar.log`. |
| High `render` ms, or `tearing=0` when VRR expected | Xbox swapchain / display-sync pacing bottleneck | Inspect `xbox/renderer.cpp` and verify Xbox TV settings (120 Hz / VRR / Allow YCC 4:2:2). |
| Low `mbps` or frame drops in host log | Laptop GPU/CPU encoder bottleneck | Check host hardware encoder selection (NVENC / AMF / QuickSync), encoder preset, Windows Game Mode / HAGS, power plan (plugged in), and resolution/FPS. |

---

## 6. Local Build, Test & Sideload Commands

### Quick Rust tests (always safe locally)
```powershell
cargo test -p xjar-core -- --nocapture
cargo check -p xjar-core --all-targets
```

### Option A: Build on GitHub Actions (easiest)
Push commits to `main` and download `XJAR-Play-<run_number>` from the green Actions run (~10 minutes).

### Option B: Full local Windows UWP MSIX build (mirrors `.github/workflows/build.yml`)
Prerequisites: Visual Studio 2022 (C++ & UWP workloads, Windows SDK `10.0.26100.0`), Rustup + nightly toolchain, `vcpkg`, CMake.

```powershell
# 1. Nightly Rust with rust-src for Tier-3 x86_64-uwp-windows-msvc
rustup toolchain install nightly --profile minimal --component rust-src
$env:XJAR_VERSION = "0.1.0-xbox"
cargo +nightly build -Z build-std=std,panic_abort --target x86_64-uwp-windows-msvc --release -p xjar-core

# 2. vcpkg UWP deps (Opus + FFmpeg) at manifest baseline
$baseline = (Get-Content vcpkg.json | ConvertFrom-Json).'builtin-baseline'
git -C $env:VCPKG_INSTALLATION_ROOT fetch -q origin $baseline
git -C $env:VCPKG_INSTALLATION_ROOT checkout -q -f $baseline
& "$env:VCPKG_INSTALLATION_ROOT\bootstrap-vcpkg.bat" -disableMetrics
& "$env:VCPKG_INSTALLATION_ROOT\vcpkg.exe" install --triplet x64-uwp-release --overlay-triplets=triplets --x-install-root=vcpkg_installed

# 3. Configure CMake (UWP)
$coreLib = (Resolve-Path "target\x86_64-uwp-windows-msvc\release\xjar_core.lib").Path -replace '\\', '/'
cmake -S . -B build -G "Visual Studio 17 2022" -A x64 `
  "-DCMAKE_SYSTEM_NAME=WindowsStore" `
  "-DCMAKE_SYSTEM_VERSION=10.0.26100.0" `
  "-DCMAKE_VS_WINDOWS_TARGET_PLATFORM_MIN_VERSION=10.0.17763.0" `
  "-DAPPX_VERSION=0.0.11.0" `
  "-DXJAR_CORE_LIB=$coreLib" `
  "-DCMAKE_TOOLCHAIN_FILE=$env:VCPKG_INSTALLATION_ROOT/scripts/buildsystems/vcpkg.cmake" `
  "-DVCPKG_TARGET_TRIPLET=x64-uwp-release" `
  "-DVCPKG_OVERLAY_TRIPLETS=$PWD/triplets" `
  "-DVCPKG_MANIFEST_INSTALL=OFF" `
  "-DVCPKG_INSTALLED_DIR=$PWD/vcpkg_installed"

# 4. Self-signed cert + Release MSIX build
$cert = New-SelfSignedCertificate -Type Custom -Subject 'CN=XJAR' -KeyUsage DigitalSignature `
  -CertStoreLocation Cert:\CurrentUser\My `
  -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3','2.5.29.19={text}')
$password = [guid]::NewGuid().ToString()
Export-PfxCertificate -Cert $cert -FilePath "$env:TEMP\xjar.pfx" `
  -Password (ConvertTo-SecureString $password -AsPlainText -Force) | Out-Null

cmake --build build --config Release --parallel -- `
  /p:GenerateAppxPackageOnBuild=true `
  /p:UapAppxPackageBuildMode=SideloadOnly `
  /p:AppxBundle=Never `
  "/p:AppxPackageDir=$PWD\out\" `
  /p:AppxPackageSigningEnabled=true `
  "/p:PackageCertificateKeyFile=$env:TEMP\xjar.pfx" `
  "/p:PackageCertificatePassword=$password"
Remove-Item -ErrorAction SilentlyContinue "$env:TEMP\xjar.pfx"

# 5. Verify zero forbidden desktop Win32 DLL imports
$exe = Get-ChildItem build -Recurse -Filter XJAR.exe | Select-Object -First 1
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vsPath = & $vswhere -latest -products * -property installationPath
$dumpbin = Get-ChildItem "$vsPath\VC\Tools\MSVC" -Recurse -Filter dumpbin.exe |
  Where-Object FullName -match 'Hostx64\\x64' | Select-Object -First 1
& $dumpbin.FullName /IMPORTS $exe.FullName | Select-String -Pattern '^\s+([A-Za-z0-9._-]+\.dll)\s*$'
```

### Sideloading on Xbox Dev Mode
1. Open `https://<xbox-ip>:11443` → **My games & apps → Add**
2. Select `XJAR-Play.msix` (from `upload\` in CI artifact or `out\`)
3. Add dependency `Microsoft.VCLibs.x64.14.00.appx` if prompted
4. Launch **XJAR Play** on Xbox, reproduce the stream test, then download `xjar.log`.

---

## 7. Ready-to-Paste Prompt for Local Antigravity Session

```text
We are continuing work on matt-dance/xjar-play locally on the Windows host PC.
First read LOCAL_HANDOFF.md in this repo.
Then:
1. Check which streaming host (Sunshine, Apollo, or Rubylight/Nightjar) is installed and running on this machine, inspect its config (especially audio sink/device, encoder, bitrate, and network interface), and read its latest logs for audio or frame-drop errors.
2. Ask me for (or inspect if I already downloaded it) xjar.log from Xbox Dev Mode (`LocalAppData\XJAR\LocalState\xjar.log`) after running Build #11.
3. Follow the decision trees in LOCAL_HANDOFF.md to pinpoint and fix the missing game audio and any remaining video hitching.
4. Respect all standing rules in LOCAL_HANDOFF.md (only run `cargo test -p xjar-core`, keep strict UWP compliance with zero desktop Win32 DLL imports, keep `Identity Name="XJAR" Publisher="CN=XJAR"` and `MinVersion="10.0.17763.0"`, and preserve the View+Menu 2s and LB+RB+View shortcuts).
```
