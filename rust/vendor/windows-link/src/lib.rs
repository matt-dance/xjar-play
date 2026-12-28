//! UWP-compliant `windows-link` shim for XJAR Play.
//! On `target_vendor = "uwp"`, links through `WindowsApp.lib` (OneCoreUAP API sets)
//! instead of `raw-dylib` desktop DLLs like `kernel32.dll`.
#![no_std]

#[cfg(all(windows, target_vendor = "uwp"))]
#[macro_export]
macro_rules! link {
    ("ws2_32.dll" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "ws2_32")]
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    );
    ("bcrypt.dll" $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "bcrypt")]
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    );
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "windowsapp")]
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    );
}

#[cfg(all(windows, not(target_vendor = "uwp"), target_arch = "x86"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated")]
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(all(windows, not(target_vendor = "uwp"), not(target_arch = "x86")))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

#[cfg(not(windows))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        unsafe extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}
