// SPDX-License-Identifier: GPL-3.0-only
//! Core Xbox TV application state machine combining `nightjar-desktop-ui::ui::Launcher`,
//! `nightjar-core::hosts::manager::HostManager`, pure-UDP mDNS discovery, cover art LRU cache,
//! and active streaming session management.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, Pos2, Rect, Vec2, ViewportId, ViewportInfo};
use nightjar_core::hosts::manager::{HostManager, HostSnapshot};
use nightjar_core::hosts::pairing::{PairSecret, execute_pair_for_entry};
use nightjar_core::hosts::{EndpointSlot, HostEntry};
use nightjar_core::session::Interrupt;
use nightjar_core::wol;
use nightjar_desktop_config::config::{HostRecord, Store, Upscaling};
use nightjar_desktop_config::pads_view::PadsView;
use nightjar_desktop_config::shortcuts::Shortcuts;
use nightjar_desktop_config::stream_types::Display;
use nightjar_desktop_ui::glyphs::Style;
use nightjar_desktop_ui::hosts_model::{Apps, Art, Host as UiHost, Hosts as UiHosts, Reach};
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::theme;
use nightjar_desktop_ui::ui::{
    Command, ConnectingView, Dialog, Failure, Launcher, Screen, View, settings_line,
};
use nightjar_policy::hosts::{DEFAULT_HTTP_PORT, HostReachState};
use nightjar_policy::http::{App as HostApp, ServerInfo};

use crate::egui_frame::FramePacker;
use crate::ffi_types::{
    Platform, XJAR_NAV_BACK, XJAR_NAV_BACKSPACE, XJAR_NAV_CONFIRM, XJAR_NAV_DELETE, XJAR_NAV_DOWN,
    XJAR_NAV_LB, XJAR_NAV_LEFT, XJAR_NAV_MENU, XJAR_NAV_RB, XJAR_NAV_RIGHT, XJAR_NAV_UP,
    XJAR_NAV_VIEW, XJAR_NAV_X, XJAR_NAV_Y, XJAR_SOUND_BACK, XJAR_SOUND_ERROR_SOFT,
    XJAR_SOUND_FOCUS_MOVE, XJAR_SOUND_LAUNCH_GAME, XJAR_SOUND_QUICK_MENU, XJAR_SOUND_SELECT,
    XJAR_SOUND_TAB_SWITCH, XJAR_UPSCALE_BILINEAR, XJAR_UPSCALE_FSR1, XJAR_UPSCALE_SGSR1,
    XjarDisplayInfo, XjarFrame,
};
use crate::mdns::{DiscoveredHost, MdnsBrowser};
use crate::stream::{
    RunningStream, StreamEvent, StreamLaunchArgs, codec_name, resolve_stream_params, spawn_launch,
};

const MAX_COVER_TEXTURES: usize = 48;
const MAX_WIDE_TEXTURES: usize = 4;

#[derive(Clone)]
struct LaunchRecord {
    host_id: u64,
    app_id: i32,
    resume: bool,
    view: ConnectingView,
    settings_line: String,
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
    Stream(StreamEvent),
}

pub struct XjarApp {
    platform: Platform,
    store: Option<Store>,
    manager: Arc<HostManager>,
    _mdns: Option<MdnsBrowser>,
    egui: egui::Context,
    launcher: Launcher,
    packer: FramePacker,
    model: UiHosts,
    uuid_to_id: HashMap<String, u64>,
    next_host_id: u64,
    pads_view: PadsView,
    display: XjarDisplayInfo,
    events_tx: Sender<WorkerEvent>,
    events_rx: Receiver<WorkerEvent>,
    pending_input: Vec<Event>,
    connecting: Option<(ConnectingView, Arc<Interrupt>)>,
    connecting_started_at: f64,
    last_launch: Option<LaunchRecord>,
    active_stream_view: Option<(ConnectingView, String)>,
    running: Arc<Mutex<Option<RunningStream>>>,
    streaming_flag: Arc<AtomicBool>,
    wants_game_input_flag: Arc<AtomicBool>,
    stream_hdr_flag: AtomicBool,
    stream_tearing_flag: AtomicBool,
    stream_fast_refresh_flag: AtomicBool,
    control_center_open: bool,
    focus_control_center: bool,
    chord_hold_progress: f32,
    focus_recover_budget: u8,
    last_focus_ctx: (Screen, bool, usize),
    last_stats_log_secs: f64,
    osk_open: bool,
    last_text_focus: Option<egui::Id>,
    art_frame: u64,
    art_used: HashMap<egui::TextureId, u64>,
    cover_requested: HashSet<(String, i32)>,
    last_time: f64,
}

impl XjarApp {
    pub fn new(config_dir: PathBuf, display: XjarDisplayInfo, platform: Platform) -> Self {
        let _ = std::fs::create_dir_all(&config_dir);
        let store = Store::at(config_dir.clone()).ok();
        let settings = store
            .as_ref()
            .map(Store::settings)
            .unwrap_or_default();
        let profiles = store
            .as_ref()
            .map(Store::profiles)
            .unwrap_or_default();
        let shortcuts = Shortcuts::default();

        let ui_display = to_ui_display(&display);
        let mut launcher = Launcher::new(settings, profiles, shortcuts, ui_display);
        launcher.tv = true;
        launcher.identity_ready = true;
        launcher.hdr_display = display.supports_hdr;
        launcher.input_source = InputSource::Pad(Style::Xbox);
        launcher.client_commands = false;
        launcher.game_shortcuts = false;
        launcher.play_links = false;
        launcher.tearing_supported = display.supports_vrr;

        let egui_ctx = egui::Context::default();
        theme::apply(&egui_ctx);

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

        let mut model = UiHosts::without_discovery(Vec::new(), Arc::new(|| {}));
        model.discovering = true;
        let initial_screen = launcher.screen;

        let mut app = Self {
            platform,
            store,
            manager,
            _mdns: mdns,
            egui: egui_ctx,
            launcher,
            packer: FramePacker::default(),
            model,
            uuid_to_id: HashMap::new(),
            next_host_id: 1,
            pads_view: PadsView::default(),
            display,
            events_tx,
            events_rx,
            pending_input: Vec::new(),
            connecting: None,
            connecting_started_at: 0.0,
            last_launch: None,
            active_stream_view: None,
            running: Arc::new(Mutex::new(None)),
            streaming_flag: Arc::new(AtomicBool::new(false)),
            wants_game_input_flag: Arc::new(AtomicBool::new(false)),
            stream_hdr_flag: AtomicBool::new(false),
            stream_tearing_flag: AtomicBool::new(false),
            stream_fast_refresh_flag: AtomicBool::new(false),
            control_center_open: false,
            focus_control_center: false,
            chord_hold_progress: 0.0,
            focus_recover_budget: 2,
            last_focus_ctx: (initial_screen, false, 0),
            last_stats_log_secs: 0.0,
            osk_open: false,
            last_text_focus: None,
            art_frame: 0,
            art_used: HashMap::new(),
            cover_requested: HashSet::new(),
            last_time: 0.0,
        };
        app.sync_hosts_from_manager();
        app
    }

