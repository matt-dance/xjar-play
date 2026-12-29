// SPDX-License-Identifier: GPL-3.0-only
//! C ABI structs and thread-safe platform callback wrapper matching `include/xjar_core.h`.
#![allow(dead_code)]

use std::ffi::{CString, c_char, c_void};

pub const XJAR_CODEC_H264: u32 = 1;
pub const XJAR_CODEC_HEVC: u32 = 2;
pub const XJAR_CODEC_AV1: u32 = 3;

pub const XJAR_UPSCALE_BILINEAR: u32 = 0;
pub const XJAR_UPSCALE_FSR1: u32 = 1;
pub const XJAR_UPSCALE_SGSR1: u32 = 2;

pub const XJAR_CONSOLE_UNKNOWN: u32 = 0;
pub const XJAR_CONSOLE_XBOX_ONE: u32 = 1;
pub const XJAR_CONSOLE_SERIES_S: u32 = 2;
pub const XJAR_CONSOLE_SERIES_X: u32 = 3;

pub const XJAR_NAV_UP: u32 = 1;
pub const XJAR_NAV_DOWN: u32 = 2;
pub const XJAR_NAV_LEFT: u32 = 3;
pub const XJAR_NAV_RIGHT: u32 = 4;
pub const XJAR_NAV_CONFIRM: u32 = 5;
pub const XJAR_NAV_BACK: u32 = 6;
pub const XJAR_NAV_X: u32 = 7;
pub const XJAR_NAV_Y: u32 = 8;
pub const XJAR_NAV_LB: u32 = 9;
pub const XJAR_NAV_RB: u32 = 10;
pub const XJAR_NAV_MENU: u32 = 11;
pub const XJAR_NAV_VIEW: u32 = 12;
pub const XJAR_NAV_BACKSPACE: u32 = 13;
pub const XJAR_NAV_DELETE: u32 = 14;

pub const XJAR_SOUND_NONE: u32 = 0;
pub const XJAR_SOUND_FOCUS_MOVE: u32 = 1;
pub const XJAR_SOUND_TAB_SWITCH: u32 = 2;
pub const XJAR_SOUND_SELECT: u32 = 3;
pub const XJAR_SOUND_BACK: u32 = 4;
pub const XJAR_SOUND_TOGGLE: u32 = 5;
pub const XJAR_SOUND_QUICK_MENU: u32 = 6;
pub const XJAR_SOUND_LAUNCH_GAME: u32 = 7;
pub const XJAR_SOUND_ERROR_SOFT: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XjarDisplayInfo {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub supports_4k: bool,
    pub supports_120hz: bool,
    pub supports_4k120: bool,
    pub supports_hdr: bool,
    pub hdr_active: bool,
    pub supports_vrr: bool,
    pub supports_av1: bool,
    pub console_kind: u32,
}

