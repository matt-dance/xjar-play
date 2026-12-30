// SPDX-License-Identifier: GPL-3.0-only
//! C ABI exports for `xjar_core.lib` linked into the Xbox C++/WinRT shell.

mod app;
mod egui_frame;
mod ffi_types;
mod mdns;
mod stream;
mod ui;

use std::ffi::{CStr, c_char};
use std::path::PathBuf;

use app::XjarApp;
use ffi_types::{Platform, XjarCallbacks, XjarDisplayInfo, XjarFrame};

pub struct XjarEngine {
    inner: XjarApp,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_create(
    config_dir_utf8: *const c_char,
    display: *const XjarDisplayInfo,
    callbacks: *const XjarCallbacks,
) -> *mut XjarEngine {
    let dir = if config_dir_utf8.is_null() {
        std::env::temp_dir().join("xjar")
    } else {
        // SAFETY: caller passes a valid NUL-terminated UTF-8 path string.
        let s = unsafe { CStr::from_ptr(config_dir_utf8) }.to_string_lossy();
        PathBuf::from(s.as_ref())
    };
    // SAFETY: caller guarantees `display` and `callbacks` are either null or valid pointers.
    let disp = if display.is_null() {
        XjarDisplayInfo::default()
    } else {
        unsafe { *display }
    };
    let cb = if callbacks.is_null() {
        XjarCallbacks::default()
    } else {
        unsafe { *callbacks }
    };
    let app = XjarApp::new(dir, disp, Platform::new(cb));
    Box::into_raw(Box::new(XjarEngine { inner: app }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_destroy(engine: *mut XjarEngine) {
    if !engine.is_null() {
        // SAFETY: `engine` was created by `xjar_create` and is destroyed once.
        drop(unsafe { Box::from_raw(engine) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_set_display(
    engine: *mut XjarEngine,
    display: *const XjarDisplayInfo,
) {
    if engine.is_null() || display.is_null() {
        return;
    }
    // SAFETY: both pointers verified non-null by caller contract.
    unsafe { (*engine).inner.set_display(*display) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_set_clock(engine: *mut XjarEngine, clock_utf8: *const c_char) {
    if engine.is_null() || clock_utf8.is_null() {
        return;
    }
    // SAFETY: caller passes a valid NUL-terminated UTF-8 string on the UI thread.
    let s = unsafe { CStr::from_ptr(clock_utf8) }.to_string_lossy();
    unsafe { (*engine).inner.set_clock(s.as_ref()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_suspend(engine: *mut XjarEngine) {
    if !engine.is_null() {
        // SAFETY: caller owns `engine` on UI thread.
        unsafe { (*engine).inner.suspend() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_resume(engine: *mut XjarEngine) {
    if !engine.is_null() {
        // SAFETY: caller owns `engine` on UI thread.
        unsafe { (*engine).inner.resume() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_nav_key(
    engine: *mut XjarEngine,
    nav_key: u32,
    pressed: bool,
    repeat: bool,
) {
    if !engine.is_null() {
        // SAFETY: caller invokes on UI thread.
        unsafe { (*engine).inner.push_nav_key(nav_key, pressed, repeat) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_text(engine: *mut XjarEngine, text_utf8: *const c_char) {
    if engine.is_null() || text_utf8.is_null() {
        return;
    }
    // SAFETY: `text_utf8` is a valid NUL-terminated string.
    let s = unsafe { CStr::from_ptr(text_utf8) }.to_string_lossy();
    unsafe { (*engine).inner.push_text(s.as_ref()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_set_osk_text(engine: *mut XjarEngine, full_text_utf8: *const c_char) {
    if engine.is_null() || full_text_utf8.is_null() {
        return;
    }
    // SAFETY: `full_text_utf8` is a valid NUL-terminated string.
    let s = unsafe { CStr::from_ptr(full_text_utf8) }.to_string_lossy();
    unsafe { (*engine).inner.set_osk_text(s.as_ref()) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_osk_closed(engine: *mut XjarEngine, submitted: bool) {
    if !engine.is_null() {
        unsafe { (*engine).inner.osk_closed(submitted) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_toggle_control_center(engine: *mut XjarEngine) {
    if !engine.is_null() {
        unsafe { (*engine).inner.toggle_control_center() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_trigger_alt_tab(engine: *mut XjarEngine) {
    if !engine.is_null() {
        unsafe { (*engine).inner.trigger_alt_tab() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_set_chord_hold_progress(engine: *mut XjarEngine, progress: f32) {
    if !engine.is_null() {
        unsafe { (*engine).inner.set_chord_hold_progress(progress) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_gamepad(
    engine: *mut XjarEngine,
    slot: u8,
    active_mask: u16,
    buttons: u32,
    left_trigger: u8,
    right_trigger: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
) {
    if !engine.is_null() {
        // SAFETY: `push_gamepad` only accesses thread-safe atomics and the session mutex.
        unsafe {
            (*engine)
                .inner
                .push_gamepad(slot, active_mask, buttons, left_trigger, right_trigger, lx, ly, rx, ry)
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_key(
    engine: *mut XjarEngine,
    vk: u16,
    pressed: bool,
    modifiers: u8,
) {
    if !engine.is_null() {
        unsafe { (*engine).inner.push_key(vk, pressed, modifiers) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_mouse_move(engine: *mut XjarEngine, dx: i16, dy: i16) {
    if !engine.is_null() {
        unsafe { (*engine).inner.push_mouse_move(dx, dy) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_mouse_button(
    engine: *mut XjarEngine,
    button: u8,
    pressed: bool,
) {
    if !engine.is_null() {
        unsafe { (*engine).inner.push_mouse_button(button, pressed) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_push_mouse_scroll(engine: *mut XjarEngine, delta: i16) {
    if !engine.is_null() {
        unsafe { (*engine).inner.push_mouse_scroll(delta) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_note_frame_presented(
    engine: *mut XjarEngine,
    render_us: u32,
    hdr_active: bool,
    tearing_active: bool,
) {
    if !engine.is_null() {
        unsafe {
            (*engine)
                .inner
                .note_frame_presented(render_us, hdr_active, tearing_active)
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_note_audio(
    engine: *mut XjarEngine,
    decoded_packets: u64,
    audible_packets: u64,
    playing: bool,
) {
    if !engine.is_null() {
        // SAFETY: caller owns `engine` on UI thread.
        unsafe { (*engine).inner.note_audio(decoded_packets, audible_packets, playing) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_tick(
    engine: *mut XjarEngine,
    screen_width: u32,
    screen_height: u32,
    pixels_per_point: f32,
    now_secs: f64,
    out_frame: *mut XjarFrame,
) -> bool {
    if engine.is_null() || out_frame.is_null() {
        return false;
    }
    // SAFETY: caller provides writable `out_frame` on UI thread.
    let out = unsafe { &mut *out_frame };
    unsafe {
        (*engine)
            .inner
            .tick(screen_width, screen_height, pixels_per_point, now_secs, out);
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_is_streaming(engine: *const XjarEngine) -> bool {
    if engine.is_null() {
        return false;
    }
    unsafe { (*engine).inner.is_streaming() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn xjar_wants_game_input(engine: *const XjarEngine) -> bool {
    if engine.is_null() {
        return false;
    }
    unsafe { (*engine).inner.wants_game_input() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn creates_ticks_and_renders_launcher_meshes() {
        let dir = std::env::temp_dir().join(format!("xjar-core-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cdir = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        let disp = XjarDisplayInfo {
            width: 3840,
            height: 2160,
            refresh_hz: 120,
            supports_4k: true,
            supports_120hz: true,
            supports_4k120: true,
            supports_hdr: true,
            supports_vrr: true,
            supports_av1: true,
            ..Default::default()
        };
        let cb = XjarCallbacks::default();
        unsafe {
            let engine = xjar_create(cdir.as_ptr(), &disp, &cb);
            assert!(!engine.is_null());
            let mut frame = XjarFrame::default();
            assert!(xjar_tick(engine, 1920, 1080, 1.0, 0.016, &mut frame));
            assert!(!frame.streaming);
            assert!(frame.mesh_count > 0, "expected egui Launcher to emit meshes");
            assert!(
                frame.textures_set_count > 0,
                "expected egui font atlas texture delta on first frame"
            );
            xjar_destroy(engine);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