    pub fn set_display(&mut self, display: XjarDisplayInfo) {
        self.display = display;
        self.launcher.tearing_supported = display.supports_vrr;
        self.launcher.hdr_display = display.supports_hdr;
        self.launcher.display = to_ui_display(&display);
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
        self.launcher.input_source = InputSource::Pad(Style::Xbox);
        self.launcher.pad_pressed = true;
        if !repeat {
            match nav_key {
                XJAR_NAV_UP | XJAR_NAV_DOWN | XJAR_NAV_LEFT | XJAR_NAV_RIGHT => {
                    self.play_ui_sound(XJAR_SOUND_FOCUS_MOVE);
                }
                XJAR_NAV_LB | XJAR_NAV_RB => self.play_ui_sound(XJAR_SOUND_TAB_SWITCH),
                XJAR_NAV_CONFIRM => self.play_ui_sound(XJAR_SOUND_SELECT),
                XJAR_NAV_BACK => self.play_ui_sound(XJAR_SOUND_BACK),
                _ => {}
            }
        }

        let streaming = self.is_streaming();
        if !streaming && self.connecting.is_some() {
            if nav_key == XJAR_NAV_CONFIRM && (self.last_time - self.connecting_started_at) < 0.75
            {
                return;
            }
        }
        if !streaming && self.connecting.is_none() {
            if matches!(nav_key, XJAR_NAV_LB | XJAR_NAV_RB) {
                let mut cmds = Vec::new();
                self.launcher
                    .step_destination(&self.egui, nav_key == XJAR_NAV_RB, &mut cmds);
                for cmd in cmds {
                    self.handle_command(cmd);
                }
                return;
            }
            if nav_key == XJAR_NAV_MENU
                && matches!(self.launcher.dialog, Dialog::None)
                && !egui::Popup::is_any_open(&self.egui)
            {
                self.launcher.open_settings();
                return;
            }
        }

        let key = match nav_key {
            XJAR_NAV_UP => Some(Key::ArrowUp),
            XJAR_NAV_DOWN => Some(Key::ArrowDown),
            XJAR_NAV_LEFT => Some(Key::ArrowLeft),
            XJAR_NAV_RIGHT => Some(Key::ArrowRight),
            XJAR_NAV_CONFIRM => Some(Key::Enter),
            XJAR_NAV_BACK => Some(Key::Escape),
            XJAR_NAV_X => Some(Key::F),
            XJAR_NAV_Y | XJAR_NAV_MENU => Some(Key::F2),
            XJAR_NAV_LB => Some(Key::PageUp),
            XJAR_NAV_RB => Some(Key::PageDown),
            XJAR_NAV_VIEW => Some(Key::Tab),
            XJAR_NAV_BACKSPACE => Some(Key::Backspace),
            XJAR_NAV_DELETE => Some(Key::Delete),
            _ => None,
        };
        let Some(k) = key else {
            return;
        };

        if streaming {
            if self.control_center_open {
                if nav_key == XJAR_NAV_BACK {
                    self.control_center_open = false;
                    self.update_input_flags();
                    return;
                }
                let lost = matches!(
                    k,
                    Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Enter
                ) && self.egui.memory(|m| m.focused().is_none())
                    && !egui::Popup::is_any_open(&self.egui);
                if lost {
                    self.focus_control_center = true;
                    self.egui.request_repaint();
                    self.pending_input
                        .extend(nightjar_desktop_ui::gui::tap(Key::Tab));
                } else if repeat {
                    self.pending_input.push(Event::Key {
                        key: k,
                        physical_key: Some(k),
                        pressed: true,
                        repeat: true,
                        modifiers: Modifiers::NONE,
                    });
                } else {
                    self.pending_input.extend(nightjar_desktop_ui::gui::tap(k));
                }
            }
            return;
        }

        if repeat {
            self.pending_input.push(Event::Key {
                key: k,
                physical_key: Some(k),
                pressed: true,
                repeat: true,
                modifiers: Modifiers::NONE,
            });
        } else {
            let events = self.launcher.controller_key(&self.egui, k);
            self.pending_input.extend(events);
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
        if !text.is_empty() {
            self.pending_input.push(Event::Text(text.to_owned()));
        }
    }

    pub fn osk_closed(&mut self, submitted: bool) {
        self.osk_open = false;
        let key = if submitted { Key::Enter } else { Key::Escape };
        self.pending_input.push(Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        self.pending_input.push(Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    }

    pub fn toggle_control_center(&mut self) {
        if self.is_streaming() {
            self.control_center_open = !self.control_center_open;
            if self.control_center_open {
                self.focus_control_center = true;
                self.chord_hold_progress = 0.0;
            }
            self.update_input_flags();
            self.play_ui_sound(XJAR_SOUND_QUICK_MENU);
        }
    }

    pub fn set_chord_hold_progress(&mut self, progress: f32) {
        self.chord_hold_progress = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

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

    pub fn note_frame_presented(&self, render_us: u32, hdr_active: bool) {
        if let Ok(guard) = self.running.lock()
            && let Some(stream) = guard.as_ref()
        {
            stream.render_us.store(render_us, Ordering::Relaxed);
            stream.hdr_active.store(hdr_active, Ordering::Relaxed);
        }
    }

    pub fn suspend(&mut self) {
        self.stop_active_stream();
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

        let streaming = self.is_streaming();
        if streaming {
            self.log_stream_stats_if_due(now_secs);
        }
        let draw_overlay = !streaming
            || self.control_center_open
            || self.launcher.settings.overlay
            || self.chord_hold_progress > 0.0;

        // Zero-egui fast path during clean streaming when neither HUD, hold hint, nor Control Center is visible.
        if streaming && !draw_overlay {
            *out = self.base_frame_meta(Duration::from_millis(16));
            return;
        }

        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(logical_w, logical_h))),
            time: Some(now_secs),
            events: std::mem::take(&mut self.pending_input),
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

        let mut commands = Vec::new();
        let mut disconnect_requested = false;
        let mut quit_game_requested = false;
        let mut resume_stream_requested = false;

        let egui_ctx = self.egui.clone();
        let mut full_output = egui_ctx.run_ui(raw, |ui| {
            theme::set_over_video(ui.ctx(), streaming);
            if streaming {
                self.draw_stream_overlay(
                    ui,
                    &mut resume_stream_requested,
                    &mut disconnect_requested,
                    &mut quit_game_requested,
                );
            } else {
                let view = View {
                    hosts: &self.model,
                    pads: &self.pads_view,
                    connecting: self.connecting.as_ref().map(|(v, _)| v.clone()),
                    waking: None,
                };
                commands = self.launcher.ui(ui, view);
            }
        });

        if resume_stream_requested {
            self.control_center_open = false;
            self.update_input_flags();
        }
        if disconnect_requested {
            self.stop_active_stream();
        }
        if quit_game_requested {
            let active_uuid = self
                .running
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.host_uuid.clone()));
            self.stop_active_stream();
            if let Some(uuid) = active_uuid {
                self.quit_remote_app(&uuid);
            }
        }

        // Sync Xbox native OSK with egui's focused text input field.
        self.sync_osk(&full_output.platform_output);

        // Execute launcher commands emitted this frame.
        for cmd in commands {
            self.handle_command(cmd);
        }

        // Track cover art usage, enforce Xbox VRAM cap, and guarantee initial/post-transition focus.
        if !self.is_streaming() {
            self.art_frame += 1;
            for tex in nightjar_desktop_ui::hosts_model::covers_noted(&self.egui) {
                self.art_used.insert(tex, self.art_frame);
            }
            self.evict_covers();
            self.request_missing_covers();

            let ctx_key = (
                self.launcher.screen,
                !matches!(self.launcher.dialog, Dialog::None),
                self.model.list.len(),
            );
            let has_focus = self.egui.memory(|m| m.focused().is_some());
            if ctx_key != self.last_focus_ctx || has_focus {
                self.last_focus_ctx = ctx_key;
                self.focus_recover_budget = 2;
            }
            if !self.osk_open
                && self.connecting.is_none()
                && !egui::Popup::is_any_open(&self.egui)
                && self.launcher.screen != Screen::HdrCalibration
                && !has_focus
                && self.focus_recover_budget > 0
            {
                self.focus_recover_budget -= 1;
                if matches!(self.launcher.dialog, Dialog::None) && self.focus_recover_budget == 1 {
                    self.launcher.refocus();
                } else {
                    self.pending_input
                        .extend(nightjar_desktop_ui::gui::tap(Key::Tab));
                }
                self.egui.request_repaint();
            }
        }

        let delay = full_output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::from_millis(16));

