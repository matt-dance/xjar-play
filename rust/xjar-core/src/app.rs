// SPDX-License-Identifier: GPL-3.0-only
//! Core Xbox TV application state machine combining `nightjar-core::hosts::manager::HostManager`,
//! `nightjar-desktop-config::Store` persistence, pure-UDP mDNS discovery, cover art LRU cache,
//! interactive Alt+Tab Window Switcher, live DisplaySync/VRR telemetry, and the XNOW-Play-styled UI.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{LayerId, Order, Pos2, Rect, TextureHandle, Vec2, ViewportId, ViewportInfo};
use nightjar_core::hosts::manager::HostManager;
use nightjar_core::hosts::pairing::{PairSecret, execute_pair_for_entry};
use nightjar_core::hosts::{EndpointSlot, HostEntry};
use nightjar_core::session::Interrupt;
use nightjar_core::wol;
use nightjar_desktop_config::config::{Favourite, Settings, Store, toggle_favourite};
use nightjar_policy::hosts::{DEFAULT_HTTP_PORT, HostReachState};
use nightjar_policy::http::{App as HostApp, AppControl, ServerInfo};

use crate::egui_frame::FramePacker;
use crate::ffi_types::{
    Platform, XJAR_NAV_BACK, XJAR_NAV_BACKSPACE, XJAR_NAV_CONFIRM, XJAR_NAV_DOWN, XJAR_NAV_LB,
    XJAR_NAV_LEFT, XJAR_NAV_MENU, XJAR_NAV_RB, XJAR_NAV_RIGHT, XJAR_NAV_UP, XJAR_NAV_VIEW,
    XJAR_NAV_X, XJAR_NAV_Y, XJAR_SOUND_BACK, XJAR_SOUND_ERROR_SOFT, XJAR_SOUND_FOCUS_MOVE,
    XJAR_SOUND_LAUNCH_GAME, XJAR_SOUND_QUICK_MENU, XJAR_SOUND_SELECT, XJAR_SOUND_TAB_SWITCH,
    XJAR_SOUND_TOGGLE, XjarDisplayInfo, XjarFrame,
};
use crate::mdns::{DiscoveredHost, MdnsBrowser};
use crate::stream::{
    AudioHealth, AudioProblem, DisplaySync, RunningStream, StreamEvent, StreamLaunchArgs,
    StreamSlot, codec_name, spawn_launch,
};
use crate::ui::grid;
use crate::ui::render::{UiSnapshot, draw_shell, draw_stream_overlay};
use crate::ui::settings::{SettingId, cycle_setting};
use crate::ui::state::{
    AltTabState, ConsoleTab, GameItem, HostAppsState, HostView, Modal, QuickMenuRow, ScreenOverlay,
    StreamOverlaySnapshot, UiMotion, emit_toggle_fullscreen,
};
use crate::ui::style::install_fonts;

const MAX_COVER_TEXTURES: usize = 96;
/// How long the pill about missing sound stays up; the Quick Menu keeps showing it.
const AUDIO_NOTICE_SECS: f64 = 12.0;
const MAX_COVERS_IN_FLIGHT: usize = 4;

#[derive(Clone)]
struct LaunchRecord {
    host_uuid: String,
    app_id: i32,
    app_name: String,
    resume: bool,
}

#[derive(Clone, Copy)]
enum OskTarget {
    Search,
    AddPc,
}

enum WorkerEvent {
    HostsChanged,
    MdnsFound(DiscoveredHost),
    Added {
        address: String,
        result: Result<String, String>,
    },
    Paired {
        uuid: String,
        result: Result<(), String>,
    },
    Apps {
        uuid: String,
        result: Result<(Vec<HostApp>, Box<ServerInfo>), String>,
    },
    Cover {
        uuid: String,
        app_id: i32,
        image: egui::ColorImage,
    },
    CoverFailed,
    /// With the launch it belongs to: a cancelled or finished one may still report.
    Stream(u64, StreamEvent),
}

pub struct XjarApp {
    platform: Platform,
    store: Option<Store>,
    manager: Arc<HostManager>,
    _mdns: Option<MdnsBrowser>,
    egui: egui::Context,
    packer: FramePacker,
    settings: Settings,
    favourites: Vec<Favourite>,
    display: XjarDisplayInfo,
    clock_text: String,

    hosts: Vec<HostView>,
    tab: ConsoleTab,
    active_pc_filter: Option<String>,
    selected_game: usize,
    selected_pc: usize,
    search_text: String,
    search_on_results: bool,
    setting_row: usize,
    modal: Modal,
    overlay: ScreenOverlay,
    motion: UiMotion,

    cached_games: Vec<GameItem>,
    games_dirty: bool,

    osk_target: Option<OskTarget>,
    events_tx: Sender<WorkerEvent>,
    events_rx: Receiver<WorkerEvent>,

    last_launch: Option<LaunchRecord>,
    connecting_interrupt: Option<Arc<Interrupt>>,
    connecting_started_at: f64,
    active_stream_name: String,
    active_host_name: String,
    running: Arc<Mutex<Option<RunningStream>>>,
    slot: Arc<StreamSlot>,
    launch_seq: u64,
    streaming_flag: Arc<AtomicBool>,
    wants_game_input_flag: Arc<AtomicBool>,

    quick_menu_open: bool,
    quick_row: usize,
    quit_confirm: bool,
    quit_confirm_focus: usize,
    alt_tab: AltTabState,
    chord_hold_progress: f32,

    // Rolling 1s stream metrics & VRR dirty/cache tracking (mirrors XNOW Play).
    metrics_at_secs: f64,
    rtt_at_secs: f64,
    cached_rtt_ms: i32,
    metrics_last_frames: u64,
    metrics_last_bytes: u64,
    shown_fps: i32,
    received_mbps_tenths: i32,
    drawn_overlay: Option<StreamOverlaySnapshot>,
    last_overlay_viewport: (u32, u32, u32),
    last_stats_log_secs: f64,

    stream_started_secs: f64,
    audio_health: AudioHealth,
    audio_problem: Option<AudioProblem>,
    audio_notice_until: Option<f64>,

    // Cover art LRU cache.
    covers: HashMap<(String, i32), TextureHandle>,
    cover_used: HashMap<(String, i32), u64>,
    cover_requested: HashSet<(String, i32)>,
    covers_in_flight: usize,
    art_frame: u64,
    last_time: f64,
    tab_initialized: bool,
}

impl XjarApp {
    pub fn new(config_dir: PathBuf, display: XjarDisplayInfo, platform: Platform) -> Self {
        let _ = std::fs::create_dir_all(&config_dir);
        let store = Store::at(config_dir.clone()).ok();
        let settings = store
            .as_ref()
            .map(Store::settings)
            .unwrap_or_default();
        let favourites = store
            .as_ref()
            .map(Store::favourites)
            .unwrap_or_default();

        let egui_ctx = egui::Context::default();
        install_fonts(&egui_ctx);

        let (events_tx, events_rx) = mpsc::channel();

        let manager = Arc::new(
            HostManager::open(&config_dir, None).unwrap_or_else(|e| {
                platform.log(2, &format!("HostManager::open fallback: {e}"));
                let tmp = std::env::temp_dir().join("xjar-hosts");
                let _ = std::fs::create_dir_all(&tmp);
                HostManager::open(&tmp, None).expect("fallback HostManager")
            }),
        );
        {
            let tx = events_tx.clone();
            manager.set_listener(Some(Arc::new(move |_| {
                let _ = tx.send(WorkerEvent::HostsChanged);
            })));
        }
        manager.pool().set_device_name("XJAR (Xbox)");
        manager.set_poll_cadence(4_000, 8_000);
        manager.start_polling();

        let mdns = {
            let tx = events_tx.clone();
            Some(MdnsBrowser::start(move |host| {
                let _ = tx.send(WorkerEvent::MdnsFound(host));
            }))
        };

        let mut app = Self {
            platform,
            store,
            manager,
            _mdns: mdns,
            egui: egui_ctx,
            packer: FramePacker::default(),
            settings,
            favourites,
            display,
            clock_text: String::new(),
            hosts: Vec::new(),
            tab: ConsoleTab::Games,
            active_pc_filter: None,
            selected_game: 0,
            selected_pc: 0,
            search_text: String::new(),
            search_on_results: false,
            setting_row: 0,
            modal: Modal::None,
            overlay: ScreenOverlay::None,
            motion: UiMotion::default(),
            cached_games: Vec::new(),
            games_dirty: true,
            osk_target: None,
            events_tx,
            events_rx,
            last_launch: None,
            connecting_interrupt: None,
            connecting_started_at: 0.0,
            active_stream_name: String::new(),
            active_host_name: String::new(),
            running: Arc::new(Mutex::new(None)),
            slot: Arc::default(),
            launch_seq: 0,
            streaming_flag: Arc::new(AtomicBool::new(false)),
            wants_game_input_flag: Arc::new(AtomicBool::new(false)),
            quick_menu_open: false,
            quick_row: 0,
            quit_confirm: false,
            quit_confirm_focus: 0,
            alt_tab: AltTabState::default(),
            chord_hold_progress: 0.0,
            metrics_at_secs: 0.0,
            rtt_at_secs: 0.0,
            cached_rtt_ms: -1,
            metrics_last_frames: 0,
            metrics_last_bytes: 0,
            shown_fps: -1,
            received_mbps_tenths: -1,
            drawn_overlay: None,
            last_overlay_viewport: (0, 0, 0),
            last_stats_log_secs: 0.0,
            stream_started_secs: 0.0,
            audio_health: AudioHealth::default(),
            audio_problem: None,
            audio_notice_until: None,
            covers: HashMap::new(),
            cover_used: HashMap::new(),
            cover_requested: HashSet::new(),
            covers_in_flight: 0,
            art_frame: 0,
            last_time: 0.0,
            tab_initialized: false,
        };
        app.sync_hosts_from_manager();
        app.tab = if app.hosts.iter().any(|h| h.paired) {
            ConsoleTab::Games
        } else {
            ConsoleTab::Pcs
        };
        app.tab_initialized = !app.hosts.is_empty();
        app
    }

    pub fn set_display(&mut self, display: XjarDisplayInfo) {
        self.display = display;
    }

    pub fn set_clock(&mut self, clock: &str) {
        if self.clock_text != clock {
            self.clock_text = clock.to_owned();
        }
    }

    pub fn is_streaming(&self) -> bool {
        self.streaming_flag.load(Ordering::Acquire)
    }

    pub fn wants_game_input(&self) -> bool {
        self.wants_game_input_flag.load(Ordering::Acquire)
    }

    pub fn push_nav_key(&mut self, nav_key: u32, pressed: bool, repeat: bool) {
        if !pressed {
            return;
        }
        let streaming = self.is_streaming();
        if streaming {
            self.handle_stream_nav(nav_key, repeat);
            return;
        }
        if !matches!(self.overlay, ScreenOverlay::None) {
            self.handle_overlay_nav(nav_key);
            return;
        }
        if !matches!(self.modal, Modal::None) {
            self.handle_modal_nav(nav_key);
            return;
        }
        self.handle_tab_nav(nav_key, repeat);
    }

