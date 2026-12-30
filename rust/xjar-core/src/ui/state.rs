// SPDX-License-Identifier: GPL-3.0-only
//! Navigation, modals, Quick Menu, Alt-Tab key-sequence state, and smooth animation state.

use egui::{Rect, TextureHandle};
use nightjar_policy::http::{App as HostApp, ServerInfo};

use crate::stream::{AudioProblem, DisplaySync};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsoleTab {
    Favorites = 0,
    Games = 1,
    Pcs = 2,
    Search = 3,
    Settings = 4,
}

impl ConsoleTab {
    pub const ALL: [ConsoleTab; 5] = [
        ConsoleTab::Favorites,
        ConsoleTab::Games,
        ConsoleTab::Pcs,
        ConsoleTab::Search,
        ConsoleTab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConsoleTab::Favorites => "Favorites",
            ConsoleTab::Games => "Games",
            ConsoleTab::Pcs => "PCs",
            ConsoleTab::Search => "Search",
            ConsoleTab::Settings => "Settings",
        }
    }

    pub fn step(self, delta: isize) -> Self {
        let cur = self as isize;
        Self::ALL[(cur + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum QuickMenuRow {
    Resume = 0,
    SwitchWindow = 1,
    ToggleFullscreen = 2,
    StreamStats = 3,
    DisplaySync = 4,
    Disconnect = 5,
    QuitGame = 6,
}

impl QuickMenuRow {
    pub const ALL: [QuickMenuRow; 7] = [
        QuickMenuRow::Resume,
        QuickMenuRow::SwitchWindow,
        QuickMenuRow::ToggleFullscreen,
        QuickMenuRow::StreamStats,
        QuickMenuRow::DisplaySync,
        QuickMenuRow::Disconnect,
        QuickMenuRow::QuitGame,
    ];

    pub fn label(self) -> &'static str {
        match self {
            QuickMenuRow::Resume => "Resume",
            QuickMenuRow::SwitchWindow => "Switch Window (Alt+Tab)",
            QuickMenuRow::ToggleFullscreen => "Toggle Fullscreen (Alt+Enter)",
            QuickMenuRow::StreamStats => "Stream statistics",
            QuickMenuRow::DisplaySync => "Display sync",
            QuickMenuRow::Disconnect => "Disconnect",
            QuickMenuRow::QuitGame => "Quit game on PC",
        }
    }
}

#[derive(Clone, Debug)]
pub enum HostAppsState {
    NotLoaded,
    Loading,
    Loaded(Vec<HostApp>),
    Failed(String),
}

#[derive(Clone)]
pub struct HostView {
    pub uuid: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub online: bool,
    pub paired: bool,
    pub running_game_id: i32,
    pub apps: HostAppsState,
    pub info: Option<ServerInfo>,
}

#[derive(Clone)]
pub struct GameItem {
    pub host_uuid: String,
    pub host_name: String,
    pub app_id: i32,
    #[allow(dead_code)]
    pub app_uuid: String,
    pub title: String,
    pub running: bool,
    pub favorite: bool,
    pub cover: Option<TextureHandle>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Modal {
    None,
    GameDetails {
        host_uuid: String,
        app_id: i32,
        focus: usize,
    },
    PcActions {
        host_uuid: String,
        focus: usize,
    },
    AddPc {
        text: String,
        error: Option<String>,
        focus: usize,
    },
    PairingPin {
        host_uuid: String,
        host_name: String,
        pin: String,
        error: Option<String>,
    },
    ConfirmReplace {
        app_name: String,
        running_name: String,
        focus: usize,
    },
    PcFilter {
        focus: usize,
    },
}

#[derive(Clone, Debug)]
pub enum ScreenOverlay {
    None,
    Connecting {
        app_name: String,
        host_name: String,
        stage: String,
    },
    Error {
        title: String,
        body: String,
        can_retry: bool,
        focus: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamOverlaySnapshot {
    pub app_name: String,
    pub host_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub codec: &'static str,
    pub hdr_active: bool,
    pub tearing_active: bool,
    pub sync: DisplaySync,
    pub stats_shown: bool,
    pub shown_fps: i32,
    pub rtt_ms: i32,
    pub render_tenths_ms: i32,
    pub received_mbps_tenths: i32,
    pub quick_menu_open: bool,
    pub quick_row: usize,
    pub quit_confirm: bool,
    pub quit_confirm_focus: usize,
    pub alt_tab_active: bool,
    pub hold_progress_step: i32, // 0..=60
    pub audio_problem: Option<AudioProblem>,
    pub audio_notice: Option<AudioProblem>,
}

/// Interactive Windows Alt+Tab switcher state and wire key sequence emitter.
#[derive(Clone, Debug, Default)]
pub struct AltTabState {
    pub active: bool,
}

pub const VK_LMENU: u16 = 0xA4;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_TAB: u16 = 0x09;
pub const VK_UP: u16 = 0x26;
pub const VK_DOWN: u16 = 0x28;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_RETURN: u16 = 0x0D;

pub const MOD_SHIFT: u8 = 0x01;
pub const MOD_ALT: u8 = 0x04;
pub const MOD_EXTENDED: u8 = 0x10;

impl AltTabState {
    pub fn begin(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            self.active = true;
            emit(VK_LMENU, true, MOD_ALT);
        }
        emit(VK_TAB, true, MOD_ALT);
        emit(VK_TAB, false, MOD_ALT);
    }

    pub fn next(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            return;
        }
        emit(VK_TAB, true, MOD_ALT);
        emit(VK_TAB, false, MOD_ALT);
    }

    pub fn prev(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            return;
        }
        emit(VK_LSHIFT, true, MOD_ALT | MOD_SHIFT);
        emit(VK_TAB, true, MOD_ALT | MOD_SHIFT);
        emit(VK_TAB, false, MOD_ALT | MOD_SHIFT);
        emit(VK_LSHIFT, false, MOD_ALT);
    }

    pub fn arrow(&mut self, up: bool, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            return;
        }
        let vk = if up { VK_UP } else { VK_DOWN };
        emit(vk, true, MOD_ALT | MOD_EXTENDED);
        emit(vk, false, MOD_ALT | MOD_EXTENDED);
    }

    pub fn confirm(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            return;
        }
        self.active = false;
        emit(VK_LMENU, false, 0);
    }

    pub fn cancel(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if !self.active {
            return;
        }
        self.active = false;
        emit(VK_ESCAPE, true, MOD_ALT);
        emit(VK_ESCAPE, false, MOD_ALT);
        emit(VK_LMENU, false, 0);
    }

    pub fn force_release(&mut self, mut emit: impl FnMut(u16, bool, u8)) {
        if self.active {
            self.active = false;
            emit(VK_LMENU, false, 0);
        }
    }
}

