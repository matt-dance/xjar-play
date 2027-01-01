# Contributing to XJAR Play

Thank you for your interest in contributing to **XJAR Play**!

## Development Setup

See [docs/BUILDING.md](docs/BUILDING.md) for instructions on running unit tests (Linux, macOS, or Windows) and building the full Xbox UWP MSIX package on Windows.

## Standing Technical Rules

Please keep these invariants intact in all pull requests:

1. **Test commands**:
   - Run `cargo test -p xjar-core -- --nocapture` (do **not** run workspace-wide `cargo test`, because vendored upstream Nightjar crates omit desktop test fixtures).
   - Run the host C++ audio playout queue test:
     ```bash
     c++ -std=c++20 -Wall -Wextra -Werror -fsanitize=address,undefined -Ixbox \
       tests/audio_playout_test.cpp -o /tmp/audio_playout_test && /tmp/audio_playout_test
     ```
2. **Strict Xbox UWP API compliance**:
   - `XJAR.exe` must have **zero** imports from desktop-only Win32 DLLs: `KERNEL32.dll`, `ADVAPI32.dll`, `SHELL32.dll`, `USER32.dll`, `IPHLPAPI.dll`, `USERENV.dll`, and `GDI32.dll`.
   - CI enforces this automatically with `dumpbin /IMPORTS`. If you add a Rust crate or Windows API call, ensure `target_vendor = "uwp"` links only through `WindowsApp.lib` (`onecoreuap`) and UWP-approved APIs.
3. **Package manifest stability**:
   - Preserve `<Identity Name="XJAR" Publisher="CN=XJAR" ... />` and `MinVersion="10.0.17763.0"` in [`xbox/Package.appxmanifest.in`](xbox/Package.appxmanifest.in) so Xbox Dev Mode upgrades existing installs in place without wiping user data.
4. **Controller shortcuts**:
   - Preserve the core in-stream shortcuts: **Hold `View` + `Menu` (2 s)** for Quick Menu and **Hold `LB` + `RB` + `View`** for the Alt-Tab Window Switcher.
5. **Upstream `nightjar/` patches**:
   - Keep modifications under `nightjar/` minimal and document any new UWP compatibility patches in [`nightjar/UPSTREAM.md`](nightjar/UPSTREAM.md).
6. **License headers & third-party notices**:
   - All contributions are licensed under **GPL-3.0-only**.
   - Include `// SPDX-License-Identifier: GPL-3.0-only` (or `# SPDX-License-Identifier: GPL-3.0-only` for CMake/scripts) at the top of new source files.
   - If you add a new vendored library, font, shader, or `vcpkg` dependency, update [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) and place any required standalone license text in [`licenses/`](licenses/) so it is bundled into `LICENSES.txt` inside the MSIX.

## Pull Request Workflow

1. Fork the repository and create a focused feature or bugfix branch from `main`.
2. Keep commits clean and descriptive.
3. Verify both `cargo test -p xjar-core` and `tests/audio_playout_test.cpp` pass locally.
4. Open a pull request describing the motivation, changes, and how you tested them (including Xbox hardware testing when relevant). Wait for both the `rust-core-tests` and `xbox-msix` CI checks to go green.
