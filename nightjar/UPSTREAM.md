# Vendored Nightjar Upstream Tracking

- **Upstream repository**: `https://github.com/RamazanKara/nightjar`
- **Vendored commit**: `cb3b306` (`main`)
- **License**: GPL-3.0-only

## UWP (`target_vendor = "uwp"`) Compatibility Patches Applied

To link cleanly against `WindowsApp.lib` (`onecoreuap`) with zero desktop Win32 DLL imports on Xbox Series X|S and Xbox One, the following minimal patches were applied to the vendored crates:

1. **`nightjar/client/Cargo.toml` & `nightjar/client/src/wake_relay/relay.rs`**
   - Gated `if-addrs` (`iphlpapi.dll`) off `target_vendor = "uwp"`; on UWP `interfaces()` returns an empty `Vec`.
2. **`nightjar/client/src/priority.rs`**
   - Gated `qwave` (`LoadLibraryExW`) off `target_vendor = "uwp"`.
   - Linked `#[link(name = "windowsapp")]` instead of `kernel32` in `windows_thread` on UWP.
3. **`nightjar/client/src/control/driver/socket.rs`**
   - Linked `#[link(name = "windowsapp")]` instead of `kernel32` on UWP.
   - Replaced desktop `SetWaitableTimer` / `WaitForMultipleObjects` with UWP-approved `SetWaitableTimerEx` / `WaitForMultipleObjectsEx`.
4. **`nightjar/traverse/Cargo.toml`, `src/overlay.rs`, `src/overlay/lifecycle.rs`, `src/node.rs`**
   - Gated `libloading` off `target_vendor = "uwp"` and provided no-op `tailscale` / `zerotier` stubs on UWP.
   - Gated desktop-only `GetFileInformationByHandle` off UWP and linked `windowsapp` in `node.rs` on UWP.
5. **`nightjar/desktop-config/Cargo.toml`, `build.rs`, `src/config/store.rs`, `src/lib.rs`**
   - Gated `directories` (`shell32.dll` `SHGetKnownFolderPath`) off `target_vendor = "uwp"`.
   - Updated `build.rs` to fall back to `XJAR_VERSION` / `"0.1.0-xjar"` when upstream Android `../../app/build.gradle` is absent.
6. **`nightjar/desktop-ui/Cargo.toml`, `src/ui/settings/tv.rs`, & `src/ui.rs`**
   - Added `xbox-tv` feature flag and `XBOX_HIDDEN` settings profile that keeps VRR, HDR10, FSR1/SGSR1 upscaling, 120 Hz pacing, UI sounds, 5.1/7.1 surround, and performance overlays visible while hiding desktop-only rows.
   - Enabled `keep_tv_focus` and `gui::tv_focus` in `src/ui.rs` when `self.tv` is true on `target_vendor = "uwp"` or `feature = "xbox-tv"`.
7. **`xbox/shaders/direct.hlsl`**
   - Added `flag(10)` native HDR10 PQ BT.2020 passthrough for Xbox's `DXGI_FORMAT_R10G10B10A2_UNORM` + `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020` swapchain.
8. **XJAR Play branding & generic geometric X emblem**
   - Replaced `t::NIGHTJAR` in `nightjar/desktop-ui/src/ui/design_tokens.rs` with a 12-triangle faceted geometric **X** emblem (`t::XJAR`, aliased as `t::NIGHTJAR` so both `theme/controls.rs` and `first_run/radar.rs` render every triangle).
   - Upgraded `theme/controls.rs::logo_image` to reuse 4×4 supersampled `logo_rgba(size)`.
   - Regenerated all 5 Xbox UWP PNG assets (`xbox/Assets/*.png`) with the matching geometric X emblem on `#0b0f1a`.
   - Renamed user-facing `"Nightjar"` UI strings across `nightjar/desktop-ui`, `nightjar/desktop-config` (including `strings/*.jsonl`), and `nightjar/policy/src/hosts/invite.rs` to `"XJAR"` / `"XJAR Play"`, while preserving GPL-3.0-only attribution to Nightjar (`RamazanKara` and contributors) and Moonlight in `about.rs`, `LICENSE`, and `THIRD_PARTY_NOTICES.md`.