    fn handle_stream_nav(&mut self, nav_key: u32, repeat: bool) {
        if self.alt_tab.active {
            let mut keys = Vec::new();
            let mut emit = |vk, down, mods| keys.push((vk, down, mods));
            match nav_key {
                XJAR_NAV_RIGHT | XJAR_NAV_RB => {
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    self.alt_tab.next(&mut emit);
                }
                XJAR_NAV_LEFT | XJAR_NAV_LB => {
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    self.alt_tab.prev(&mut emit);
                }
                XJAR_NAV_UP => {
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    self.alt_tab.arrow(true, &mut emit);
                }
                XJAR_NAV_DOWN => {
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    self.alt_tab.arrow(false, &mut emit);
                }
                XJAR_NAV_CONFIRM => {
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                    self.alt_tab.confirm(&mut emit);
                }
                XJAR_NAV_BACK => {
                    self.play_ui_sound(XJAR_SOUND_BACK);
                    self.alt_tab.cancel(&mut emit);
                }
                _ => {}
            }
            self.send_raw_keys(&keys);
            self.update_input_flags();
            return;
        }

        if !self.quick_menu_open {
            return;
        }

        if self.quit_confirm {
            match nav_key {
                XJAR_NAV_UP | XJAR_NAV_DOWN | XJAR_NAV_LEFT | XJAR_NAV_RIGHT => {
                    self.quit_confirm_focus = 1 - self.quit_confirm_focus;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_BACK => {
                    self.quit_confirm = false;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
                XJAR_NAV_CONFIRM => {
                    if self.quit_confirm_focus == 1 {
                        self.play_ui_sound(XJAR_SOUND_SELECT);
                        self.quit_active_game_on_pc();
                    } else {
                        self.quit_confirm = false;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                }
                _ => {}
            }
            return;
        }

        let row_count = QuickMenuRow::ALL.len();
        match nav_key {
            XJAR_NAV_UP => {
                self.quick_row = if self.quick_row == 0 { row_count - 1 } else { self.quick_row - 1 };
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_DOWN => {
                self.quick_row = (self.quick_row + 1) % row_count;
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_LEFT | XJAR_NAV_RIGHT if !repeat => {
                let dir = if nav_key == XJAR_NAV_LEFT { -1 } else { 1 };
                match QuickMenuRow::ALL[self.quick_row] {
                    QuickMenuRow::StreamStats => {
                        self.settings.overlay = !self.settings.overlay;
                        self.save_settings();
                        self.play_ui_sound(XJAR_SOUND_TOGGLE);
                    }
                    QuickMenuRow::DisplaySync => {
                        if cycle_setting(&mut self.settings, SettingId::DisplaySync, dir, &self.display) {
                            self.save_settings();
                            self.play_ui_sound(XJAR_SOUND_TOGGLE);
                        }
                    }
                    _ => {}
                }
            }
            XJAR_NAV_BACK => {
                self.quick_menu_open = false;
                self.quit_confirm = false;
                self.update_input_flags();
                self.play_ui_sound(XJAR_SOUND_BACK);
            }
            XJAR_NAV_CONFIRM => match QuickMenuRow::ALL[self.quick_row] {
                QuickMenuRow::Resume => {
                    self.quick_menu_open = false;
                    self.update_input_flags();
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                }
                QuickMenuRow::SwitchWindow => {
                    self.quick_menu_open = false;
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                    self.trigger_alt_tab();
                }
                QuickMenuRow::ToggleFullscreen => {
                    self.quick_menu_open = false;
                    self.update_input_flags();
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                    let mut keys = Vec::new();
                    emit_toggle_fullscreen(|vk, down, mods| keys.push((vk, down, mods)));
                    self.send_raw_keys(&keys);
                }
                QuickMenuRow::StreamStats => {
                    self.settings.overlay = !self.settings.overlay;
                    self.save_settings();
                    self.play_ui_sound(XJAR_SOUND_TOGGLE);
                }
                QuickMenuRow::DisplaySync => {
                    if cycle_setting(&mut self.settings, SettingId::DisplaySync, 1, &self.display) {
                        self.save_settings();
                        self.play_ui_sound(XJAR_SOUND_TOGGLE);
                    }
                }
                QuickMenuRow::Disconnect => {
                    self.play_ui_sound(XJAR_SOUND_BACK);
                    self.stop_active_stream();
                }
                QuickMenuRow::QuitGame => {
                    self.quit_confirm = true;
                    self.quit_confirm_focus = 0;
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                }
            },
            _ => {}
        }
    }

    fn handle_overlay_nav(&mut self, nav_key: u32) {
        match &mut self.overlay {
            ScreenOverlay::Connecting { .. } => {
                // Guard against frame-1 confirm bounce; Back always cancels immediately.
                if nav_key == XJAR_NAV_BACK
                    || (nav_key == XJAR_NAV_CONFIRM && (self.last_time - self.connecting_started_at) >= 0.75)
                {
                    if nav_key == XJAR_NAV_BACK {
                        self.play_ui_sound(XJAR_SOUND_BACK);
                        self.cancel_connecting();
                        self.overlay = ScreenOverlay::None;
                    }
                }
            }
            ScreenOverlay::Error {
                can_retry, focus, ..
            } => {
                let retry = *can_retry;
                match nav_key {
                    XJAR_NAV_LEFT | XJAR_NAV_RIGHT if retry => {
                        *focus = 1 - *focus;
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_BACK => {
                        self.overlay = ScreenOverlay::None;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                    XJAR_NAV_CONFIRM => {
                        let sel = *focus;
                        self.overlay = ScreenOverlay::None;
                        if retry && sel == 0 {
                            if let Some(last) = self.last_launch.clone() {
                                self.start_stream_opts(&last.host_uuid, last.app_id, last.resume, false, false);
                            }
                        } else {
                            self.play_ui_sound(XJAR_SOUND_SELECT);
                        }
                    }
                    _ => {}
                }
            }
            ScreenOverlay::None => {}
        }
    }

    fn handle_modal_nav(&mut self, nav_key: u32) {
        match self.modal.clone() {
            Modal::GameDetails {
                host_uuid,
                app_id,
                focus,
            } => {
                let running = self
                    .hosts
                    .iter()
                    .find(|h| h.uuid == host_uuid)
                    .is_some_and(|h| h.running_game_id == app_id);
                let btn_count = if running { 3 } else { 2 };
                match nav_key {
                    XJAR_NAV_LEFT => {
                        let next = if focus == 0 { btn_count - 1 } else { focus - 1 };
                        self.modal = Modal::GameDetails { host_uuid, app_id, focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_RIGHT => {
                        let next = (focus + 1) % btn_count;
                        self.modal = Modal::GameDetails { host_uuid, app_id, focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_BACK => {
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                    XJAR_NAV_Y | XJAR_NAV_X => {
                        self.toggle_favorite(&host_uuid, app_id);
                    }
                    XJAR_NAV_CONFIRM => {
                        if focus == 0 {
                            self.modal = Modal::None;
                            self.start_stream_opts(&host_uuid, app_id, running, false, false);
                        } else if running && focus == 1 {
                            self.modal = Modal::None;
                            self.quit_remote_app(&host_uuid);
                            self.play_ui_sound(XJAR_SOUND_SELECT);
                        } else {
                            self.toggle_favorite(&host_uuid, app_id);
                        }
                    }
                    _ => {}
                }
            }
            Modal::PcActions { host_uuid, focus } => {
                let Some(h) = self.hosts.iter().find(|x| x.uuid == host_uuid).cloned() else {
                    self.modal = Modal::None;
                    return;
                };
                let mut actions: Vec<&'static str> = Vec::new();
                if h.paired {
                    actions.push("view");
                    actions.push("refresh");
                } else {
                    actions.push("pair");
                }
                actions.push("wake");
                if h.running_game_id != 0 {
                    actions.push("quit");
                }
                actions.push("remove");
                match nav_key {
                    XJAR_NAV_UP => {
                        let next = if focus == 0 { actions.len() - 1 } else { focus - 1 };
                        self.modal = Modal::PcActions { host_uuid, focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_DOWN => {
                        let next = (focus + 1) % actions.len();
                        self.modal = Modal::PcActions { host_uuid, focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_BACK => {
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                    XJAR_NAV_CONFIRM => {
                        let act = actions[focus.min(actions.len() - 1)];
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_SELECT);
                        match act {
                            "view" => {
                                self.active_pc_filter = Some(host_uuid);
                                self.selected_game = 0;
                                self.tab = ConsoleTab::Games;
                                self.games_dirty = true;
                            }
                            "refresh" => self.fetch_apps_for_uuid(&host_uuid),
                            "pair" => self.begin_pair(&host_uuid, &h.name),
                            "wake" => self.wake_host(&host_uuid),
                            "quit" => self.quit_remote_app(&host_uuid),
                            "remove" => {
                                let _ = self.manager.remove_computer(&host_uuid);
                                if self.active_pc_filter.as_deref() == Some(host_uuid.as_str()) {
                                    self.active_pc_filter = None;
                                }
                                self.sync_hosts_from_manager();
                                self.games_dirty = true;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            Modal::AddPc {
                mut text,
                error,
                focus,
            } => match nav_key {
                XJAR_NAV_UP | XJAR_NAV_DOWN => {
                    let next = if focus == 0 { 1 } else { 0 };
                    self.modal = Modal::AddPc { text, error, focus: next };
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_LEFT | XJAR_NAV_RIGHT if focus >= 1 => {
                    let next = if focus == 1 { 2 } else { 1 };
                    self.modal = Modal::AddPc { text, error, focus: next };
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_BACKSPACE => {
                    text.pop();
                    self.modal = Modal::AddPc { text, error: None, focus };
                }
                XJAR_NAV_BACK => {
                    self.close_osk();
                    self.modal = Modal::None;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
                XJAR_NAV_CONFIRM => {
                    if focus == 0 {
                        self.open_osk(OskTarget::AddPc, &text, 620.0, 478.0, 680.0, 64.0);
                    } else if focus == 1 {
                        let trimmed = text.trim().to_owned();
                        if trimmed.is_empty() {
                            self.modal = Modal::AddPc {
                                text,
                                error: Some("Enter an IP address or hostname.".into()),
                                focus: 0,
                            };
                            self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                        } else {
                            self.spawn_add_host(trimmed);
                            self.play_ui_sound(XJAR_SOUND_SELECT);
                        }
                    } else {
                        self.close_osk();
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                }
                _ => {}
            },
            Modal::PairingPin { .. } => {
                if nav_key == XJAR_NAV_BACK {
                    self.modal = Modal::None;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
            }
            Modal::ConfirmReplace {
                app_name,
                running_name,
                focus,
            } => match nav_key {
                XJAR_NAV_LEFT | XJAR_NAV_RIGHT => {
                    self.modal = Modal::ConfirmReplace {
                        app_name,
                        running_name,
                        focus: 1 - focus,
                    };
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_BACK => {
                    self.modal = Modal::None;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
                XJAR_NAV_CONFIRM => {
                    self.modal = Modal::None;
                    if focus == 0
                        && let Some(last) = self.last_launch.clone()
                    {
                        self.start_stream_opts(&last.host_uuid, last.app_id, false, true, false);
                    } else {
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                }
                _ => {}
            },
            Modal::PcFilter { focus } => {
                let count = self.hosts.len() + 1;
                match nav_key {
                    XJAR_NAV_UP => {
                        let next = if focus == 0 { count - 1 } else { focus - 1 };
                        self.modal = Modal::PcFilter { focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_DOWN => {
                        let next = (focus + 1) % count;
                        self.modal = Modal::PcFilter { focus: next };
                        self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                    }
                    XJAR_NAV_BACK => {
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                    XJAR_NAV_CONFIRM => {
                        self.active_pc_filter = if focus == 0 {
                            None
                        } else {
                            self.hosts.get(focus - 1).map(|h| h.uuid.clone())
                        };
                        self.selected_game = 0;
                        self.games_dirty = true;
                        self.modal = Modal::None;
                        self.play_ui_sound(XJAR_SOUND_SELECT);
                    }
                    _ => {}
                }
            }
            Modal::None => {}
        }
    }

    fn handle_tab_nav(&mut self, nav_key: u32, repeat: bool) {
        if nav_key == XJAR_NAV_LB && !repeat {
            self.close_osk();
            self.tab = self.tab.step(-1);
            self.selected_game = 0;
            self.search_on_results = false;
            self.games_dirty = true;
            self.play_ui_sound(XJAR_SOUND_TAB_SWITCH);
            return;
        }
        if nav_key == XJAR_NAV_RB && !repeat {
            self.close_osk();
            self.tab = self.tab.step(1);
            self.selected_game = 0;
            self.search_on_results = false;
            self.games_dirty = true;
            self.play_ui_sound(XJAR_SOUND_TAB_SWITCH);
            return;
        }
        if nav_key == XJAR_NAV_VIEW && !repeat {
            self.close_osk();
            let focus = self
                .active_pc_filter
                .as_deref()
                .and_then(|u| self.hosts.iter().position(|h| h.uuid == u).map(|i| i + 1))
                .unwrap_or(0);
            self.modal = Modal::PcFilter { focus };
            self.play_ui_sound(XJAR_SOUND_SELECT);
            return;
        }
        if nav_key == XJAR_NAV_MENU && !repeat && self.tab != ConsoleTab::Settings {
            self.close_osk();
            self.tab = ConsoleTab::Settings;
            self.games_dirty = true;
            self.play_ui_sound(XJAR_SOUND_TAB_SWITCH);
            return;
        }

        match self.tab {
            ConsoleTab::Favorites | ConsoleTab::Games => self.handle_grid_nav(nav_key),
            ConsoleTab::Search => self.handle_search_nav(nav_key),
            ConsoleTab::Pcs => self.handle_pcs_nav(nav_key),
            ConsoleTab::Settings => self.handle_settings_nav(nav_key),
        }
    }

    fn handle_grid_nav(&mut self, nav_key: u32) {
        let featured = self.tab == ConsoleTab::Games;
        let count = self.visible_games().len();
        if count == 0 {
            match nav_key {
                XJAR_NAV_CONFIRM => {
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                    if self.tab == ConsoleTab::Favorites {
                        self.tab = ConsoleTab::Games;
                    } else {
                        self.tab = ConsoleTab::Pcs;
                    }
                    self.selected_game = 0;
                    self.games_dirty = true;
                }
                XJAR_NAV_Y => {
                    self.refresh_all_online_hosts();
                    self.play_ui_sound(XJAR_SOUND_TOGGLE);
                }
                XJAR_NAV_BACK => {
                    if self.tab == ConsoleTab::Favorites {
                        self.tab = ConsoleTab::Games;
                        self.games_dirty = true;
                        self.play_ui_sound(XJAR_SOUND_BACK);
                    }
                }
                _ => {}
            }
            return;
        }

        let sel = self.selected_game.min(count - 1);
        match nav_key {
            XJAR_NAV_LEFT => {
                self.selected_game = grid::move_selection(sel, count, -1, 0, featured);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_RIGHT => {
                self.selected_game = grid::move_selection(sel, count, 1, 0, featured);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_UP => {
                self.selected_game = grid::move_selection(sel, count, 0, -1, featured);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_DOWN => {
                self.selected_game = grid::move_selection(sel, count, 0, 1, featured);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_X => {
                let (host_uuid, app_id) = {
                    let g = &self.cached_games[sel];
                    (g.host_uuid.clone(), g.app_id)
                };
                self.toggle_favorite(&host_uuid, app_id);
            }
            XJAR_NAV_Y => {
                self.tab = ConsoleTab::Search;
                self.search_on_results = false;
                self.selected_game = 0;
                self.games_dirty = true;
                self.play_ui_sound(XJAR_SOUND_TAB_SWITCH);
            }
            XJAR_NAV_CONFIRM => {
                let (host_uuid, app_id) = {
                    let g = &self.cached_games[sel];
                    (g.host_uuid.clone(), g.app_id)
                };
                self.modal = Modal::GameDetails {
                    host_uuid,
                    app_id,
                    focus: 0,
                };
                self.play_ui_sound(XJAR_SOUND_SELECT);
            }
            XJAR_NAV_BACK => {
                if self.tab != ConsoleTab::Games {
                    self.tab = ConsoleTab::Games;
                    self.selected_game = 0;
                    self.games_dirty = true;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
            }
            _ => {}
        }
    }

    fn handle_search_nav(&mut self, nav_key: u32) {
        let count = self.visible_games().len();
        if !self.search_on_results {
            match nav_key {
                XJAR_NAV_CONFIRM => {
                    let t = self.search_text.clone();
                    self.open_osk(OskTarget::Search, &t, 128.0, 132.0, 1664.0, 58.0);
                    self.play_ui_sound(XJAR_SOUND_SELECT);
                }
                XJAR_NAV_DOWN | XJAR_NAV_Y if count > 0 => {
                    self.search_on_results = true;
                    self.selected_game = 0;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_X => {
                    self.search_text.clear();
                    self.selected_game = 0;
                    self.games_dirty = true;
                    self.play_ui_sound(XJAR_SOUND_TOGGLE);
                }
                XJAR_NAV_BACKSPACE => {
                    self.search_text.pop();
                    self.selected_game = 0;
                    self.games_dirty = true;
                }
                XJAR_NAV_BACK => {
                    self.close_osk();
                    self.tab = ConsoleTab::Games;
                    self.games_dirty = true;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
                _ => {}
            }
            return;
        }

        if count == 0 {
            self.search_on_results = false;
            return;
        }
        let sel = self.selected_game.min(count - 1);
        match nav_key {
            XJAR_NAV_UP if sel < grid::COLUMNS => {
                self.search_on_results = false;
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_UP => {
                self.selected_game = grid::move_selection(sel, count, 0, -1, false);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_DOWN => {
                self.selected_game = grid::move_selection(sel, count, 0, 1, false);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_LEFT => {
                self.selected_game = grid::move_selection(sel, count, -1, 0, false);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_RIGHT => {
                self.selected_game = grid::move_selection(sel, count, 1, 0, false);
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_Y => {
                self.search_on_results = false;
                let t = self.search_text.clone();
                self.open_osk(OskTarget::Search, &t, 128.0, 132.0, 1664.0, 58.0);
                self.play_ui_sound(XJAR_SOUND_SELECT);
            }
            XJAR_NAV_X => {
                let (host_uuid, app_id) = {
                    let g = &self.cached_games[sel];
                    (g.host_uuid.clone(), g.app_id)
                };
                self.toggle_favorite(&host_uuid, app_id);
            }
            XJAR_NAV_CONFIRM => {
                let (host_uuid, app_id) = {
                    let g = &self.cached_games[sel];
                    (g.host_uuid.clone(), g.app_id)
                };
                self.modal = Modal::GameDetails {
                    host_uuid,
                    app_id,
                    focus: 0,
                };
                self.play_ui_sound(XJAR_SOUND_SELECT);
            }
            XJAR_NAV_BACK => {
                self.search_on_results = false;
                self.play_ui_sound(XJAR_SOUND_BACK);
            }
            _ => {}
        }
    }

    fn handle_pcs_nav(&mut self, nav_key: u32) {
        let total = self.hosts.len() + 1; // +1 for Add PC card
        let cols = 3usize;
        let sel = self.selected_pc.min(total - 1);
        match nav_key {
            XJAR_NAV_LEFT => {
                if sel % cols > 0 {
                    self.selected_pc = sel - 1;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
            }
            XJAR_NAV_RIGHT => {
                if sel % cols + 1 < cols && sel + 1 < total {
                    self.selected_pc = sel + 1;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
            }
            XJAR_NAV_UP => {
                if sel >= cols {
                    self.selected_pc = sel - cols;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
            }
            XJAR_NAV_DOWN => {
                if sel + cols < total {
                    self.selected_pc = sel + cols;
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
            }
            XJAR_NAV_X => {
                self.modal = Modal::AddPc {
                    text: String::new(),
                    error: None,
                    focus: 0,
                };
                self.play_ui_sound(XJAR_SOUND_SELECT);
            }
            XJAR_NAV_Y => {
                self.refresh_all_online_hosts();
                self.play_ui_sound(XJAR_SOUND_TOGGLE);
            }
            XJAR_NAV_CONFIRM => {
                if sel >= self.hosts.len() {
                    self.modal = Modal::AddPc {
                        text: String::new(),
                        error: None,
                        focus: 0,
                    };
                } else {
                    let h = &self.hosts[sel];
                    self.modal = Modal::PcActions {
                        host_uuid: h.uuid.clone(),
                        focus: 0,
                    };
                }
                self.play_ui_sound(XJAR_SOUND_SELECT);
            }
            XJAR_NAV_BACK => {
                if self.hosts.iter().any(|h| h.paired) {
                    self.tab = ConsoleTab::Games;
                    self.games_dirty = true;
                    self.play_ui_sound(XJAR_SOUND_BACK);
                }
            }
            _ => {}
        }
    }

    fn handle_settings_nav(&mut self, nav_key: u32) {
        let count = SettingId::ALL.len();
        match nav_key {
            XJAR_NAV_UP => {
                self.setting_row = if self.setting_row == 0 { count - 1 } else { self.setting_row - 1 };
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_DOWN => {
                self.setting_row = (self.setting_row + 1) % count;
                self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
            }
            XJAR_NAV_LEFT | XJAR_NAV_RIGHT | XJAR_NAV_CONFIRM => {
                let dir = if nav_key == XJAR_NAV_LEFT { -1 } else { 1 };
                let id = SettingId::ALL[self.setting_row.min(count - 1)];
                if cycle_setting(&mut self.settings, id, dir, &self.display) {
                    self.save_settings();
                    self.play_ui_sound(XJAR_SOUND_TOGGLE);
                }
            }
            XJAR_NAV_BACK => {
                self.tab = ConsoleTab::Games;
                self.games_dirty = true;
                self.play_ui_sound(XJAR_SOUND_BACK);
            }
            _ => {}
        }
    }

    pub fn push_text(&mut self, text: &str) {
        if self.wants_game_input() {
            if let Ok(guard) = self.running.lock()
                && let Some(stream) = guard.as_ref()
            {
                stream.push_text(text);
            }
            return;
        }
        if text.is_empty() {
            return;
        }
        match &mut self.modal {
            Modal::AddPc {
                text: dst, error, ..
            } => {
                dst.push_str(text);
                *error = None;
            }
            Modal::None if self.tab == ConsoleTab::Search => {
                self.search_text.push_str(text);
                self.selected_game = 0;
                self.games_dirty = true;
            }
            _ => {}
        }
    }

    pub fn set_osk_text(&mut self, full_text: &str) {
        match self.osk_target {
            Some(OskTarget::AddPc) => {
                if let Modal::AddPc { text, error, .. } = &mut self.modal {
                    *text = full_text.to_owned();
                    *error = None;
                }
            }
            Some(OskTarget::Search) => {
                if self.search_text != full_text {
                    self.search_text.clear();
                    self.search_text.push_str(full_text);
                    self.selected_game = 0;
                    self.games_dirty = true;
                }
            }
            None => {}
        }
    }

    pub fn osk_closed(&mut self, submitted: bool) {
        let target = self.osk_target.take();
        if submitted {
            match target {
                Some(OskTarget::AddPc) => {
                    if let Modal::AddPc { text, .. } = &self.modal {
                        let addr = text.trim().to_owned();
                        if !addr.is_empty() {
                            self.spawn_add_host(addr);
                        }
                    }
                }
                Some(OskTarget::Search) => {
                    if !self.visible_games().is_empty() {
                        self.search_on_results = true;
                        self.selected_game = 0;
                    }
                }
                None => {}
            }
        }
    }

    pub fn toggle_control_center(&mut self) {
        if !self.is_streaming() {
            return;
        }
        if self.alt_tab.active {
            self.release_alt_tab();
        }
        self.quick_menu_open = !self.quick_menu_open;
        self.quit_confirm = false;
        if self.quick_menu_open {
            self.quick_row = 0;
            self.chord_hold_progress = 0.0;
        }
        self.update_input_flags();
        self.play_ui_sound(XJAR_SOUND_QUICK_MENU);
    }

    pub fn trigger_alt_tab(&mut self) {
        if !self.is_streaming() {
            return;
        }
        if self.quick_menu_open {
            self.quick_menu_open = false;
            self.quit_confirm = false;
        }
        let mut keys = Vec::new();
        self.alt_tab.begin(|vk, down, mods| keys.push((vk, down, mods)));
        self.send_raw_keys(&keys);
        self.update_input_flags();
        self.play_ui_sound(XJAR_SOUND_QUICK_MENU);
    }

    pub fn set_chord_hold_progress(&mut self, progress: f32) {
        self.chord_hold_progress = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_gamepad(
        &self,
        slot: u8,
        active_mask: u16,
        buttons: u32,
        lt: u8,
        rt: u8,
        lx: i16,
        ly: i16,
        rx: i16,
        ry: i16,
    ) {
        if !self.wants_game_input() {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.push_gamepad(slot, active_mask, buttons, lt, rt, lx, ly, rx, ry);
        }
    }

    pub fn push_key(&self, vk: u16, pressed: bool, modifiers: u8) {
        if !self.wants_game_input() {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.push_key(vk, pressed, modifiers);
        }
    }

    pub fn push_mouse_move(&self, dx: i16, dy: i16) {
        if !self.wants_game_input() {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.push_mouse_move(dx, dy);
        }
    }

    pub fn push_mouse_button(&self, button: u8, pressed: bool) {
        if !self.wants_game_input() {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.push_mouse_button(button, pressed);
        }
    }

    pub fn push_mouse_scroll(&self, delta: i16) {
        if !self.wants_game_input() {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.push_mouse_scroll(delta);
        }
    }

    pub fn note_frame_presented(&self, render_us: u32, hdr_active: bool, tearing_active: bool) {
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.render_us.store(render_us, Ordering::Relaxed);
            stream.hdr_active.store(hdr_active, Ordering::Relaxed);
            stream.tearing_active.store(tearing_active, Ordering::Relaxed);
            stream.presented_frames.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn note_audio(&mut self, decoded_packets: u64, audible_packets: u64, playing: bool) {
        self.audio_health = AudioHealth { decoded_packets, audible_packets, playing };
    }

    fn update_audio_problem(&mut self, now_secs: f64) {
        let received = self.running.lock().ok().and_then(|g| {
            g.as_ref()
                .map(|s| s.audio_packets_received.load(Ordering::Relaxed))
        });
        let Some(received) = received else {
            return;
        };
        let secs = now_secs - self.stream_started_secs;
        let found = AudioProblem::find(secs, received, &self.audio_health);
        if found == self.audio_problem {
            return;
        }
        self.audio_problem = found;
        match found {
            Some(problem) => {
                self.platform.log(
                    1,
                    &format!(
                        "STREAM audio problem: {} after {secs:.0}s rx={received} {:?}",
                        problem.label(),
                        self.audio_health
                    ),
                );
                // One pill per stream; after that it stays in the Quick Menu.
                self.audio_notice_until
                    .get_or_insert(now_secs + AUDIO_NOTICE_SECS);
            }
            None => self.platform.log(0, "STREAM audio recovered"),
        }
    }

    fn audio_notice(&self, now_secs: f64) -> Option<AudioProblem> {
        self.audio_problem
            .filter(|_| self.audio_notice_until.is_some_and(|until| now_secs < until))
    }

    pub fn suspend(&mut self) {
        self.close_osk();
        if self.connecting_interrupt.is_some() {
            self.cancel_connecting();
            self.overlay = ScreenOverlay::None;
        }
        self.stop_active_stream();
        self.slot.drain();
        self.manager.set_polling_paused(true);
        self.drop_all_covers();
    }

    pub fn resume(&mut self) {
        self.manager.set_polling_paused(false);
    }

    pub fn tick(
        &mut self,
        screen_width: u32,
        screen_height: u32,
        pixels_per_point: f32,
        now_secs: f64,
        out: &mut XjarFrame,
    ) {
        self.drain_worker_events();
        self.last_time = now_secs;

        let ppp = pixels_per_point.max(0.5);
        let logical_w = (screen_width.max(1) as f32) / ppp;
        let logical_h = (screen_height.max(1) as f32) / ppp;
        let viewport = (screen_width, screen_height, (ppp * 100.0).round() as u32);

        let streaming = self.is_streaming();
        if streaming {
            self.update_stream_metrics(now_secs);
            self.log_stream_stats_if_due(now_secs);

            let any_visible = self.settings.overlay
                || self.audio_notice(now_secs).is_some()
                || self.quick_menu_open
                || self.alt_tab.active
                || (self.chord_hold_progress > 0.05 && !self.quick_menu_open);
            if !any_visible {
                self.drawn_overlay = None;
                self.last_overlay_viewport = (0, 0, 0);
                self.packer.clear();
                *out = self.base_frame_meta(Duration::from_millis(16), false);
                return;
            }

            let ov = self.current_stream_overlay(now_secs);
            let dirty = self.drawn_overlay.as_ref() != Some(&ov)
                || (ov.quick_menu_open && self.motion.is_quick_animating(now_secs))
                || viewport != self.last_overlay_viewport;

            if !dirty {
                *out = self.base_frame_meta(Duration::from_millis(16), false);
                if self.packer.rebind_cached(out) {
                    return;
                }
            }

            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(logical_w, logical_h))),
                time: Some(now_secs),
                ..Default::default()
            };
            raw.viewports.insert(
                ViewportId::ROOT,
                ViewportInfo {
                    native_pixels_per_point: Some(ppp),
                    focused: Some(true),
                    ..Default::default()
                },
            );
            let egui_ctx = self.egui.clone();
            let mut full_output = egui_ctx.run_ui(raw, |ui| {
                let painter = ui.ctx().layer_painter(LayerId::new(
                    Order::Foreground,
                    egui::Id::unique("xjar_stream_layer"),
                ));
                draw_stream_overlay(&painter, &ov, &self.display, &mut self.motion, now_secs);
            });

            self.drawn_overlay = Some(ov);
            self.last_overlay_viewport = viewport;
            let delay = full_output
                .viewport_output
                .get(&ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::from_millis(16));
            let primitives = self.egui.tessellate(full_output.shapes, ppp);
            *out = self.base_frame_meta(delay, true);
            self.packer
                .pack(&mut full_output.textures_delta, &primitives, ppp, out);
            return;
        }

        // Non-streaming TV shell.
        self.drawn_overlay = None;
        self.last_overlay_viewport = (0, 0, 0);
        self.art_frame += 1;
        self.ensure_games_cache();
        let (games_loading, games_error) = self.games_loading_and_error();
        let max_sel = self.cached_games.len().saturating_sub(1);
        if self.selected_game > max_sel {
            self.selected_game = max_sel;
        }
        if self.selected_pc > self.hosts.len() {
            self.selected_pc = self.hosts.len();
        }
        self.evict_covers();
        self.request_missing_covers();

        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(logical_w, logical_h))),
            time: Some(now_secs),
            ..Default::default()
        };
        raw.viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(ppp),
                focused: Some(true),
                ..Default::default()
            },
        );

        let snap = UiSnapshot {
            now_secs,
            clock_text: &self.clock_text,
            tab: self.tab,
            hosts: &self.hosts,
            active_pc_filter: self.active_pc_filter.as_deref(),
            games: &self.cached_games,
            games_loading,
            games_error: games_error.as_deref(),
            selected_game: self.selected_game,
            selected_pc: self.selected_pc,
            search_text: &self.search_text,
            search_on_results: self.search_on_results,
            keyboard_open: self.osk_target.is_some(),
            setting_row: self.setting_row,
            settings: &self.settings,
            display: &self.display,
            modal: &self.modal,
            overlay: &self.overlay,
        };

        let egui_ctx = self.egui.clone();
        let mut full_output = egui_ctx.run_ui(raw, |ui| {
            let painter = ui.ctx().layer_painter(LayerId::new(
                Order::Background,
                egui::Id::unique("xjar_tv_shell"),
            ));
            draw_shell(&painter, &snap, &mut self.motion);
        });

        let delay = full_output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::from_millis(16));
        let primitives = self.egui.tessellate(full_output.shapes, ppp);
        *out = self.base_frame_meta(delay, true);
        self.packer
            .pack(&mut full_output.textures_delta, &primitives, ppp, out);
    }

    fn current_stream_overlay(&mut self, now_secs: f64) -> StreamOverlaySnapshot {
        let sync = DisplaySync::from_settings(&self.settings, &self.display);
        let hold_step = if self.chord_hold_progress > 0.05 && !self.quick_menu_open {
            (self.chord_hold_progress.clamp(0.0, 1.0) * 60.0).round() as i32
        } else {
            0
        };
        let refresh_rtt = self.rtt_at_secs <= 0.0
            || now_secs < self.rtt_at_secs
            || now_secs - self.rtt_at_secs >= 0.25;
        let (width, height, fps, bitrate_kbps, codec, hdr_active, tearing_active, render_us) =
            self.running
                .lock()
                .ok()
                .and_then(|g| {
                    g.as_ref().map(|s| {
                        if refresh_rtt {
                            let st = s.session.stats();
                            self.cached_rtt_ms = st
                                .rtt
                                .map_or(-1, |(r, _)| (r.as_secs_f32() * 1000.0).round() as i32);
                            self.rtt_at_secs = now_secs;
                        }
                        (
                            s.width,
                            s.height,
                            s.fps,
                            s.bitrate_kbps,
                            codec_name(s.codec.load(Ordering::Relaxed)),
                            s.hdr_active.load(Ordering::Relaxed),
                            s.tearing_active.load(Ordering::Relaxed),
                            s.render_us.load(Ordering::Relaxed),
                        )
                    })
                })
                .unwrap_or((0, 0, 0, 0, "Video", false, false, 0));

        let qm = self.quick_menu_open;
        let render_tenths_ms = if qm && render_us > 0 {
            ((render_us + 50) / 100) as i32
        } else {
            -1
        };

        StreamOverlaySnapshot {
            app_name: self.active_stream_name.clone(),
            host_name: self.active_host_name.clone(),
            width,
            height,
            fps,
            bitrate_kbps,
            codec,
            hdr_active: qm && hdr_active,
            tearing_active: qm && tearing_active,
            sync: if qm { sync } else { DisplaySync::Vsync },
            stats_shown: self.settings.overlay,
            shown_fps: self.shown_fps,
            rtt_ms: self.cached_rtt_ms,
            render_tenths_ms,
            received_mbps_tenths: self.received_mbps_tenths,
            quick_menu_open: qm,
            quick_row: if qm { self.quick_row } else { 0 },
            quit_confirm: qm && self.quit_confirm,
            quit_confirm_focus: if qm { self.quit_confirm_focus } else { 0 },
            alt_tab_active: self.alt_tab.active,
            hold_progress_step: hold_step,
            audio_problem: self.audio_problem.filter(|_| qm),
            audio_notice: self.audio_notice(now_secs).filter(|_| !qm),
        }
    }

    fn update_stream_metrics(&mut self, now_secs: f64) {
        if self.metrics_at_secs <= 0.0 || now_secs < self.metrics_at_secs {
            self.metrics_at_secs = now_secs;
            return;
        }
        let dt = now_secs - self.metrics_at_secs;
        if dt < 1.0 {
            return;
        }
        if let Ok(guard) = self.running.lock()
            && let Some(s) = guard.as_ref()
        {
            let frames = s.presented_frames.load(Ordering::Relaxed);
            let bytes = s.video_bytes_rx.load(Ordering::Relaxed);
            let df = frames.saturating_sub(self.metrics_last_frames);
            let db = bytes.saturating_sub(self.metrics_last_bytes);
            self.shown_fps = ((df as f64) / dt).round() as i32;
            let mbps = ((db as f64) * 8.0) / (dt * 1_000_000.0);
            self.received_mbps_tenths = (mbps * 10.0).round() as i32;
            self.metrics_last_frames = frames;
            self.metrics_last_bytes = bytes;
        }
        self.metrics_at_secs = now_secs;
        self.update_audio_problem(now_secs);
    }

    fn log_stream_stats_if_due(&mut self, now_secs: f64) {
        if now_secs - self.last_stats_log_secs < 10.0 {
            return;
        }
        self.last_stats_log_secs = now_secs;
        let line = self.running.lock().ok().and_then(|g| {
            g.as_ref().map(|s| {
                let st = s.session.stats();
                let rtt_ms = st.rtt.map_or(0.0, |(rtt, _)| rtt.as_secs_f32() * 1000.0);
                let render_ms = s.render_us.load(Ordering::Relaxed) as f32 / 1000.0;
                let cname = codec_name(s.codec.load(Ordering::Relaxed));
                let aud_cb = s.audio_packets_received.load(Ordering::Relaxed);
                let tearing = s.tearing_active.load(Ordering::Relaxed);
                format!(
                    "STREAM stats codec={cname} {}x{}@{} fps={} mbps={:.1} br={}kbps tearing={} rtt={:.1}ms render={:.1}ms drops={} dec_drops={} q_ovf={} fec_rec={} need_idr={} rx_pkts={} aud_rx={} aud_cb={} aud_dec_fail={} aud_inv={}",
                    s.width,
                    s.height,
                    s.fps,
                    self.shown_fps,
                    (self.received_mbps_tenths.max(0) as f32) / 10.0,
                    s.bitrate_kbps,
                    tearing as u8,
                    rtt_ms,
                    render_ms,
                    st.video.frame_drops,
                    st.video.decoder_drops,
                    st.decode_queue_overflows,
                    st.video.packets_recovered,
                    st.frames_need_idr,
                    st.video.packets_received,
                    st.audio_packets,
                    aud_cb,
                    st.audio.decrypt_failures,
                    st.audio.packet_count_invalid
                )
            })
        });
        if let Some(msg) = line {
            self.platform.log(0, &msg);
        }
    }

    fn base_frame_meta(&self, repaint_delay: Duration, overlay_dirty: bool) -> XjarFrame {
        let streaming = self.is_streaming();
        let sync = DisplaySync::from_settings(&self.settings, &self.display);
        let hdr = streaming && self.settings.hdr && self.display.supports_hdr;
        let tearing = streaming && sync.tearing_requested(&self.display);
        let fast_refresh = streaming && sync.fast_refresh_requested(&self.display);
        let interactive_overlay = streaming
            && (self.quick_menu_open || self.alt_tab.active || self.chord_hold_progress > 0.0);
        let repaint_ms = if repaint_delay > Duration::from_secs(1) {
            1000
        } else {
            repaint_delay.as_millis().clamp(1, 1000) as u32
        };
        XjarFrame {
            clear_rgba: if streaming {
                [0.0, 0.0, 0.0, 0.0]
            } else {
                [0.047, 0.055, 0.078, 1.0]
            },
            streaming,
            streaming_input: self.wants_game_input(),
            hdr_requested: hdr,
            vrr_requested: tearing,
            fast_refresh_requested: fast_refresh,
            interactive_overlay,
            overlay_dirty,
            deadzone_pct: self.settings.deadzone.clamp(0, 30),
            vibration_enabled: !self.settings.disable_rumble,
            repaint_after_ms: repaint_ms,
            ..Default::default()
        }
    }

    fn ensure_games_cache(&mut self) {
        if !self.games_dirty {
            return;
        }
        self.games_dirty = false;
        let query = self.search_text.trim().to_ascii_lowercase();
        let mut items = Vec::new();
        for host in &self.hosts {
            if let Some(filter) = &self.active_pc_filter
                && host.uuid != *filter
            {
                continue;
            }
            if !host.paired {
                continue;
            }
            if let HostAppsState::Loaded(apps) = &host.apps {
                for app in apps {
                    // Skip internal control-only tiles from the TV game grid.
                    if app.control != AppControl::None {
                        continue;
                    }
                    let is_fav = self.is_favorite(&host.uuid, app.id);
                    if self.tab == ConsoleTab::Favorites && !is_fav {
                        continue;
                    }
                    if self.tab == ConsoleTab::Search
                        && !query.is_empty()
                        && !app.name.to_ascii_lowercase().contains(&query)
                    {
                        continue;
                    }
                    let key = (host.uuid.clone(), app.id);
                    items.push(GameItem {
                        host_uuid: host.uuid.clone(),
                        host_name: host.name.clone(),
                        app_id: app.id,
                        app_uuid: app.uuid.clone(),
                        title: app.name.clone(),
                        running: host.running_game_id == app.id && host.running_game_id != 0,
                        favorite: is_fav,
                        cover: self.covers.get(&key).cloned(),
                    });
                }
            }
        }
        items.sort_by(|a, b| {
            b.running
                .cmp(&a.running)
                .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
        });
        self.cached_games = items;
    }

    fn visible_games(&mut self) -> &[GameItem] {
        self.ensure_games_cache();
        &self.cached_games
    }

    fn games_loading_and_error(&self) -> (bool, Option<String>) {
        let mut any_loading = false;
        let mut first_err: Option<String> = None;
        for host in &self.hosts {
            if let Some(filter) = &self.active_pc_filter
                && host.uuid != *filter
            {
                continue;
            }
            if !host.paired {
                continue;
            }
            match &host.apps {
                HostAppsState::Loading => any_loading = true,
                HostAppsState::Failed(msg) if first_err.is_none() => first_err = Some(msg.clone()),
                _ => {}
            }
        }
        (any_loading, first_err)
    }

    fn is_favorite(&self, host_uuid: &str, app_id: i32) -> bool {
        let id = app_id.max(0) as u32;
        self.favourites
            .iter()
            .any(|f| f.host == host_uuid && f.app_id == id)
    }

    fn toggle_favorite(&mut self, host_uuid: &str, app_id: i32) {
        let title = self
            .hosts
            .iter()
            .find(|h| h.uuid == host_uuid)
            .and_then(|h| match &h.apps {
                HostAppsState::Loaded(apps) => apps.iter().find(|a| a.id == app_id).map(|a| a.name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| format!("App {app_id}"));
        let fav = Favourite {
            host: host_uuid.to_owned(),
            install_id: String::new(),
            app_id: app_id.max(0) as u32,
            title,
        };
        toggle_favourite(&mut self.favourites, fav);
        self.games_dirty = true;
        if let Some(store) = &self.store {
            let _ = store.save_favourites(&self.favourites);
        }
        self.play_ui_sound(XJAR_SOUND_TOGGLE);
    }

    fn save_settings(&self) {
        if let Some(store) = &self.store {
            let _ = store.save_settings(&self.settings);
        }
    }

    fn open_osk(&mut self, target: OskTarget, initial: &str, x: f32, y: f32, w: f32, h: f32) {
        self.osk_target = Some(target);
        self.platform.osk_show(initial, x, y, w, h);
    }

    fn close_osk(&mut self) {
        if self.osk_target.take().is_some() {
            self.platform.osk_hide();
        }
    }

    fn send_raw_keys(&self, keys: &[(u16, bool, u8)]) {
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            for &(vk, pressed, mods) in keys {
                stream.push_key(vk, pressed, mods);
            }
        }
    }

    fn release_alt_tab(&mut self) {
        let mut keys = Vec::new();
        self.alt_tab.force_release(|vk, down, mods| keys.push((vk, down, mods)));
        if !keys.is_empty() {
            self.send_raw_keys(&keys);
        }
    }

    fn drain_worker_events(&mut self) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                WorkerEvent::HostsChanged => self.sync_hosts_from_manager(),
                WorkerEvent::MdnsFound(host) => {
                    let manager = Arc::clone(&self.manager);
                    let entry = make_host_entry(
                        host.instance,
                        host.address.to_string(),
                        host.port,
                        false,
                    );
                    let _ = std::thread::Builder::new()
                        .name("xjar-mdns-add".into())
                        .spawn(move || {
                            let _ = manager.add_computer_blocking(entry);
                        });
                }
                WorkerEvent::Added { address, result } => match result {
                    Ok(_) => {
                        self.close_osk();
                        self.sync_hosts_from_manager();
                        if matches!(self.modal, Modal::AddPc { .. }) {
                            self.modal = Modal::None;
                        }
                    }
                    Err(msg) => {
                        self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                        self.modal = Modal::AddPc {
                            text: address,
                            error: Some(msg),
                            focus: 0,
                        };
                    }
                },
                WorkerEvent::Paired { uuid, result } => {
                    self.sync_hosts_from_manager();
                    match result {
                        Ok(()) => {
                            self.modal = Modal::None;
                            self.fetch_apps_for_uuid(&uuid);
                            self.tab = ConsoleTab::Games;
                        }
                        Err(msg) => {
                            self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                            self.platform.log(2, &format!("PAIR failed: {msg}"));
                            if let Modal::PairingPin { host_name, pin, .. } = &self.modal {
                                self.modal = Modal::PairingPin {
                                    host_uuid: uuid,
                                    host_name: host_name.clone(),
                                    pin: pin.clone(),
                                    error: Some(format!("Pairing failed: {msg}")),
                                };
                            }
                        }
                    }
                }
                WorkerEvent::Apps { uuid, result } => {
                    if let Some(host) = self.hosts.iter_mut().find(|h| h.uuid == uuid) {
                        match result {
                            Ok((apps, info)) => {
                                host.running_game_id = info.current_game;
                                host.apps = HostAppsState::Loaded(apps);
                                host.info = Some(*info);
                            }
                            Err(msg) => {
                                host.apps = HostAppsState::Failed(msg);
                            }
                        }
                        self.games_dirty = true;
                    }
                }
                WorkerEvent::Cover {
                    uuid,
                    app_id,
                    image,
                } => {
                    self.covers_in_flight = self.covers_in_flight.saturating_sub(1);
                    let tex = self.egui.load_texture(
                        format!("cover-{uuid}-{app_id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    let key = (uuid, app_id);
                    self.cover_used.insert(key.clone(), self.art_frame);
                    self.covers.insert(key, tex);
                    self.games_dirty = true;
                }
                WorkerEvent::CoverFailed => {
                    self.covers_in_flight = self.covers_in_flight.saturating_sub(1);
                }
                WorkerEvent::Stream(seq, sev) if seq != self.launch_seq => {
                    if let StreamEvent::Started(stream) = sev {
                        self.slot.stop_in_background(move || stream.stop());
                    }
                }
                WorkerEvent::Stream(_, sev) => match sev {
                    StreamEvent::Stage(stage) => {
                        if let ScreenOverlay::Connecting { stage: dst, .. } = &mut self.overlay {
                            *dst = stage;
                        }
                    }
                    StreamEvent::Started(running) => {
                        self.connecting_interrupt = None;
                        self.overlay = ScreenOverlay::None;
                        self.modal = Modal::None;
                        self.close_osk();
                        self.manager.set_polling_paused(true);

                        self.active_stream_name = running.app_name.clone();
                        self.active_host_name = self.host_name(&running.host_uuid);
                        if let Ok(mut guard) = self.running.lock() {
                            *guard = Some(*running);
                        }
                        self.streaming_flag.store(true, Ordering::Release);
                        self.quick_menu_open = false;
                        self.quit_confirm = false;
                        self.alt_tab.active = false;
                        self.chord_hold_progress = 0.0;
                        self.metrics_at_secs = self.last_time;
                        self.rtt_at_secs = 0.0;
                        self.cached_rtt_ms = -1;
                        self.metrics_last_frames = 0;
                        self.metrics_last_bytes = 0;
                        self.shown_fps = -1;
                        self.received_mbps_tenths = -1;
                        self.drawn_overlay = None;
                        self.last_overlay_viewport = (0, 0, 0);
                        self.last_stats_log_secs = self.last_time;
                        self.stream_started_secs = self.last_time;
                        self.audio_health = AudioHealth::default();
                        self.audio_problem = None;
                        self.audio_notice_until = None;
                        self.update_input_flags();
                        self.play_ui_sound(XJAR_SOUND_LAUNCH_GAME);
                    }
                    StreamEvent::NeedsConfirmReplace { running } => {
                        self.connecting_interrupt = None;
                        self.overlay = ScreenOverlay::None;
                        let app_name = self
                            .last_launch
                            .as_ref()
                            .map(|l| l.app_name.clone())
                            .unwrap_or_else(|| "this app".into());
                        self.modal = Modal::ConfirmReplace {
                            app_name,
                            running_name: running,
                            focus: 0,
                        };
                    }
                    StreamEvent::Failed(msg) => {
                        self.connecting_interrupt = None;
                        self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                        self.platform.log(2, &format!("STREAM launch failed: {msg}"));
                        let title = self
                            .last_launch
                            .as_ref()
                            .map(|l| format!("Could not start {}", l.app_name))
                            .unwrap_or_else(|| "Could not start stream".into());
                        self.overlay = ScreenOverlay::Error {
                            title,
                            body: msg,
                            can_retry: self.last_launch.is_some(),
                            focus: 0,
                        };
                    }
                    StreamEvent::Terminated(code) => {
                        let name = self.active_stream_name.clone();
                        self.platform.log(1, &format!("STREAM terminated code={code}"));
                        // It may end before it was reported as started.
                        self.cancel_connecting();
                        self.stop_active_stream();
                        if code != 0 {
                            self.overlay = ScreenOverlay::Error {
                                title: if name.is_empty() {
                                    "Stream disconnected".into()
                                } else {
                                    format!("{name} ended unexpectedly")
                                },
                                body: format!("The connection ended with error code {code}."),
                                can_retry: self.last_launch.is_some(),
                                focus: 0,
                            };
                        }
                    }
                },
            }
        }
    }

    fn spawn_add_host(&self, address: String) {
        let (host, port) = parse_host_port(&address);
        let manager = Arc::clone(&self.manager);
        let tx = self.events_tx.clone();
        let _ = std::thread::Builder::new()
            .name("xjar-add-pc".into())
            .spawn(move || {
                let candidate = make_host_entry(host.clone(), host, port, true);
                let res = match manager.add_typed_computer(candidate) {
                    Ok(snap) => Ok(snap.entry.shared.unique_id),
                    Err(e) => Err(format!("Could not reach PC ({e:?})")),
                };
                let _ = tx.send(WorkerEvent::Added {
                    address,
                    result: res,
                });
            });
    }

    fn begin_pair(&mut self, uuid: &str, name: &str) {
        let pin = generate_pin();
        self.modal = Modal::PairingPin {
            host_uuid: uuid.to_owned(),
            host_name: name.to_owned(),
            pin: pin.clone(),
            error: None,
        };
        let manager = Arc::clone(&self.manager);
        let tx = self.events_tx.clone();
        let uuid_owned = uuid.to_owned();
        let _ = std::thread::Builder::new()
            .name("xjar-pair".into())
            .spawn(move || {
                let res = (|| -> Result<(), String> {
                    let snap = manager
                        .get_snapshot(&uuid_owned)
                        .ok_or_else(|| "PC no longer exists".to_owned())?;
                    let ep = snap.request_endpoint();
                    let (client, _) = manager
                        .pool()
                        .take(
                            &ep.address,
                            ep.port,
                            snap.request_https_port(),
                            snap.entry.server_certificate_der().as_deref(),
                        )
                        .map_err(|e| e.to_string())?;
                    let cert = execute_pair_for_entry(&client, &PairSecret::Pin(pin), &snap.entry, false)
                        .map_err(|k| format!("{k:?}"))?;
                    let mut updated = snap.entry.clone();
                    updated.set_server_certificate_der(Some(&cert));
                    manager.upsert_tuple(updated);
                    let _ = manager.poll_host(&uuid_owned, true);
                    Ok(())
                })();
                let _ = tx.send(WorkerEvent::Paired {
                    uuid: uuid_owned,
                    result: res,
                });
            });
    }

    fn wake_host(&self, uuid: &str) {
        if let Some(snap) = self.manager.get_snapshot(uuid) {
            let mac = snap.entry.shared.mac.clone();
            let wake_macs = snap.entry.shared.wake_macs.clone();
            let wake_broadcasts = snap.entry.shared.wake_broadcasts.clone();
            let own_wake_macs = snap.entry.shared.own_wake_macs.clone();
            let ep = snap.request_endpoint();
            let endpoints = vec![(ep.address, ep.port)];
            let _ = std::thread::spawn(move || {
                let wake_host = wol::WakeHost {
                    mac: mac.as_deref(),
                    endpoints: &endpoints,
                    wake_macs: &wake_macs,
                    wake_broadcasts: &wake_broadcasts,
                    own_wake_macs: &own_wake_macs,
                    fallback_http_port: DEFAULT_HTTP_PORT,
                };
                let links = wol::Links::default();
                if let Ok(plan) = wol::plan(&wake_host, &links) {
                    let _ = wol::send_udp(&plan);
                }
            });
        }
    }

    fn refresh_all_online_hosts(&mut self) {
        let uuids: Vec<String> = self
            .hosts
            .iter()
            .filter(|h| h.online && h.paired)
            .map(|h| h.uuid.clone())
            .collect();
        for u in uuids {
            self.fetch_apps_for_uuid(&u);
        }
    }

    fn fetch_apps_for_uuid(&mut self, uuid: &str) {
        if let Some(host) = self.hosts.iter_mut().find(|h| h.uuid == uuid) {
            host.apps = HostAppsState::Loading;
            self.games_dirty = true;
        }
        let manager = Arc::clone(&self.manager);
        let tx = self.events_tx.clone();
        let uuid_owned = uuid.to_owned();
        let _ = std::thread::Builder::new()
            .name("xjar-apps".into())
            .spawn(move || {
                let res = (|| -> Result<(Vec<HostApp>, Box<ServerInfo>), String> {
                    let snap = manager
                        .get_snapshot(&uuid_owned)
                        .ok_or_else(|| "Host not found".to_owned())?;
                    let ep = snap.request_endpoint();
                    let client = manager
                        .pool()
                        .borrow(
                            &ep.address,
                            ep.port,
                            snap.request_https_port(),
                            snap.entry.server_certificate_der().as_deref(),
                        )
                        .map_err(|e| e.to_string())?;
                    let info = client.server_info_https().map_err(|e| e.to_string())?;
                    let apps = client
                        .app_list(&info.capabilities)
                        .map_err(|e| e.to_string())?;
                    Ok((apps, Box::new(info)))
                })();
                let _ = tx.send(WorkerEvent::Apps {
                    uuid: uuid_owned,
                    result: res,
                });
            });
    }

    fn request_missing_covers(&mut self) {
        if self.covers_in_flight >= MAX_COVERS_IN_FLIGHT || self.cached_games.is_empty() {
            return;
        }
        let budget = MAX_COVERS_IN_FLIGHT - self.covers_in_flight;
        let mut to_fetch = Vec::with_capacity(budget);
        for g in &self.cached_games[self.cover_window()] {
            if to_fetch.len() >= budget {
                break;
            }
            if g.cover.is_some() {
                continue;
            }
            let key = (g.host_uuid.clone(), g.app_id);
            if !self.cover_requested.contains(&key) && !self.covers.contains_key(&key) {
                self.cover_requested.insert(key.clone());
                to_fetch.push(key);
            }
        }
        for (uuid, app_id) in to_fetch {
            self.covers_in_flight += 1;
            let manager = Arc::clone(&self.manager);
            let tx = self.events_tx.clone();
            let _ = std::thread::Builder::new()
                .name("xjar-cover".into())
                .spawn(move || {
                    let loaded = (|| -> Option<egui::ColorImage> {
                        let snap = manager.get_snapshot(&uuid)?;
                        let ep = snap.request_endpoint();
                        let client = manager
                            .pool()
                            .borrow(
                                &ep.address,
                                ep.port,
                                snap.request_https_port(),
                                snap.entry.server_certificate_der().as_deref(),
                            )
                            .ok()?;
                        let bytes = client.box_art(app_id).ok()?;
                        let img = image::load_from_memory(&bytes).ok()?;
                        let thumb = img
                            .resize(320, 440, image::imageops::FilterType::Triangle)
                            .to_rgba8();
                        let size = [thumb.width() as usize, thumb.height() as usize];
                        Some(egui::ColorImage::from_rgba_unmultiplied(size, thumb.as_raw()))
                    })();
                    match loaded {
                        Some(image) => {
                            let _ = tx.send(WorkerEvent::Cover { uuid, app_id, image });
                        }
                        None => {
                            let _ = tx.send(WorkerEvent::CoverFailed);
                        }
                    }
                });
        }
    }

    fn start_stream_opts(
        &mut self,
        host_uuid: &str,
        app_id: i32,
        resume: bool,
        confirm_replace: bool,
        quit_first: bool,
    ) {
        if self.connecting_interrupt.is_some() || self.is_streaming() {
            return;
        }
        let Some(snap) = self.manager.get_snapshot(host_uuid) else {
            self.overlay = ScreenOverlay::Error {
                title: "Could not start stream".into(),
                body: "Selected PC could not be found.".into(),
                can_retry: false,
                focus: 0,
            };
            return;
        };
        let ep = snap.request_endpoint();
        let (client, _) = match self.manager.pool().take(
            &ep.address,
            ep.port,
            snap.request_https_port(),
            snap.entry.server_certificate_der().as_deref(),
        ) {
            Ok(pair) => pair,
            Err(e) => {
                self.overlay = ScreenOverlay::Error {
                    title: "Could not connect to PC".into(),
                    body: format!("{e}"),
                    can_retry: false,
                    focus: 0,
                };
                return;
            }
        };
        let Some(info) = snap.server_info.clone().or_else(|| {
            self.hosts
                .iter()
                .find(|h| h.uuid == host_uuid)
                .and_then(|h| h.info.clone())
        }) else {
            self.overlay = ScreenOverlay::Error {
                title: "Waiting for PC details".into(),
                body: "Try again in a moment.".into(),
                can_retry: false,
                focus: 0,
            };
            self.fetch_apps_for_uuid(host_uuid);
            return;
        };

        let host_name = self.host_name(host_uuid);
        let (app_name, app_uuid, running_app_name) = self
            .hosts
            .iter()
            .find(|h| h.uuid == host_uuid)
            .map(|h| match &h.apps {
                HostAppsState::Loaded(apps) => {
                    let app = apps.iter().find(|a| a.id == app_id);
                    let name = app
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| format!("App {app_id}"));
                    let auuid = app.map(|a| a.uuid.clone()).unwrap_or_default();
                    let running = (info.current_game != 0)
                        .then(|| {
                            apps.iter()
                                .find(|a| a.id == info.current_game)
                                .map(|a| a.name.clone())
                        })
                        .flatten()
                        .unwrap_or_else(|| "the running game".to_owned());
                    (name, auuid, running)
                }
                _ => (format!("App {app_id}"), String::new(), "the running game".to_owned()),
            })
            .unwrap_or_else(|| (format!("App {app_id}"), String::new(), "the running game".to_owned()));

        let interrupt = Arc::new(Interrupt::default());
        self.launch_seq += 1;
        let seq = self.launch_seq;
        self.connecting_started_at = self.last_time;
        self.last_launch = Some(LaunchRecord {
            host_uuid: host_uuid.to_owned(),
            app_id,
            app_name: app_name.clone(),
            resume,
        });
        self.overlay = ScreenOverlay::Connecting {
            app_name: app_name.clone(),
            host_name: host_name.clone(),
            stage: "Connecting…".into(),
        };
        self.connecting_interrupt = Some(Arc::clone(&interrupt));
        self.play_ui_sound(XJAR_SOUND_SELECT);

        let (stx, srx) = mpsc::channel();
        let main_tx = self.events_tx.clone();
        let _ = std::thread::spawn(move || {
            for ev in srx {
                if main_tx.send(WorkerEvent::Stream(seq, ev)).is_err() {
                    break;
                }
            }
        });
        spawn_launch(
            StreamLaunchArgs {
                host_uuid: host_uuid.to_owned(),
                host_name,
                address: ep.address,
                app_id,
                app_uuid,
                app_name,
                running_app_name,
                resume,
                confirm_replace,
                quit_first,
                client,
                info,
                settings: self.settings.clone(),
                display: self.display,
            },
            self.platform.clone(),
            Arc::clone(&self.slot),
            interrupt,
            stx,
        );
    }

    fn quit_active_game_on_pc(&mut self) {
        let active_uuid = self
            .running
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.host_uuid.clone()));
        let manager = Arc::clone(&self.manager);
        self.stop_active_stream_then(move || {
            if let Some(uuid) = active_uuid {
                quit_remote_app(&manager, &uuid);
            }
        });
    }

    fn cancel_connecting(&mut self) {
        if let Some(interrupt) = self.connecting_interrupt.take() {
            interrupt.interrupt();
        }
        self.launch_seq += 1;
    }

    fn stop_active_stream(&mut self) {
        self.stop_active_stream_then(|| {});
    }

    /// Leaves the stream at once; the session ends in the background, and `then` runs after it.
    fn stop_active_stream_then(&mut self, then: impl FnOnce() + Send + 'static) {
        // Guarantee Alt is never left stuck down on the remote PC when leaving the stream.
        self.release_alt_tab();
        self.streaming_flag.store(false, Ordering::Release);
        self.quick_menu_open = false;
        self.quit_confirm = false;
        self.chord_hold_progress = 0.0;
        self.drawn_overlay = None;
        self.last_overlay_viewport = (0, 0, 0);
        self.packer.clear();
        self.update_input_flags();
        let stream = self.running.lock().ok().and_then(|mut guard| guard.take());
        if let Some(stream) = stream {
            self.launch_seq += 1;
            self.slot.stop_in_background(move || {
                stream.stop();
                then();
            });
        }
        self.platform.request_display_mode(0, 0, 0, false, false);
        self.manager.set_polling_paused(false);
    }

    fn quit_remote_app(&self, uuid: &str) {
        let manager = Arc::clone(&self.manager);
        let uuid_owned = uuid.to_owned();
        let _ = std::thread::spawn(move || quit_remote_app(&manager, &uuid_owned));
    }

    fn sync_hosts_from_manager(&mut self) {
        let snaps = self.manager.snapshots();
        let mut seen = HashSet::new();
        let mut to_fetch = Vec::new();
        for snap in snaps {
            let uuid = snap.entry.shared.unique_id.clone();
            seen.insert(uuid.clone());
            let ep = snap.request_endpoint();
            let paired = snap.entry.server_certificate_der().is_some();
            let online = matches!(snap.state, HostReachState::Online);
            let name = snap
                .alias
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| snap.entry.shared.name.clone());
            let running_game_id = snap
                .server_info
                .as_ref()
                .map_or(0, |i| i.current_game);

            if let Some(existing) = self.hosts.iter_mut().find(|h| h.uuid == uuid) {
                existing.name = name;
                existing.address = ep.address;
                existing.port = ep.port;
                existing.online = online;
                existing.paired = paired;
                if let Some(info) = snap.server_info {
                    existing.running_game_id = info.current_game;
                    existing.info = Some(info);
                }
                if online && paired && matches!(existing.apps, HostAppsState::NotLoaded) {
                    to_fetch.push(uuid);
                }
            } else {
                self.hosts.push(HostView {
                    uuid: uuid.clone(),
                    name,
                    address: ep.address,
                    port: ep.port,
                    online,
                    paired,
                    running_game_id,
                    apps: HostAppsState::NotLoaded,
                    info: snap.server_info,
                });
                if online && paired {
                    to_fetch.push(uuid);
                }
            }
        }
        self.hosts.retain(|h| seen.contains(&h.uuid));
        self.games_dirty = true;
        if !self.tab_initialized && !self.hosts.is_empty() {
            self.tab_initialized = true;
            if self.hosts.iter().any(|h| h.paired) {
                self.tab = ConsoleTab::Games;
            }
        }
        for u in to_fetch {
            self.fetch_apps_for_uuid(&u);
        }
    }

    /// The games on screen and the rows around them, whose covers stay loaded.
    fn cover_window(&self) -> std::ops::Range<usize> {
        let end = (self.selected_game + 21).min(self.cached_games.len());
        self.selected_game.saturating_sub(14).min(end)..end
    }

    fn evict_covers(&mut self) {
        if self.covers.len() <= MAX_COVER_TEXTURES {
            return;
        }
        for g in &self.cached_games[self.cover_window()] {
            if g.cover.is_some() {
                self.cover_used
                    .insert((g.host_uuid.clone(), g.app_id), self.art_frame);
            }
        }
        let mut entries: Vec<(u64, (String, i32))> = self
            .covers
            .keys()
            .map(|k| (self.cover_used.get(k).copied().unwrap_or(0), k.clone()))
            .collect();
        entries.sort_unstable_by_key(|(used, _)| *used);
        let drop_count = entries.len().saturating_sub(MAX_COVER_TEXTURES);
        for (used, key) in entries.into_iter().take(drop_count) {
            if used >= self.art_frame {
                break;
            }
            self.covers.remove(&key);
            self.cover_used.remove(&key);
            self.cover_requested.remove(&key);
            self.games_dirty = true;
        }
    }

    fn drop_all_covers(&mut self) {
        self.covers.clear();
        self.cover_used.clear();
        self.cover_requested.clear();
        self.covers_in_flight = 0;
        self.games_dirty = true;
        self.motion.clear_backdrops();
    }

    fn update_input_flags(&self) {
        let wants = self.is_streaming()
            && !self.quick_menu_open
            && !self.alt_tab.active
            && self.osk_target.is_none();
        self.wants_game_input_flag.store(wants, Ordering::Release);
    }

    fn play_ui_sound(&self, cue: u32) {
        if self.settings.ui_sounds {
            self.platform.ui_sound(cue);
        }
    }

    fn host_name(&self, uuid: &str) -> String {
        self.hosts
            .iter()
            .find(|h| h.uuid == uuid)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "PC".to_owned())
    }
}

impl Drop for XjarApp {
    fn drop(&mut self) {
        self.cancel_connecting();
        self.stop_active_stream();
        self.slot.drain();
        self.manager.shutdown();
    }
}

fn quit_remote_app(manager: &HostManager, uuid: &str) {
    let Some(snap) = manager.get_snapshot(uuid) else {
        return;
    };
    let ep = snap.request_endpoint();
    if let Ok(client) = manager.pool().borrow(
        &ep.address,
        ep.port,
        snap.request_https_port(),
        snap.entry.server_certificate_der().as_deref(),
    ) {
        let _ = client.cancel();
    }
}

fn make_host_entry(name: String, address: String, port: u16, manual: bool) -> HostEntry {
    let mut entry = HostEntry::default();
    entry.shared.name = name;
    entry.shared.address = address.clone();
    entry.shared.http_port = port;
    entry.shared.manual = manual;
    let slot = EndpointSlot { address, port };
    if manual {
        entry.manual_endpoint = Some(slot);
    } else {
        entry.local_endpoint = Some(slot);
    }
    entry
}

fn parse_host_port(input: &str) -> (String, u16) {
    if let Some((h, p)) = input.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>()
        && !h.contains(':')
    {
        return (h.to_owned(), port);
    }
    (input.to_owned(), DEFAULT_HTTP_PORT)
}

fn generate_pin() -> String {
    let n = (nightjar_core::session::now_us() ^ (Instant::now().elapsed().as_nanos() as u64))
        % 10_000;
    format!("{n:04}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi_types::XjarCallbacks;
    use crate::ui::state::{MOD_ALT, MOD_SHIFT, VK_ESCAPE, VK_LMENU, VK_LSHIFT, VK_RETURN, VK_TAB};

    fn make_test_app(name: &str) -> (XjarApp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("xjar-app-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
        let app = XjarApp::new(dir.clone(), disp, Platform::new(XjarCallbacks::default()));
        (app, dir)
    }

    #[test]
    fn startup_renders_xnow_style_shell_with_deterministic_tab_focus() {
        let (mut app, dir) = make_test_app("startup");
        assert_eq!(app.tab, ConsoleTab::Pcs);
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.0, 0.016, &mut frame);
        assert!(!frame.streaming);
        assert!(frame.mesh_count > 0);
        assert!(frame.textures_set_count > 0);
        // RB/LB switch tabs directly with zero Tab recovery needed.
        app.push_nav_key(XJAR_NAV_RB, true, false);
        assert_eq!(app.tab, ConsoleTab::Search);
        app.push_nav_key(XJAR_NAV_RB, true, false);
        assert_eq!(app.tab, ConsoleTab::Settings);
        app.push_nav_key(XJAR_NAV_LB, true, false);
        assert_eq!(app.tab, ConsoleTab::Search);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn games_load_directly_without_stuck_loading_and_support_favorites_and_search() {
        let (mut app, dir) = make_test_app("games-load");
        app.hosts.push(HostView {
            uuid: "pc-1".into(),
            name: "Living Room PC".into(),
            address: "192.168.1.10".into(),
            port: 47989,
            online: true,
            paired: true,
            running_game_id: 0,
            apps: HostAppsState::Loading,
            info: None,
        });
        assert!(app.games_loading_and_error().0);

        let info = ServerInfo::synthetic(true, 0, "", true, false, false, None);
        let apps = vec![
            HostApp {
                name: "Zelda".into(),
                id: 1,
                hdr_supported: true,
                uuid: "u1".into(),
                host_index: None,
                art_version: String::new(),
                control: AppControl::None,
                monitor_resume: false,
            },
            HostApp {
                name: "Desktop".into(),
                id: 2,
                hdr_supported: false,
                uuid: "u2".into(),
                host_index: None,
                art_version: String::new(),
                control: AppControl::None,
                monitor_resume: false,
            },
        ];
        let _ = app.events_tx.send(WorkerEvent::Apps {
            uuid: "pc-1".into(),
            result: Ok((apps, Box::new(info))),
        });
        app.tab = ConsoleTab::Games;
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.0, 0.032, &mut frame);

        assert!(!app.games_loading_and_error().0);
        let games = app.visible_games();
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].title, "Desktop");
        assert_eq!(games[1].title, "Zelda");

        // Favorite Zelda with X and confirm it appears on Favorites tab.
        app.selected_game = 1;
        app.push_nav_key(XJAR_NAV_X, true, false);
        app.tab = ConsoleTab::Favorites;
        app.games_dirty = true;
        assert_eq!(app.visible_games().len(), 1);
        assert_eq!(app.visible_games()[0].title, "Zelda");

        // Search filters instantaneously.
        app.tab = ConsoleTab::Search;
        app.games_dirty = true;
        app.osk_target = Some(OskTarget::Search);
        app.set_osk_text("zel");
        assert_eq!(app.visible_games().len(), 1);
        assert_eq!(app.visible_games()[0].title, "Zelda");

        assert_eq!(SettingId::ALL.len(), 12);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grid_navigation_handles_featured_first_tile() {
        assert_eq!(grid::cell_of(0, true), grid::Cell { row: 0, col: 0, col_span: 2 });
        assert_eq!(grid::cell_of(1, true), grid::Cell { row: 0, col: 2, col_span: 1 });
        assert_eq!(grid::cell_of(6, true), grid::Cell { row: 1, col: 0, col_span: 1 });
        assert_eq!(grid::move_selection(0, 14, 1, 0, true), 1);
        assert_eq!(grid::move_selection(0, 14, 0, 1, true), 6);
        assert_eq!(grid::move_selection(7, 14, 0, -1, true), 0);
        assert_eq!(grid::move_selection(6, 14, 0, -1, true), 0);
    }

    #[test]
    fn live_display_sync_updates_vrr_and_fast_refresh_flags_and_dirty_state() {
        let (mut app, dir) = make_test_app("live-vrr");
        app.streaming_flag.store(true, Ordering::Release);
        app.settings.overlay = false;
        DisplaySync::Vsync.apply_to(&mut app.settings);

        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.0, 1.0, &mut frame);
        assert!(!frame.vrr_requested);
        assert!(!frame.fast_refresh_requested);
        assert!(!frame.overlay_dirty);
        assert_eq!(frame.mesh_count, 0);

        // Turn on stats overlay: first frame dirty, second frame with identical stats rebinds cached mesh with overlay_dirty=false.
        app.settings.overlay = true;
        app.tick(1920, 1080, 1.0, 1.1, &mut frame);
        assert!(frame.overlay_dirty);
        assert!(frame.mesh_count > 0);
        let first_meshes = frame.meshes;
        assert_eq!(app.current_stream_overlay(1.1).render_tenths_ms, -1);
        app.tick(1920, 1080, 1.0, 1.15, &mut frame);
        assert!(!frame.overlay_dirty, "unchanged stats pill must not force VRR redraw");
        assert!(frame.mesh_count > 0);
        assert_eq!(frame.meshes, first_meshes, "unchanged stats pill should rebind cached mesh pointers");
        assert_eq!(frame.textures_set_count, 0);

        // Switch Display sync live to VSync at 120 Hz -> VRR (fastest).
        // With Quick Menu closed, DisplaySync changes do not dirty the stats pill.
        DisplaySync::Vsync120.apply_to(&mut app.settings);
        app.tick(1920, 1080, 1.0, 1.2, &mut frame);
        assert!(!frame.vrr_requested);
        assert!(frame.fast_refresh_requested);
        assert!(!frame.overlay_dirty);

        DisplaySync::Vrr.apply_to(&mut app.settings);
        app.tick(1920, 1080, 1.0, 1.3, &mut frame);
        assert!(frame.vrr_requested);
        assert!(frame.fast_refresh_requested);
        assert!(!frame.overlay_dirty);

        // Opening Quick Menu dirties the overlay, and changing DisplaySync while open dirties it again.
        app.quick_menu_open = true;
        app.tick(1920, 1080, 1.0, 1.4, &mut frame);
        assert!(frame.overlay_dirty);
        app.tick(1920, 1080, 1.0, 2.0, &mut frame);
        assert!(!frame.overlay_dirty);
        DisplaySync::Vsync.apply_to(&mut app.settings);
        app.tick(1920, 1080, 1.0, 2.1, &mut frame);
        assert!(frame.overlay_dirty);

        // Turning all overlays off clears cached meshes via zero-work streaming fast path.
        app.quick_menu_open = false;
        app.settings.overlay = false;
        app.tick(1920, 1080, 1.0, 2.2, &mut frame);
        assert!(!frame.overlay_dirty);
        assert_eq!(frame.mesh_count, 0);

        app.streaming_flag.store(false, Ordering::Release);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alt_tab_state_emits_safe_balanced_key_sequences() {
        let mut alt = AltTabState::default();
        let mut log = Vec::new();
        alt.begin(|vk, down, m| log.push((vk, down, m)));
        assert!(alt.active);
        assert_eq!(
            log,
            vec![
                (VK_LMENU, true, MOD_ALT),
                (VK_TAB, true, MOD_ALT),
                (VK_TAB, false, MOD_ALT),
            ]
        );

        log.clear();
        alt.next(|vk, down, m| log.push((vk, down, m)));
        assert_eq!(log, vec![(VK_TAB, true, MOD_ALT), (VK_TAB, false, MOD_ALT)]);

        log.clear();
        alt.prev(|vk, down, m| log.push((vk, down, m)));
        assert_eq!(
            log,
            vec![
                (VK_LSHIFT, true, MOD_ALT | MOD_SHIFT),
                (VK_TAB, true, MOD_ALT | MOD_SHIFT),
                (VK_TAB, false, MOD_ALT | MOD_SHIFT),
                (VK_LSHIFT, false, MOD_ALT),
            ]
        );

        log.clear();
        alt.confirm(|vk, down, m| log.push((vk, down, m)));
        assert!(!alt.active);
        assert_eq!(log, vec![(VK_LMENU, false, 0)]);

        log.clear();
        alt.begin(|vk, down, m| log.push((vk, down, m)));
        alt.cancel(|vk, down, m| log.push((vk, down, m)));
        assert!(!alt.active);
        assert_eq!(
            log.last().copied(),
            Some((VK_LMENU, false, 0))
        );
        assert!(log.iter().any(|&(vk, down, _)| vk == VK_ESCAPE && down));

        log.clear();
        alt.begin(|_, _, _| {});
        alt.force_release(|vk, down, m| log.push((vk, down, m)));
        assert!(!alt.active);
        assert_eq!(log, vec![(VK_LMENU, false, 0)]);

        log.clear();
        emit_toggle_fullscreen(|vk, down, m| log.push((vk, down, m)));
        assert_eq!(
            log,
            vec![
                (VK_LMENU, true, MOD_ALT),
                (VK_RETURN, true, MOD_ALT),
                (VK_RETURN, false, MOD_ALT),
                (VK_LMENU, false, 0),
            ]
        );
    }

    #[test]
    fn a_cancelled_launch_cannot_report_back() {
        let (mut app, dir) = make_test_app("cancelled");
        let interrupt = Arc::new(Interrupt::default());
        let seq = app.launch_seq;
        app.connecting_interrupt = Some(Arc::clone(&interrupt));
        app.overlay = ScreenOverlay::Connecting {
            app_name: "Zelda".into(),
            host_name: "PC".into(),
            stage: String::new(),
        };
        app.push_nav_key(XJAR_NAV_BACK, true, false);
        assert!(interrupt.is_interrupted());
        let _ = app
            .events_tx
            .send(WorkerEvent::Stream(seq, StreamEvent::Failed("interrupted".into())));
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.0, 1.0, &mut frame);
        assert!(matches!(app.overlay, ScreenOverlay::None));
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn covers_off_screen_are_dropped_and_can_be_loaded_again() {
        let (mut app, dir) = make_test_app("covers");
        let count = MAX_COVER_TEXTURES as i32 + 40;
        let key = |id: i32| ("pc-1".to_owned(), id);
        for id in 0..count {
            let image = egui::ColorImage::filled([1, 1], egui::Color32::WHITE);
            let tex = app.egui.load_texture("t", image, egui::TextureOptions::LINEAR);
            app.covers.insert(key(id), tex.clone());
            app.cover_requested.insert(key(id));
            app.cached_games.push(GameItem {
                host_uuid: "pc-1".into(),
                host_name: "PC".into(),
                app_id: id,
                app_uuid: String::new(),
                title: String::new(),
                running: false,
                favorite: false,
                cover: Some(tex),
            });
        }
        app.art_frame = 1;
        app.selected_game = 60;
        app.evict_covers();
        assert_eq!(app.covers.len(), MAX_COVER_TEXTURES);
        assert!((46..81).all(|id| app.covers.contains_key(&key(id))));
        for id in 0..count {
            assert_eq!(app.covers.contains_key(&key(id)), app.cover_requested.contains(&key(id)));
        }
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chord_hold_and_confirm_replace_and_stream_failure_work() {
        let (mut app, dir) = make_test_app("overlays");
        app.streaming_flag.store(true, Ordering::Release);
        app.settings.overlay = false;
        let mut frame = XjarFrame::default();

        app.set_chord_hold_progress(0.5);
        app.tick(1920, 1080, 1.0, 1.0, &mut frame);
        assert!(frame.interactive_overlay);
        assert!(frame.mesh_count > 0);
        app.set_chord_hold_progress(0.0);
        app.tick(1920, 1080, 1.0, 1.1, &mut frame);
        assert_eq!(frame.mesh_count, 0);

        app.streaming_flag.store(false, Ordering::Release);
        app.last_launch = Some(LaunchRecord {
            host_uuid: "pc-1".into(),
            app_id: 1,
            app_name: "Zelda".into(),
            resume: false,
        });
        let _ = app.events_tx.send(WorkerEvent::Stream(app.launch_seq, StreamEvent::NeedsConfirmReplace {
            running: "Desktop".into(),
        }));
        app.tick(1920, 1080, 1.0, 1.2, &mut frame);
        assert!(matches!(
            &app.modal,
            Modal::ConfirmReplace { app_name, running_name, .. }
                if app_name == "Zelda" && running_name == "Desktop"
        ));

        let _ = app.events_tx.send(WorkerEvent::Stream(app.launch_seq, StreamEvent::Failed(
            "Host refused launch".into(),
        )));
        app.tick(1920, 1080, 1.0, 1.3, &mut frame);
        assert!(matches!(
            &app.overlay,
            ScreenOverlay::Error { body, can_retry: true, .. }
                if body.contains("Host refused launch")
        ));

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
