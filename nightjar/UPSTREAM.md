# Vendored Nightjar Upstream Tracking

- **Upstream repository**: `https://github.com/RamazanKara/nightjar`
- **Vendored commit**: `cb3b306` (`main`)
- **License**: GPL-3.0-only

## Vendored Crates Included

XJAR Play vendors only the streaming engine, protocol, policy, and config crates needed by `rust/xjar-core` (upstream `desktop-ui` and `desktop` crates are not included; XJAR Play implements its own Xbox TV `egui` shell under `rust/xjar-core/src/ui/`):

- `nightjar/core` (`rubylight-protocol`)
- `nightjar/native-api` (`rubylight-native-api`)
- `nightjar/policy` (`nightjar-policy`)
- `nightjar/wire` (`rubylight-wire`)
- `nightjar/traverse` (`rubylight-traverse`)
- `nightjar/client` (`nightjar-core`)
- `nightjar/desktop-config` (`nightjar-desktop-config`)
- `nightjar/vendor/rusty_enet` (`rusty_enet`)

## UWP (`target_vendor = "uwp"`) Compatibility Patches Applied

To link cleanly against `WindowsApp.lib` (`onecoreuap`) with zero desktop Win32 DLL imports on Xbox Series X|S and Xbox One, the following minimal patches were applied to the vendored crates and adapted shaders:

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
6. **`xbox/shaders/direct.hlsl` & `xbox/shaders/egui.hlsl`**
   - Streamlined single-pass NV12/P010 video presenter adapted from Nightjar's `direct.hlsl` with native Xbox HDR10 PQ BT.2020 passthrough (`R10G10B10A2_UNORM` + `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`), HDR-to-SDR tone mapping, 4×4 ordered dithering, and Catmull-Rom luma upscaling.
   - Direct-to-PQ `egui` mesh shader adapted from Nightjar's `ui_pq.hlsl`.
7. **Branding strings**
   - Updated user-facing `"Nightjar"` UI strings in `nightjar/desktop-config` and `nightjar/policy/src/hosts/invite.rs` to `"XJAR"` / `"XJAR Play"`, while preserving GPL-3.0-only attribution to Nightjar (`RamazanKara` and contributors) and Moonlight in `LICENSE`, `THIRD_PARTY_NOTICES.md`, and this file.
