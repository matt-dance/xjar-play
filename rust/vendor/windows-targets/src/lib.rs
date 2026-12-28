//! UWP-compliant `windows-targets` shim for XJAR Play.
//! On `target_vendor = "uwp"`, links against `WindowsApp.lib` instead of `windows.0.52.0.lib`
//! so `ring` and other dependencies import from OneCoreUAP API sets instead of `kernel32.dll`.
#![no_std]

#[cfg(all(windows, target_vendor = "uwp"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? $(#[$doc:meta])? fn $($function:tt)*) => (
        #[link(name = "windowsapp")]
        unsafe extern $abi {
            $(#[$doc])?
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(all(windows_raw_dylib, not(target_vendor = "uwp"), target_arch = "x86"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? $(#[$doc:meta])? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated")]
        unsafe extern $abi {
            $(#[$doc])?
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(all(windows_raw_dylib, not(target_vendor = "uwp"), not(target_arch = "x86")))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? $(#[$doc:meta])? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        unsafe extern "C" {
            $(#[$doc])?
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(all(windows, not(target_vendor = "uwp"), not(windows_raw_dylib)))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? $(#[$doc:meta])? fn $($function:tt)*) => (
        #[link(name = "windows.0.52.0")]
        unsafe extern $abi {
            $(#[$doc])?
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(all(not(windows), not(windows_raw_dylib)))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? $(#[$doc:meta])? fn $($function:tt)*) => (
        unsafe extern $abi {
            $(#[$doc])?
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}
