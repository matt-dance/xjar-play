// SPDX-License-Identifier: GPL-3.0-only
// Tier-3 Rust nightly std for x86_64-uwp-windows-msvc still references three desktop-only
// import thunks (NtSetInformationFile in Dir::rename, QueryDosDeviceW in get_path_fallback,
// and NtCreateNamedPipeFile in std::process child_pipe) that WindowsApp.lib deliberately omits.
// None of these paths are invoked by XJAR Play on Xbox, so provide UWP-safe fallback thunks
// without linking desktop kernel32.dll or ntdll.dll.
#include <windows.h>

namespace {
constexpr LONG kStatusNotImplemented = static_cast<LONG>(0xC0000002UL);

LONG WINAPI stubNtSetInformationFile(HANDLE, PVOID, PVOID, ULONG, ULONG) noexcept {
    return kStatusNotImplemented;
}

DWORD WINAPI stubQueryDosDeviceW(LPCWSTR, LPWSTR, DWORD) noexcept {
    SetLastError(ERROR_NOT_SUPPORTED);
    return 0;
}

LONG WINAPI stubNtCreateNamedPipeFile(
    PHANDLE, ULONG, PVOID, PVOID, ULONG, ULONG, ULONG,
    ULONG, ULONG, ULONG, ULONG, ULONG, ULONG, PVOID) noexcept {
    return kStatusNotImplemented;
}
} // namespace

extern "C" {
const void* const __imp_NtSetInformationFile = reinterpret_cast<const void*>(&stubNtSetInformationFile);
const void* const __imp_QueryDosDeviceW = reinterpret_cast<const void*>(&stubQueryDosDeviceW);
const void* const __imp_NtCreateNamedPipeFile = reinterpret_cast<const void*>(&stubNtCreateNamedPipeFile);
}