        let primitives = self.egui.tessellate(full_output.shapes, ppp);
        *out = self.base_frame_meta(delay);
        self.packer
            .pack(&mut full_output.textures_delta, &primitives, ppp, out);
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
                format!(
                    "STREAM stats codec={cname} {}x{}@{} bitrate={}kbps rtt={:.1}ms render={:.1}ms drops={} dec_drops={} q_ovf={} fec_rec={} need_idr={} rx_pkts={}",
                    s.width,
                    s.height,
                    s.fps,
                    s.bitrate_kbps,
                    rtt_ms,
                    render_ms,
                    st.video.frame_drops,
                    st.video.decoder_drops,
                    st.decode_queue_overflows,
                    st.video.packets_recovered,
                    st.frames_need_idr,
                    st.video.packets_received
                )
            })
        });
        if let Some(msg) = line {
            self.platform.log(0, &msg);
        }
    }

    fn base_frame_meta(&self, repaint_delay: Duration) -> XjarFrame {
        let streaming = self.is_streaming();
        let hdr = streaming && self.stream_hdr_flag.load(Ordering::Relaxed);
        let tearing = streaming && self.stream_tearing_flag.load(Ordering::Relaxed);
        let fast_refresh = streaming && self.stream_fast_refresh_flag.load(Ordering::Relaxed);
        let interactive_overlay =
            streaming && (self.control_center_open || self.chord_hold_progress > 0.0);
        let upscaler = match self.launcher.settings.upscaling {
            Upscaling::Fsr1 => XJAR_UPSCALE_FSR1,
            Upscaling::Sgsr1 => XJAR_UPSCALE_SGSR1,
            _ => XJAR_UPSCALE_BILINEAR,
        };
        let repaint_ms = if repaint_delay > Duration::from_secs(1) {
            1000
        } else {
            repaint_delay.as_millis().clamp(1, 1000) as u32
        };
        XjarFrame {
            clear_rgba: if streaming {
                [0.0, 0.0, 0.0, 0.0]
            } else {
                [0.043, 0.059, 0.102, 1.0]
            },
            streaming,
            streaming_input: self.wants_game_input(),
            hdr_requested: hdr,
            vrr_requested: tearing,
            fast_refresh_requested: fast_refresh,
            interactive_overlay,
            upscaler,
            upscale_sharpness: (self.launcher.settings.upscale_sharpness as f32) / 100.0,
            repaint_after_ms: repaint_ms,
            ..Default::default()
        }
    }

    fn draw_stream_overlay(
        &mut self,
        ui: &mut egui::Ui,
        resume: &mut bool,
        disconnect: &mut bool,
        quit_game: &mut bool,
    ) {
        let stats_line = self.running.lock().ok().and_then(|g| {
            g.as_ref().map(|s| {
                let st = s.session.stats();
                let rtt_ms = st.rtt.map_or(0.0, |(rtt, _)| rtt.as_secs_f32() * 1000.0);
                let render_ms = s.render_us.load(Ordering::Relaxed) as f32 / 1000.0;
                let cname = codec_name(s.codec.load(Ordering::Relaxed));
                format!(
                    "{cname} {}×{} @ {} Hz {} | {:.0} Mbps | RTT {:.1} ms | Render {:.1} ms | Drops {}",
                    s.width,
                    s.height,
                    s.fps,
                    if s.hdr_active.load(Ordering::Relaxed) {
                        "HDR10"
                    } else {
                        "SDR"
                    },
                    s.bitrate_kbps as f32 / 1000.0,
                    rtt_ms,
                    render_ms,
                    st.video.frame_drops
                )
            })
        });

        if self.launcher.settings.overlay
            && let Some(line) = &stats_line
        {
            egui::Area::new(egui::Id::unique("xjar_stats_hud"))
                .anchor(egui::Align2::LEFT_TOP, Vec2::new(64.0, 36.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(11, 15, 26, 210))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(line)
                                    .size(16.0)
                                    .color(egui::Color32::from_rgb(228, 236, 248)),
                            );
                        });
                });
        }

        if self.chord_hold_progress > 0.0 && !self.control_center_open {
            let p = self.chord_hold_progress.clamp(0.0, 1.0);
            egui::Area::new(egui::Id::unique("xjar_chord_hold_hint"))
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 36.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(11, 15, 26, 224))
                        .stroke(egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgba_unmultiplied(120, 145, 190, 90),
                        ))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(18, 10))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("Hold View + Menu for Stream Menu")
                                        .size(15.0)
                                        .color(egui::Color32::from_rgb(228, 236, 248)),
                                );
                                ui.add_space(6.0);
                                let bar_size = Vec2::new(220.0, 6.0);
                                let (rect, _) =
                                    ui.allocate_exact_size(bar_size, egui::Sense::hover());
                                ui.painter().rect_filled(
                                    rect,
                                    3.0,
                                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40),
                                );
                                let fill_rect = Rect::from_min_size(
                                    rect.min,
                                    Vec2::new(rect.width() * p, rect.height()),
                                );
                                ui.painter().rect_filled(
                                    fill_rect,
                                    3.0,
                                    egui::Color32::from_rgb(224, 62, 92),
                                );
                            });
                        });
                });
        }

        if self.control_center_open {
            egui::Area::new(egui::Id::unique("xjar_control_center"))
                .anchor(egui::Align2::RIGHT_CENTER, Vec2::new(-64.0, 0.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(14, 19, 32, 238))
                        .stroke(egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgba_unmultiplied(120, 145, 190, 90),
                        ))
                        .corner_radius(14.0)
                        .inner_margin(egui::Margin::same(20))
                        .show(ui, |ui| {
                            ui.set_min_width(320.0);
                            ui.heading("XJAR Play — Stream Menu");
                            if let Some(line) = &stats_line {
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new(line).size(14.0));
                            }
                            ui.add_space(14.0);
                            let return_btn = ui.button("Return to Game");
                            if std::mem::take(&mut self.focus_control_center) {
                                return_btn.request_focus();
                            }
                            if return_btn.clicked() {
                                *resume = true;
                            }
                            ui.add_space(8.0);
                            let mut show_stats = self.launcher.settings.overlay;
                            if ui.checkbox(&mut show_stats, "Performance Overlay").changed() {
                                self.launcher.settings.overlay = show_stats;
                                if let Some(store) = &self.store {
                                    let _ = store.save_settings(&self.launcher.settings);
                                }
                            }
                            ui.add_space(12.0);
                            if ui.button("Disconnect Stream").clicked() {
                                *disconnect = true;
                            }
                            ui.add_space(8.0);
                            if ui.button("Quit Game on PC").clicked() {
                                *quit_game = true;
                            }
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new("Hold View + Menu (2s) or press B to close")
                                    .size(12.0)
                                    .color(egui::Color32::from_rgb(160, 175, 200)),
                            );
                        });
                });
        }
    }

    fn sync_osk(&mut self, output: &egui::PlatformOutput) {
        let focused_ime = output.ime.as_ref().map(|ime| ime.rect);
        let focus_id = self.egui.memory(|m| m.focused());
        if let Some(rect) = focused_ime {
            if !self.osk_open || self.last_text_focus != focus_id {
                self.osk_open = true;
                self.last_text_focus = focus_id;
                self.platform
                    .osk_show("", rect.min.x, rect.min.y, rect.width(), rect.height());
            }
        } else if self.osk_open {
            self.osk_open = false;
            self.last_text_focus = None;
            self.platform.osk_hide();
        }
    }

    fn drain_worker_events(&mut self) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                WorkerEvent::HostsChanged => {
                    self.sync_hosts_from_manager();
                }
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
                        self.sync_hosts_from_manager();
                        if matches!(self.launcher.dialog, Dialog::AddHost { .. }) {
                            self.launcher.dialog = Dialog::None;
                        }
                    }
                    Err(msg) => {
                        self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                        self.launcher.dialog = Dialog::AddHost {
                            text: address,
                            error: Some(msg),
                        };
                    }
                },
                WorkerEvent::Paired { uuid, result } => {
                    self.sync_hosts_from_manager();
                    match result {
                        Ok(()) => {
                            self.launcher.dialog = Dialog::None;
                            self.fetch_apps_for_uuid(&uuid);
                        }
                        Err(msg) => {
                            self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                            self.platform.log(2, &format!("PAIR failed: {msg}"));
                            self.launcher.dialog = Dialog::None;
                        }
                    }
                }
                WorkerEvent::Apps { uuid, result } => {
                    if let Some(host) = self.find_ui_host_mut(&uuid) {
                        match result {
                            Ok((apps, info)) => {
                                host.apps = Apps::Loaded(Arc::new(apps));
                                host.info = Some(*info);
                            }
                            Err(msg) => {
                                host.apps = Apps::Failed(msg);
                            }
                        }
                    }
                }
                WorkerEvent::Cover {
                    uuid,
                    app_id,
                    image,
                } => {
                    let tex = self.egui.load_texture(
                        format!("cover-{uuid}-{app_id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    if let Some(host) = self.find_ui_host_mut(&uuid) {
                        Arc::make_mut(&mut host.art).insert(app_id, Art::Ready(tex));
                    }
                }
                WorkerEvent::Stream(sev) => match sev {
                    StreamEvent::Stage(stage) => {
                        if let Some((view, _)) = &mut self.connecting {
                            view.stage = stage;
                        }
                    }
                    StreamEvent::Started(running) => {
                        let started_view = self.connecting.take().map(|(v, _)| v);
                        if let Some(view) = started_view {
                            let sline = self
                                .last_launch
                                .as_ref()
                                .map(|l| l.settings_line.clone())
                                .unwrap_or_default();
                            self.active_stream_view = Some((view, sline));
                        }
                        self.drop_all_covers();
                        self.manager.set_polling_paused(true);
                        let hdr = running.hdr;
                        let low_latency = self.launcher.settings.vrr || !self.launcher.settings.vsync;
                        let tearing = low_latency && self.display.supports_vrr;
                        let fast_refresh = self.display.supports_120hz && low_latency;
                        self.stream_hdr_flag.store(hdr, Ordering::Relaxed);
                        self.stream_tearing_flag.store(tearing, Ordering::Relaxed);
                        self.stream_fast_refresh_flag
                            .store(fast_refresh, Ordering::Relaxed);
                        if let Ok(mut guard) = self.running.lock() {
                            *guard = Some(*running);
                        }
                        self.streaming_flag.store(true, Ordering::Release);
                        self.control_center_open = false;
                        self.chord_hold_progress = 0.0;
                        self.last_stats_log_secs = self.last_time;
                        self.update_input_flags();
                        self.play_ui_sound(XJAR_SOUND_LAUNCH_GAME);
                    }
                    StreamEvent::NeedsConfirmReplace { running } => {
                        self.connecting = None;
                        self.platform
                            .log(1, "STREAM showing ConfirmReplace dialog");
                        let app = self
                            .last_launch
                            .as_ref()
                            .map(|l| l.view.app.clone())
                            .unwrap_or_else(|| "this app".into());
                        self.launcher.ask(Dialog::ConfirmReplace {
                            app,
                            running,
                            played_on: None,
                            can_pause: false,
                        });
                    }
                    StreamEvent::Failed(msg) => {
                        let view = self
                            .connecting
                            .take()
                            .map(|(v, _)| v)
                            .or_else(|| self.last_launch.as_ref().map(|l| l.view.clone()));
                        let sline = self.last_launch.as_ref().map(|l| l.settings_line.clone());
                        self.play_ui_sound(XJAR_SOUND_ERROR_SOFT);
                        self.platform.log(2, &format!("STREAM launch failed: {msg}"));
                        if let Some(launch) = view {
                            self.launcher.start_failed(launch, msg, sline);
                        } else {
                            self.launcher.message("The stream could not start", msg);
                        }
                    }
                    StreamEvent::Terminated(code) => {
                        let ended = self.active_stream_view.take();
                        self.platform
                            .log(1, &format!("STREAM terminated code={code}"));
                        self.stop_active_stream();
                        if code != 0
                            && let Some((view, sline)) = ended
                        {
                            self.launcher.connection_failed(
                                view,
                                format!("The stream ended unexpectedly (error {code})."),
                                Some(sline),
                                Failure::Stream,
                            );
                        }
                    }
                },
            }
        }
    }

    fn handle_command(&mut self, cmd: Command) {
        match cmd {
            Command::AddHost(address) => {
                let addr = address.trim().to_owned();
                if addr.is_empty() {
                    return;
                }
                let (host, port) = parse_host_port(&addr);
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
                            address: addr,
                            result: res,
                        });
                    });
            }
            Command::Pair(host_id) | Command::PairAgain(host_id) => {
                if let Some(uuid) = self.uuid_for_id(host_id) {
                    let pin = generate_pin();
                    self.launcher.dialog = Dialog::Pairing {
                        host: host_id,
                        pin: pin.clone(),
                    };
                    self.spawn_pair(uuid, PairSecret::Pin(pin));
                }
            }
            Command::PairOtp {
                host,
                pin,
                passphrase,
            } => {
                if let Some(uuid) = self.uuid_for_id(host) {
                    self.spawn_pair(uuid, PairSecret::OneTime { pin, passphrase });
                }
            }
            Command::Remove(host_id) => {
                if let Some(uuid) = self.uuid_for_id(host_id) {
                    let _ = self.manager.remove_computer(&uuid);
                    self.sync_hosts_from_manager();
                }
            }
            Command::Rename { host, alias } => {
                if let Some(uuid) = self.uuid_for_id(host) {
                    let opt = if alias.trim().is_empty() {
                        None
                    } else {
                        Some(alias.trim())
                    };
                    let _ = self.manager.rename_computer(&uuid, opt);
                    self.sync_hosts_from_manager();
                }
            }
            Command::Wake(host_id) => {
                if let Some(uuid) = self.uuid_for_id(host_id)
                    && let Some(snap) = self.manager.get_snapshot(&uuid)
                {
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
            Command::Refresh(host_id)
            | Command::ReadAppsAgain(host_id)
            | Command::LoadApps(host_id) => {
                if let Some(uuid) = self.uuid_for_id(host_id) {
                    self.fetch_apps_for_uuid(&uuid);
                }
            }
            Command::OpenApps(host_id) => {
                self.launcher.screen = Screen::Apps(host_id);
                if let Some(uuid) = self.uuid_for_id(host_id) {
                    self.fetch_apps_for_uuid(&uuid);
                }
            }
            Command::Launch { host, app, resume }
            | Command::LaunchUnasked { host, app, resume }
            | Command::StreamHereToo { host, app, resume } => {
                self.start_stream_opts(host, app, resume, false, false);
            }
            Command::QuitAndLaunch { host, app, .. } => {
                self.start_stream_opts(host, app, false, false, true);
            }
            Command::ContinueHere { host, app } => {
                self.start_stream_opts(host, app, true, false, false);
            }
            Command::ConfirmReplace => {
                if let Some(last) = self.last_launch.clone() {
                    self.start_stream_opts(last.host_id, last.app_id, false, true, false);
                }
            }
            Command::RetryLaunch => {
                if let Some(last) = self.last_launch.clone() {
                    self.start_stream_opts(last.host_id, last.app_id, last.resume, false, false);
                }
            }
            Command::TestConnection => {
                self.launcher.test_connection(Arc::new(|| {}));
            }
            Command::QuitApp { host, .. } => {
                if let Some(uuid) = self.uuid_for_id(host) {
                    self.quit_remote_app(&uuid);
                }
            }
            Command::CancelConnect => {
                if let Some((view, interrupt)) = self.connecting.take() {
                    self.platform.log(
                        0,
                        &format!(
                            "STREAM connecting cancelled app={} host={}",
                            view.app, view.host
                        ),
                    );
                    interrupt.interrupt();
                }
            }
            Command::SaveSettings => {
                if let Some(store) = &self.store {
                    let _ = store.save_settings(&self.launcher.settings);
                }
            }
            Command::SaveProfiles => {
                if let Some(store) = &self.store {
                    let _ = store.save_profiles(&self.launcher.profiles);
                }
            }
            _ => {}
        }
    }

    fn spawn_pair(&self, uuid: String, secret: PairSecret) {
        let manager = Arc::clone(&self.manager);
        let tx = self.events_tx.clone();
        let _ = std::thread::Builder::new()
            .name("xjar-pair".into())
            .spawn(move || {
                let res = (|| -> Result<(), String> {
                    let snap = manager
                        .get_snapshot(&uuid)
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
                    let cert = execute_pair_for_entry(&client, &secret, &snap.entry, false)
                        .map_err(|k| format!("{k:?}"))?;
                    let mut updated = snap.entry.clone();
                    updated.set_server_certificate_der(Some(&cert));
                    manager.upsert_tuple(updated);
                    let _ = manager.poll_host(&uuid, true);
                    Ok(())
                })();
                let _ = tx.send(WorkerEvent::Paired { uuid, result: res });
            });
    }

    fn fetch_apps_for_uuid(&mut self, uuid: &str) {
        if let Some(host) = self.find_ui_host_mut(uuid) {
            host.apps = Apps::Loading;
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
        let mut to_fetch = Vec::new();
        for host in &self.model.list {
            if host.reach != Reach::Online || !host.paired() {
                continue;
            }
            if let Apps::Loaded(apps) = &host.apps {
                for app in apps.iter().take(24) {
                    let key = (host.record.unique_id.clone(), app.id);
                    if !self.cover_requested.contains(&key) && !host.art.contains_key(&app.id) {
                        self.cover_requested.insert(key.clone());
                        to_fetch.push(key);
                        if to_fetch.len() >= 4 {
                            break;
                        }
                    }
                }
            }
        }
        for (uuid, app_id) in to_fetch {
            let manager = Arc::clone(&self.manager);
            let tx = self.events_tx.clone();
            let _ = std::thread::Builder::new()
                .name("xjar-cover".into())
                .spawn(move || {
                    let Some(snap) = manager.get_snapshot(&uuid) else {
                        return;
                    };
                    let ep = snap.request_endpoint();
                    let Ok(client) = manager.pool().borrow(
                        &ep.address,
                        ep.port,
                        snap.request_https_port(),
                        snap.entry.server_certificate_der().as_deref(),
                    ) else {
                        return;
                    };
                    if let Ok(bytes) = client.box_art(app_id)
                        && let Ok(img) = image::load_from_memory(&bytes)
                    {
                        let thumb = img.thumbnail(360, 480).to_rgba8();
                        let size = [thumb.width() as usize, thumb.height() as usize];
                        let color = egui::ColorImage::from_rgba_unmultiplied(size, thumb.as_raw());
                        let _ = tx.send(WorkerEvent::Cover {
                            uuid,
                            app_id,
                            image: color,
                        });
                    }
                });
        }
    }

    fn start_stream_opts(
        &mut self,
        host_id: u64,
        app_id: i32,
        resume: bool,
        confirm_replace: bool,
        quit_first: bool,
    ) {
        if self.connecting.is_some() || self.is_streaming() {
            self.platform.log(
                1,
                "STREAM ignoring launch request while connecting or streaming",
            );
            return;
        }
        let Some(uuid) = self.uuid_for_id(host_id) else {
            let msg = "Selected PC is no longer available.".to_owned();
            self.platform.log(2, &format!("STREAM {msg}"));
            self.launcher.message("The stream could not start", msg);
            return;
        };
        let Some(snap) = self.manager.get_snapshot(&uuid) else {
            let msg = "Selected PC could not be found.".to_owned();
            self.platform.log(2, &format!("STREAM {msg}"));
            self.launcher.message("The stream could not start", msg);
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
                let msg = format!("Could not connect to PC: {e}");
                self.platform.log(2, &format!("STREAM {msg}"));
                self.launcher.message("The stream could not start", msg);
                return;
            }
        };
        let Some(info) = snap.server_info.clone().or_else(|| {
            self.model
                .list
                .iter()
                .find(|h| h.id == host_id)
                .and_then(|h| h.info.clone())
        }) else {
            let msg = "Waiting for PC details. Try again in a moment.".to_owned();
            self.platform
                .log(2, "STREAM cannot launch before server_info is available");
            self.launcher.message("The stream could not start", msg);
            self.fetch_apps_for_uuid(&uuid);
            return;
        };
        let (app_name, app_uuid, running_app_name) = self
            .model
            .list
            .iter()
            .find(|h| h.id == host_id)
            .map(|h| match &h.apps {
                Apps::Loaded(apps) => {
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
                _ => (
                    format!("App {app_id}"),
                    String::new(),
                    "the running game".to_owned(),
                ),
            })
            .unwrap_or_else(|| {
                (
                    format!("App {app_id}"),
                    String::new(),
                    "the running game".to_owned(),
                )
            });
        let host_name = self.host_name(&uuid);
        let view = ConnectingView {
            app: app_name.clone(),
            host: host_name.clone(),
            stage: "Connecting…".into(),
            host_id,
            app_id,
            notice: None,
            hint: None,
        };
        let sline = settings_line(resolve_stream_params(&self.launcher.settings, &self.display));
        let interrupt = Arc::new(Interrupt::default());
        // Drop any queued Enter/confirm presses so frame 1 of the connecting screen cannot cancel immediately.
        self.pending_input.retain(|ev| {
            !matches!(
                ev,
                Event::Key {
                    key: Key::Enter,
                    ..
                }
            )
        });
        self.connecting_started_at = self.last_time;
        self.last_launch = Some(LaunchRecord {
            host_id,
            app_id,
            resume,
            view: view.clone(),
            settings_line: sline,
        });
        self.connecting = Some((view, Arc::clone(&interrupt)));
        self.platform.log(
            0,
            &format!(
                "STREAM start_stream host={host_name} app={app_name} ({app_id}) resume={resume} confirm_replace={confirm_replace} quit_first={quit_first}"
            ),
        );
        let (stx, srx) = mpsc::channel();
        let main_tx = self.events_tx.clone();
        let _ = std::thread::spawn(move || {
            for ev in srx {
                if main_tx.send(WorkerEvent::Stream(ev)).is_err() {
                    break;
                }
            }
        });
        spawn_launch(
            StreamLaunchArgs {
                host_uuid: uuid,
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
                settings: self.launcher.settings.clone(),
                display: self.display,
            },
            self.platform.clone(),
            interrupt,
            stx,
        );
    }

    fn stop_active_stream(&mut self) {
        self.streaming_flag.store(false, Ordering::Release);
        self.stream_hdr_flag.store(false, Ordering::Relaxed);
        self.stream_tearing_flag.store(false, Ordering::Relaxed);
        self.stream_fast_refresh_flag.store(false, Ordering::Relaxed);
        self.control_center_open = false;
        self.chord_hold_progress = 0.0;
        self.update_input_flags();
        if let Ok(mut guard) = self.running.lock()
            && let Some(stream) = guard.take()
        {
            stream.stop();
        }
        self.platform
            .request_display_mode(0, 0, 0, false, false);
        self.launcher.refocus();
        self.focus_recover_budget = 2;
        self.manager.set_polling_paused(false);
    }

    fn quit_remote_app(&self, uuid: &str) {
        let manager = Arc::clone(&self.manager);
        let uuid_owned = uuid.to_owned();
        let _ = std::thread::spawn(move || {
            if let Some(snap) = manager.get_snapshot(&uuid_owned) {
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
        });
    }

    fn sync_hosts_from_manager(&mut self) {
        let snaps = self.manager.snapshots();
        let mut seen = HashSet::new();
        for snap in snaps {
            let uuid = snap.entry.shared.unique_id.clone();
            seen.insert(uuid.clone());
            let id = *self.uuid_to_id.entry(uuid.clone()).or_insert_with(|| {
                let id = self.next_host_id;
                self.next_host_id += 1;
                id
            });
            let record = snapshot_to_record(&snap);
            let reach = match snap.state {
                HostReachState::Online => Reach::Online,
                HostReachState::Offline => Reach::Offline,
                HostReachState::Unknown => Reach::Unknown,
            };
            if let Some(existing) = self.model.list.iter_mut().find(|h| h.id == id) {
                existing.record = record;
                existing.reach = reach;
                if let Some(info) = snap.server_info {
                    existing.info = Some(info);
                }
                if reach == Reach::Online
                    && existing.paired()
                    && matches!(existing.apps, Apps::NotLoaded)
                {
                    let u = uuid.clone();
                    self.fetch_apps_for_uuid(&u);
                }
            } else {
                let mut ui_host = UiHost::new(id, record);
                ui_host.reach = reach;
                ui_host.info = snap.server_info;
                let should_fetch = reach == Reach::Online && ui_host.paired();
                self.model.list.push(ui_host);
                if should_fetch {
                    self.fetch_apps_for_uuid(&uuid);
                }
            }
        }
        self.model
            .list
            .retain(|h| seen.contains(&h.record.unique_id));
        if self.model.list.is_empty() && matches!(self.launcher.screen, Screen::Home) {
            self.launcher.screen = Screen::Hosts;
        }
    }

    fn evict_covers(&mut self) {
        let mut covers = Vec::new();
        for (idx, host) in self.model.list.iter().enumerate() {
            for (&app, art) in host.art.iter() {
                if let Art::Ready(tex) = art {
                    let used = self.art_used.get(&tex.id()).copied().unwrap_or(0);
                    covers.push((used, idx, app, tex.id()));
                }
            }
        }
        if covers.len() > MAX_COVER_TEXTURES {
            covers.sort_unstable_by_key(|&(used, idx, app, _)| (used, idx, app));
            let drop_count = covers.len() - MAX_COVER_TEXTURES;
            for (used, idx, app, tex_id) in covers.into_iter().take(drop_count) {
                if used >= self.art_frame {
                    break;
                }
                Arc::make_mut(&mut self.model.list[idx].art).insert(app, Art::Dropped);
                self.art_used.remove(&tex_id);
            }
        }
        let mut wide = Vec::new();
        for (idx, host) in self.model.list.iter().enumerate() {
            for (&app, art) in host.hero_art.iter() {
                if let Art::Ready(tex) = art {
                    let used = self.art_used.get(&tex.id()).copied().unwrap_or(0);
                    wide.push((used, idx, app, tex.id()));
                }
            }
        }
        if wide.len() > MAX_WIDE_TEXTURES {
            wide.sort_unstable_by_key(|&(used, idx, app, _)| (used, idx, app));
            let drop_count = wide.len() - MAX_WIDE_TEXTURES;
            for (used, idx, app, tex_id) in wide.into_iter().take(drop_count) {
                if used >= self.art_frame {
                    break;
                }
                Arc::make_mut(&mut self.model.list[idx].hero_art).insert(app, Art::Dropped);
                self.art_used.remove(&tex_id);
            }
        }
    }

    fn drop_all_covers(&mut self) {
        for host in &mut self.model.list {
            Arc::make_mut(&mut host.art).clear();
            Arc::make_mut(&mut host.hero_art).clear();
        }
        self.art_used.clear();
        self.cover_requested.clear();
    }

    fn update_input_flags(&self) {
        let wants = self.is_streaming() && !self.control_center_open && !self.osk_open;
        self.wants_game_input_flag.store(wants, Ordering::Release);
    }

    fn play_ui_sound(&self, cue: u32) {
        if self.launcher.settings.ui_sounds {
            self.platform.ui_sound(cue);
        }
    }

    fn uuid_for_id(&self, id: u64) -> Option<String> {
        self.model
            .list
            .iter()
            .find(|h| h.id == id)
            .map(|h| h.record.unique_id.clone())
    }

    fn find_ui_host_mut(&mut self, uuid: &str) -> Option<&mut UiHost> {
        self.model
            .list
            .iter_mut()
            .find(|h| h.record.unique_id == uuid)
    }

    fn host_name(&self, uuid: &str) -> String {
        self.model
            .list
            .iter()
            .find(|h| h.record.unique_id == uuid)
            .map(|h| h.display_name().to_owned())
            .unwrap_or_else(|| "PC".to_owned())
    }
}

impl Drop for XjarApp {
    fn drop(&mut self) {
        self.stop_active_stream();
        self.manager.shutdown();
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

fn to_ui_display(d: &XjarDisplayInfo) -> Display {
    Display {
        width: d.width.max(1280),
        height: d.height.max(720),
        refresh_hz: d.refresh_hz.max(60) as f32,
        refresh_reported: d.refresh_hz > 0,
    }
}

fn snapshot_to_record(snap: &HostSnapshot) -> HostRecord {
    let ep = snap.request_endpoint();
    HostRecord {
        unique_id: snap.entry.shared.unique_id.clone(),
        name: snap.entry.shared.name.clone(),
        alias: snap.alias.clone(),
        address: ep.address,
        http_port: ep.port,
        https_port: snap.request_https_port(),
        server_certificate: snap.entry.shared.server_certificate.clone(),
        mac: snap.entry.shared.mac.clone(),
        wake_macs: snap.entry.shared.wake_macs.clone(),
        wake_broadcasts: snap.entry.shared.wake_broadcasts.clone(),
        own_wake_macs: snap.entry.shared.own_wake_macs.clone(),
        pinned_address: snap.pinned_endpoint.as_ref().map(|p| p.address.clone()),
        ..HostRecord::default()
    }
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

    fn make_test_app(name: &str) -> (XjarApp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("xjar-app-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let disp = XjarDisplayInfo {
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            supports_vrr: true,
            supports_120hz: true,
            ..Default::default()
        };
        let app = XjarApp::new(dir.clone(), disp, Platform::new(XjarCallbacks::default()));
        (app, dir)
    }

    #[test]
    fn startup_focuses_first_widget_without_tab() {
        let (mut app, dir) = make_test_app("startup-focus");
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.5, 0.016, &mut frame);
        app.tick(1920, 1080, 1.5, 0.032, &mut frame);
        let first_focus = app.egui.memory(|m| m.focused());
        assert!(
            first_focus.is_some(),
            "expected first widget to receive focus on startup without View/Tab"
        );
        // D-pad navigation should immediately move focus without needing Tab first.
        app.push_nav_key(XJAR_NAV_RIGHT, true, false);
        app.push_nav_key(XJAR_NAV_RIGHT, false, false);
        app.tick(1920, 1080, 1.5, 0.048, &mut frame);
        assert!(app.egui.memory(|m| m.focused()).is_some());
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chord_hold_progress_activates_overlay_only_while_holding() {
        let (mut app, dir) = make_test_app("chord-hold");
        app.streaming_flag.store(true, Ordering::Release);
        app.launcher.settings.overlay = false;
        app.control_center_open = false;

        let mut frame = XjarFrame::default();
        app.set_chord_hold_progress(0.0);
        app.tick(1920, 1080, 1.5, 1.0, &mut frame);
        assert_eq!(frame.mesh_count, 0, "expected zero-egui fast path when idle");
        assert!(!frame.interactive_overlay);

        app.set_chord_hold_progress(0.5);
        app.tick(1920, 1080, 1.5, 1.1, &mut frame);
        assert!(frame.interactive_overlay);
        // egui anchored Areas run a sizing pass on their first appearance before emitting meshes.
        app.tick(1920, 1080, 1.5, 1.116, &mut frame);
        assert!(
            frame.mesh_count > 0,
            "expected hold hint pill meshes while chord is held"
        );
        assert!(frame.interactive_overlay);

        app.set_chord_hold_progress(0.0);
        app.tick(1920, 1080, 1.5, 1.2, &mut frame);
        assert_eq!(frame.mesh_count, 0, "expected fast path once chord released");
        assert!(!frame.interactive_overlay);

        app.streaming_flag.store(false, Ordering::Release);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stream_failure_opens_connect_failed_dialog() {
        let (mut app, dir) = make_test_app("launch-failure");
        let view = ConnectingView {
            app: "Desktop".into(),
            host: "Gaming PC".into(),
            stage: "Connecting…".into(),
            host_id: 1,
            app_id: 100,
            notice: None,
            hint: None,
        };
        app.last_launch = Some(LaunchRecord {
            host_id: 1,
            app_id: 100,
            resume: false,
            view: view.clone(),
            settings_line: "1920 × 1080 at 60 fps, 20 Mbps".into(),
        });
        app.connecting = Some((view, Arc::new(Interrupt::default())));
        let _ = app
            .events_tx
            .send(WorkerEvent::Stream(StreamEvent::Failed(
                "Host refused launch: test error".into(),
            )));
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.5, 1.0, &mut frame);
        assert!(app.connecting.is_none());
        assert!(
            matches!(
                &app.launcher.dialog,
                Dialog::ConnectFailed { body, .. } if body.contains("Host refused launch: test error")
            ),
            "expected ConnectFailed dialog"
        );
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connecting_ignores_immediate_confirm_bounce_but_allows_back() {
        let (mut app, dir) = make_test_app("connect-bounce");
        let view = ConnectingView {
            app: "Desktop".into(),
            host: "Gaming PC".into(),
            stage: "Connecting…".into(),
            host_id: 1,
            app_id: 100,
            notice: None,
            hint: None,
        };
        app.connecting = Some((view, Arc::new(Interrupt::default())));
        app.connecting_started_at = 1.0;
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.5, 1.1, &mut frame);
        app.push_nav_key(XJAR_NAV_CONFIRM, true, false);
        app.push_nav_key(XJAR_NAV_CONFIRM, false, false);
        app.tick(1920, 1080, 1.5, 1.15, &mut frame);
        assert!(
            app.connecting.is_some(),
            "confirm bounce within 0.75s must not cancel connect"
        );

        app.push_nav_key(XJAR_NAV_BACK, true, false);
        app.push_nav_key(XJAR_NAV_BACK, false, false);
        app.tick(1920, 1080, 1.5, 1.2, &mut frame);
        assert!(
            app.connecting.is_none(),
            "back button must cancel connecting immediately"
        );
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn needs_confirm_replace_opens_dialog() {
        let (mut app, dir) = make_test_app("confirm-replace");
        let view = ConnectingView {
            app: "Cyberpunk".into(),
            host: "Gaming PC".into(),
            stage: "Connecting…".into(),
            host_id: 1,
            app_id: 200,
            notice: None,
            hint: None,
        };
        app.last_launch = Some(LaunchRecord {
            host_id: 1,
            app_id: 200,
            resume: false,
            view: view.clone(),
            settings_line: "1920 × 1080 at 60 fps, 20 Mbps".into(),
        });
        app.connecting = Some((view, Arc::new(Interrupt::default())));
        let _ = app
            .events_tx
            .send(WorkerEvent::Stream(StreamEvent::NeedsConfirmReplace {
                running: "Desktop".into(),
            }));
        let mut frame = XjarFrame::default();
        app.tick(1920, 1080, 1.5, 1.0, &mut frame);
        assert!(app.connecting.is_none());
        assert!(
            matches!(
                &app.launcher.dialog,
                Dialog::ConfirmReplace { app, running, .. }
                    if app == "Cyberpunk" && running == "Desktop"
            ),
            "expected ConfirmReplace dialog"
        );
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
