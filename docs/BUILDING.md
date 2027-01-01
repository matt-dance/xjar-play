# Building XJAR Play

XJAR Play has two build targets:

1. **Cross-platform unit tests** (Linux, macOS, or Windows) covering the Rust engine/UI state (`xjar-core`) and the C++ audio playout queue (`tests/audio_playout_test.cpp`).
2. **Xbox UWP MSIX package** (Windows 10/11 + Visual Studio 2022 + Nightly Rust + `vcpkg`), mirroring [`.github/workflows/build.yml`](../.github/workflows/build.yml).

---

## 1. Unit Tests (Linux / macOS / Windows)

### Prerequisites

- **Rust** `1.94+` (stable toolchain)
- A **C++20** compiler (`clang++` or `g++` on Linux/macOS)

### Commands

```bash
# Run xjar-core unit tests (do NOT run workspace-wide `cargo test`; vendored
# upstream Nightjar crates omit desktop test fixtures)
cargo test -p xjar-core -- --nocapture

# Compile and run the host C++ audio playout queue tests
c++ -std=c++20 -Wall -Wextra -Werror -fsanitize=address,undefined -Ixbox \
  tests/audio_playout_test.cpp -o /tmp/audio_playout_test
/tmp/audio_playout_test
```

> [!NOTE]
> On ARM64 hosts (such as Apple Silicon Macs), [`.cargo/config.toml`](../.cargo/config.toml) automatically sets the `--cfg aes_armv8 --cfg polyval_armv8` flags required by `nightjar-core`.

---

## 2. Xbox UWP MSIX Package (Windows 10/11)

### Prerequisites

- **Visual Studio 2022** with:
  - *Desktop development with C++*
  - *Universal Windows Platform development* (C++ v143 UWP tools)
  - Windows 11 SDK **`10.0.26100.0`** (with `fxc.exe` shader compiler)
- **Rustup** with the `nightly` toolchain and `rust-src` component (needed to build `std` for Tier-3 target `x86_64-uwp-windows-msvc`)
- **CMake** `3.24+`
- **vcpkg** (`VCPKG_INSTALLATION_ROOT` set to your `vcpkg` clone directory)

### Step-by-Step PowerShell Build

```powershell
# 1. Install Nightly Rust + rust-src and compile xjar_core.lib for UWP
rustup toolchain install nightly --profile minimal --component rust-src
$env:XJAR_VERSION = "0.1.0-xbox"
cargo +nightly build -Z build-std=std,panic_abort --target x86_64-uwp-windows-msvc --release -p xjar-core

# 2. Check out vcpkg at the pinned manifest baseline and install UWP Opus + FFmpeg
$baseline = (Get-Content vcpkg.json | ConvertFrom-Json).'builtin-baseline'
git -C $env:VCPKG_INSTALLATION_ROOT fetch -q origin $baseline
git -C $env:VCPKG_INSTALLATION_ROOT checkout -q -f $baseline
& "$env:VCPKG_INSTALLATION_ROOT\bootstrap-vcpkg.bat" -disableMetrics
& "$env:VCPKG_INSTALLATION_ROOT\vcpkg.exe" install `
  --triplet x64-uwp-release `
  --overlay-triplets=triplets `
  --x-install-root=vcpkg_installed

# 3. Configure CMake for WindowsStore (UWP)
$coreLib = (Resolve-Path "target\x86_64-uwp-windows-msvc\release\xjar_core.lib").Path -replace '\\', '/'
cmake -S . -B build -G "Visual Studio 17 2022" -A x64 `
  "-DCMAKE_SYSTEM_NAME=WindowsStore" `
  "-DCMAKE_SYSTEM_VERSION=10.0.26100.0" `
  "-DCMAKE_VS_WINDOWS_TARGET_PLATFORM_MIN_VERSION=10.0.17763.0" `
  "-DAPPX_VERSION=0.1.0.0" `
  "-DXJAR_CORE_LIB=$coreLib" `
  "-DCMAKE_TOOLCHAIN_FILE=$env:VCPKG_INSTALLATION_ROOT/scripts/buildsystems/vcpkg.cmake" `
  "-DVCPKG_TARGET_TRIPLET=x64-uwp-release" `
  "-DVCPKG_OVERLAY_TRIPLETS=$PWD/triplets" `
  "-DVCPKG_MANIFEST_INSTALL=OFF" `
  "-DVCPKG_INSTALLED_DIR=$PWD/vcpkg_installed"

# 4. Generate a temporary self-signed certificate matching Publisher="CN=XJAR" and build the MSIX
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
```

The signed MSIX package and `Microsoft.VCLibs.x64.14.00.appx` dependency will be written under `out\`.

### 3. Verify Strict Xbox UWP Import Compliance

Xbox Dev Mode refuses to launch binaries that import desktop-only Win32 DLLs (`KERNEL32.dll`, `ADVAPI32.dll`, `SHELL32.dll`, `USER32.dll`, `IPHLPAPI.dll`, `USERENV.dll`, `GDI32.dll`). Verify `XJAR.exe` with `dumpbin`:

```powershell
$exe = Get-ChildItem build -Recurse -Filter XJAR.exe | Select-Object -First 1
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vsPath = & $vswhere -latest -products * -property installationPath
$dumpbin = Get-ChildItem "$vsPath\VC\Tools\MSVC" -Recurse -Filter dumpbin.exe |
  Where-Object FullName -match 'Hostx64\\x64' | Select-Object -First 1
& $dumpbin.FullName /IMPORTS $exe.FullName | Select-String -Pattern '^\s+([A-Za-z0-9._-]+\.dll)\s*$'
```

All system imports must resolve through `api-ms-win-*` OneCoreUAP API sets, `d3d11.dll`, `dxgi.dll`, `xaudio2_9.dll`, `bcrypt.dll`, `ws2_32.dll`, and the UWP C++ runtime (`VCRUNTIME140*`, `MSVCP140*`).