pub fn emit_toggle_fullscreen(mut emit: impl FnMut(u16, bool, u8)) {
    emit(VK_LMENU, true, MOD_ALT);
    emit(VK_RETURN, true, MOD_ALT);
    emit(VK_RETURN, false, MOD_ALT);
    emit(VK_LMENU, false, 0);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPlace {
    pub tab: ConsoleTab,
    pub search_bar: bool,
    pub loading: bool,
    pub filter: Option<String>,
    pub search: String,
}

impl Default for UiPlace {
    fn default() -> Self {
        Self {
            tab: ConsoleTab::Games,
            search_bar: false,
            loading: false,
            filter: None,
            search: String::new(),
        }
    }
}

impl UiPlace {
    pub fn matches(
        &self,
        tab: ConsoleTab,
        search_bar: bool,
        loading: bool,
        filter: Option<&str>,
        search: &str,
    ) -> bool {
        self.tab == tab
            && self.search_bar == search_bar
            && self.loading == loading
            && self.filter.as_deref() == filter
            && self.search == search
    }

    pub fn update(
        &mut self,
        tab: ConsoleTab,
        search_bar: bool,
        loading: bool,
        filter: Option<&str>,
        search: &str,
    ) {
        self.tab = tab;
        self.search_bar = search_bar;
        self.loading = loading;
        match (&mut self.filter, filter) {
            (Some(dst), Some(src)) => {
                if dst != src {
                    dst.clear();
                    dst.push_str(src);
                }
            }
            (dst, src) => *dst = src.map(str::to_owned),
        }
        if self.search != search {
            self.search.clear();
            self.search.push_str(search);
        }
    }
}

pub struct UiMotion {
    pub last_secs: f64,
    pub tab_at: f64,
    pub opened_at: f64,
    pub quick_opened_at: f64,
    pub backdrop_at: f64,
    pub loading_since: f64,
    pub last_tab: ConsoleTab,
    pub last_modal_open: bool,
    pub last_quick_open: bool,
    pub last_place: UiPlace,
    pub last_selected: usize,
    pub tab_line_x: Option<f32>,
    pub tab_line_w: f32,
    pub focus_rect: Option<Rect>,
    pub dialog_focus_rect: Option<Rect>,
    pub scroll_y: f32,
    pub tile_lift: f32,
    pub focus_moving: bool,
    pub ease: f32,
    pub fast_ease: f32,
    pub backdrop_key: Option<(String, i32)>,
    pub backdrop_cur: Option<TextureHandle>,
    pub backdrop_prev: Option<TextureHandle>,
}

impl Default for UiMotion {
    fn default() -> Self {
        Self {
            last_secs: 0.0,
            tab_at: 0.0,
            opened_at: 0.0,
            quick_opened_at: 0.0,
            backdrop_at: 0.0,
            loading_since: 0.0,
            last_tab: ConsoleTab::Games,
            last_modal_open: false,
            last_quick_open: false,
            last_place: UiPlace::default(),
            last_selected: usize::MAX,
            tab_line_x: None,
            tab_line_w: 120.0,
            focus_rect: None,
            dialog_focus_rect: None,
            scroll_y: -1.0,
            tile_lift: 1.0,
            focus_moving: false,
            ease: 1.0,
            fast_ease: 1.0,
            backdrop_key: None,
            backdrop_cur: None,
            backdrop_prev: None,
        }
    }
}

impl UiMotion {
    pub fn step_time(&mut self, now_secs: f64) {
        let dt_ms = if self.last_secs > 0.0 && now_secs > self.last_secs {
            ((now_secs - self.last_secs) * 1000.0).min(100.0) as f32
        } else {
            100.0
        };
        self.last_secs = now_secs;
        self.ease = 1.0 - (-dt_ms / 24.0).exp();
        self.fast_ease = 1.0 - (-dt_ms / 16.0).exp();
    }

    pub fn is_quick_animating(&self, now_secs: f64) -> bool {
        self.focus_moving || now_secs < self.quick_opened_at + 0.18
    }

    pub fn clear_backdrops(&mut self) {
        self.backdrop_key = None;
        self.backdrop_cur = None;
        self.backdrop_prev = None;
    }
}