impl Default for XjarDisplayInfo {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            supports_4k: false,
            supports_120hz: false,
            supports_4k120: false,
            supports_hdr: false,
            hdr_active: false,
            supports_vrr: false,
            supports_av1: false,
            console_kind: XJAR_CONSOLE_UNKNOWN,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct XjarAudioConfig {
    pub sample_rate: u32,
    pub channels: u32,
    pub streams: u32,
    pub coupled_streams: u32,
    pub samples_per_frame: u32,
    pub channel_mapping: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XjarCallbacks {
    pub user: *mut c_void,
    pub log: Option<unsafe extern "C" fn(user: *mut c_void, level: u32, msg_utf8: *const c_char)>,
    pub video_setup: Option<
        unsafe extern "C" fn(
            user: *mut c_void,
            codec: u32,
            width: u32,
            height: u32,
            fps: u32,
            hdr10: bool,
        ) -> bool,
    >,
    pub video_submit: Option<
        unsafe extern "C" fn(
            user: *mut c_void,
            data: *const u8,
            len: usize,
            is_idr: bool,
            pts_us: u64,
        ) -> bool,
    >,
    pub video_stop: Option<unsafe extern "C" fn(user: *mut c_void)>,
    pub audio_init: Option<unsafe extern "C" fn(user: *mut c_void, config: *const XjarAudioConfig) -> bool>,
    pub audio_play: Option<unsafe extern "C" fn(user: *mut c_void, opus_data: *const u8, len: usize)>,
    pub audio_stop: Option<unsafe extern "C" fn(user: *mut c_void)>,
    pub rumble: Option<
        unsafe extern "C" fn(
            user: *mut c_void,
            controller_index: u16,
            low_freq: u16,
            high_freq: u16,
            left_trigger: u16,
            right_trigger: u16,
        ),
    >,
    pub request_display_mode: Option<
        unsafe extern "C" fn(user: *mut c_void, width: u32, height: u32, fps: u32, hdr: bool, vrr: bool),
    >,
    pub osk_show: Option<
        unsafe extern "C" fn(user: *mut c_void, initial_utf8: *const c_char, x: f32, y: f32, w: f32, h: f32),
    >,
    pub osk_hide: Option<unsafe extern "C" fn(user: *mut c_void)>,
    pub ui_sound: Option<unsafe extern "C" fn(user: *mut c_void, cue: u32)>,
}

impl Default for XjarCallbacks {
    fn default() -> Self {
        Self {
            user: std::ptr::null_mut(),
            log: None,
            video_setup: None,
            video_submit: None,
            video_stop: None,
            audio_init: None,
            audio_play: None,
            audio_stop: None,
            rumble: None,
            request_display_mode: None,
            osk_show: None,
            osk_hide: None,
            ui_sound: None,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct XjarVertex {
    pub pos_x: f32,
    pub pos_y: f32,
    pub uv_x: f32,
    pub uv_y: f32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XjarTextureDelta {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub pos_x: u32,
    pub pos_y: u32,
    pub is_partial: bool,
    pub rgba_data: *const u8,
    pub rgba_len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XjarMesh {
    pub texture_id: u64,
    pub clip_min_x: f32,
    pub clip_min_y: f32,
    pub clip_max_x: f32,
    pub clip_max_y: f32,
    pub vertices: *const XjarVertex,
    pub vertex_count: u32,
    pub indices: *const u32,
    pub index_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XjarFrame {
    pub textures_set: *const XjarTextureDelta,
    pub textures_set_count: usize,
    pub textures_free: *const u64,
    pub textures_free_count: usize,
    pub meshes: *const XjarMesh,
    pub mesh_count: usize,
    pub clear_rgba: [f32; 4],
    pub streaming: bool,
    pub streaming_input: bool,
    pub hdr_requested: bool,
    pub vrr_requested: bool,
    pub fast_refresh_requested: bool,
    pub interactive_overlay: bool,
    pub overlay_dirty: bool,
    pub deadzone_pct: u32,
    pub vibration_enabled: bool,
    pub upscaler: u32,
    pub upscale_sharpness: f32,
    pub repaint_after_ms: u32,
}

impl Default for XjarFrame {
    fn default() -> Self {
        Self {
            textures_set: std::ptr::null(),
            textures_set_count: 0,
            textures_free: std::ptr::null(),
            textures_free_count: 0,
            meshes: std::ptr::null(),
            mesh_count: 0,
            clear_rgba: [0.047, 0.055, 0.078, 1.0],
            streaming: false,
            streaming_input: false,
            hdr_requested: false,
            vrr_requested: false,
            fast_refresh_requested: false,
            interactive_overlay: false,
            overlay_dirty: false,
            deadzone_pct: 8,
            vibration_enabled: true,
            upscaler: XJAR_UPSCALE_BILINEAR,
            upscale_sharpness: 0.2,
            repaint_after_ms: 16,
        }
    }
}

/// Thread-safe handle to C platform callbacks provided by the Xbox shell.
#[derive(Clone)]
pub struct Platform {
    cb: XjarCallbacks,
}

// SAFETY: The Xbox shell guarantees its callback user pointer and function pointers outlive
// `xjar_destroy()` and that media/rumble/log callbacks are safe to invoke from worker threads.
unsafe impl Send for Platform {}
unsafe impl Sync for Platform {}

impl Platform {
    pub fn new(cb: XjarCallbacks) -> Self {
        Self { cb }
    }

    pub fn log(&self, level: u32, msg: &str) {
        if let Some(f) = self.cb.log {
            let clean: String = msg.chars().map(|c| if c == '\0' { ' ' } else { c }).collect();
            if let Ok(c) = CString::new(clean) {
                // SAFETY: `c` is NUL-terminated and outlives the synchronous callback.
                unsafe { f(self.cb.user, level, c.as_ptr()) };
            }
        }
    }

    pub fn video_setup(&self, codec: u32, width: u32, height: u32, fps: u32, hdr10: bool) -> bool {
        match self.cb.video_setup {
            Some(f) => unsafe { f(self.cb.user, codec, width, height, fps, hdr10) },
            None => true,
        }
    }

    pub fn video_submit(&self, data: &[u8], is_idr: bool, pts_us: u64) -> bool {
        match self.cb.video_submit {
            Some(f) => unsafe { f(self.cb.user, data.as_ptr(), data.len(), is_idr, pts_us) },
            None => true,
        }
    }

    pub fn video_stop(&self) {
        if let Some(f) = self.cb.video_stop {
            unsafe { f(self.cb.user) };
        }
    }

    pub fn audio_init(&self, cfg: &XjarAudioConfig) -> bool {
        match self.cb.audio_init {
            Some(f) => unsafe { f(self.cb.user, cfg) },
            None => true,
        }
    }

    pub fn audio_play(&self, packet: Option<&[u8]>) {
        if let Some(f) = self.cb.audio_play {
            match packet {
                Some(bytes) => unsafe { f(self.cb.user, bytes.as_ptr(), bytes.len()) },
                None => unsafe { f(self.cb.user, std::ptr::null(), 0) },
            }
        }
    }

    pub fn audio_stop(&self) {
        if let Some(f) = self.cb.audio_stop {
            unsafe { f(self.cb.user) };
        }
    }

    pub fn rumble(
        &self,
        controller_index: u16,
        low_freq: u16,
        high_freq: u16,
        left_trigger: u16,
        right_trigger: u16,
    ) {
        if let Some(f) = self.cb.rumble {
            unsafe {
                f(
                    self.cb.user,
                    controller_index,
                    low_freq,
                    high_freq,
                    left_trigger,
                    right_trigger,
                )
            };
        }
    }

    pub fn request_display_mode(&self, width: u32, height: u32, fps: u32, hdr: bool, vrr: bool) {
        if let Some(f) = self.cb.request_display_mode {
            unsafe { f(self.cb.user, width, height, fps, hdr, vrr) };
        }
    }

    pub fn osk_show(&self, initial: &str, x: f32, y: f32, w: f32, h: f32) {
        if let Some(f) = self.cb.osk_show {
            let clean: String = initial.chars().map(|c| if c == '\0' { ' ' } else { c }).collect();
            if let Ok(c) = CString::new(clean) {
                unsafe { f(self.cb.user, c.as_ptr(), x, y, w, h) };
            }
        }
    }

    pub fn osk_hide(&self) {
        if let Some(f) = self.cb.osk_hide {
            unsafe { f(self.cb.user) };
        }
    }

    pub fn ui_sound(&self, cue: u32) {
        if let Some(f) = self.cb.ui_sound {
            unsafe { f(self.cb.user, cue) };
        }
    }
}
