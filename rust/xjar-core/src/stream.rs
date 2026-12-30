// SPDX-License-Identifier: GPL-3.0-only
//! Bridges `nightjar_core::session::Session` to the Xbox C++/WinRT shell callbacks.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use nightjar_core::control::ControlEvent;
use nightjar_core::http::{HostClient, LaunchRequest, asks_to_confirm_replace};
use nightjar_core::sdp::{
    AudioConfiguration, CAPABILITY_DIRECT_SUBMIT, CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1,
    CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC, COLOR_RANGE_LIMITED, COLORSPACE_REC_709,
    COLORSPACE_REC_2020, ENCFLG_ALL, SCM_H264, StreamConfig, VIDEO_FORMAT_AV1_MAIN8,
    VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
    VIDEO_FORMAT_MASK_AV1, VIDEO_FORMAT_MASK_H265, VIDEO_FORMAT_MASK_10BIT,
};
use nightjar_core::session::{
    AudioRenderer, AudioSetup, DecodeStatus, HostInfo, InputHandle, Interrupt, Listener, Location,
    Session, SessionConfig, Stage, VideoDecoder, VideoSetup,
};
use nightjar_core::video::{Frame, FrameType};
use nightjar_desktop_config::config::{AudioChannels, Settings};
use nightjar_policy::http::ServerInfo;
use ring::rand::{SecureRandom, SystemRandom};

use crate::ffi_types::{
    Platform, XJAR_CODEC_AV1, XJAR_CODEC_H264, XJAR_CODEC_HEVC, XjarAudioConfig, XjarDisplayInfo,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The one decoder and audio output, which streams take in turn. Ending a stream waits up to
/// seconds for the PC's goodbye, so that happens off the UI thread, and the next stream only starts
/// once it is done.
#[derive(Default)]
pub struct StreamSlot {
    stopping: Mutex<usize>,
    idle: Condvar,
    starting: Mutex<()>,
}

impl StreamSlot {
    pub fn stop_in_background(self: &Arc<Self>, stop: impl FnOnce() + Send + 'static) {
        struct Done(Arc<StreamSlot>);
        impl Drop for Done {
            fn drop(&mut self) {
                *lock(&self.0.stopping) -= 1;
                self.0.idle.notify_all();
            }
        }
        *lock(&self.stopping) += 1;
        let done = Done(Arc::clone(self));
        // If no thread can be had, dropping the closure ends the stream right here.
        let _ = std::thread::Builder::new()
            .name("xjar-stop".into())
            .spawn(move || {
                let _done = done;
                stop();
            });
    }

    /// Waits until nothing uses the decoder or audio output: ended streams, and a launch, which has to
    /// be interrupted first.
    pub fn drain(&self) {
        drop(self.start());
    }

    fn wait_idle(&self) {
        let _idle = self
            .idle
            .wait_while(lock(&self.stopping), |stopping| *stopping > 0)
            .unwrap_or_else(|e| e.into_inner());
    }

    /// Exclusive use of the decoder and audio output while a session starts.
    fn start(&self) -> MutexGuard<'_, ()> {
        let starting = lock(&self.starting);
        self.wait_idle();
        starting
    }
}

/// What the Xbox shell reports about the running stream's sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioHealth {
    pub decoded_packets: u64,
    pub audible_packets: u64,
    pub playing: bool,
}

/// Why a stream has no sound, by the first place it goes missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioProblem {
    /// No audio packets arrive.
    NothingReceived,
    /// Packets arrive, and every one of them is digital silence.
    PcSilent,
    /// Packets arrive but cannot be decoded, or the console's audio device takes none.
    NotPlaying,
}

impl AudioProblem {
    const SETTLE_SECS: f64 = 10.0;
    /// Loading screens and launchers are often silent for a while.
    const SILENCE_SECS: f64 = 30.0;

    pub fn find(stream_secs: f64, received_packets: u64, health: &AudioHealth) -> Option<Self> {
        if stream_secs < Self::SETTLE_SECS {
            None
        } else if received_packets == 0 {
            Some(Self::NothingReceived)
        } else if health.decoded_packets == 0 || !health.playing {
            Some(Self::NotPlaying)
        } else if health.audible_packets == 0 && stream_secs >= Self::SILENCE_SECS {
            Some(Self::PcSilent)
        } else {
            None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NothingReceived => "PC sends no audio",
            Self::PcSilent => "PC is silent",
            Self::NotPlaying => "Xbox cannot play it",
        }
    }

    pub fn notice(self) -> &'static str {
        match self {
            Self::NothingReceived => {
                "No sound: the PC sends no audio. Check its streaming app's audio settings and firewall."
            }
            Self::PcSilent => {
                "The PC is sending silence. If the game should have sound, try Settings > PC speakers > On."
            }
            Self::NotPlaying => "No sound: the Xbox could not play the PC's audio. Still trying.",
        }
    }
}

/// 3-state display sync mode matching XNOW Play (`VSync`, `VSync at 120 Hz`, `VRR (fastest)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplaySync {
    Vsync,
    Vsync120,
    Vrr,
}

impl DisplaySync {
    pub fn from_settings(settings: &Settings, display: &XjarDisplayInfo) -> Self {
        if settings.vrr {
            if display.supports_vrr {
                Self::Vrr
            } else if display.supports_120hz {
                Self::Vsync120
            } else {
                Self::Vsync
            }
        } else if !settings.vsync && display.supports_120hz {
            Self::Vsync120
        } else {
            Self::Vsync
        }
    }

    pub fn apply_to(self, settings: &mut Settings) {
        match self {
            Self::Vsync => {
                settings.vrr = false;
                settings.vsync = true;
            }
            Self::Vsync120 => {
                settings.vrr = false;
                settings.vsync = false;
            }
            Self::Vrr => {
                settings.vrr = true;
                settings.vsync = false;
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vsync => "VSync",
            Self::Vsync120 => "VSync at 120 Hz",
            Self::Vrr => "VRR (fastest)",
        }
    }

    pub fn cycle(self, dir: i32, display: &XjarDisplayInfo) -> Self {
        let all = [Self::Vsync, Self::Vsync120, Self::Vrr];
        let mut idx = match self {
            Self::Vsync => 0isize,
            Self::Vsync120 => 1,
            Self::Vrr => 2,
        };
        let step = if dir < 0 { -1isize } else { 1 };
        for _ in 0..3 {
            idx = (idx + step).rem_euclid(3);
            let candidate = all[idx as usize];
            let offered = match candidate {
                Self::Vsync => true,
                Self::Vsync120 => display.supports_120hz,
                Self::Vrr => display.supports_vrr,
            };
            if offered {
                return candidate;
            }
        }
        Self::Vsync
    }

    pub fn tearing_requested(self, display: &XjarDisplayInfo) -> bool {
        self == Self::Vrr && display.supports_vrr
    }

    pub fn fast_refresh_requested(self, display: &XjarDisplayInfo) -> bool {
        display.supports_120hz && self != Self::Vsync
    }
}

pub enum StreamEvent {
    Stage(String),
    Started(Box<RunningStream>),
    NeedsConfirmReplace { running: String },
    Failed(String),
    Terminated(i32),
}

pub struct StreamLaunchArgs {
    pub host_uuid: String,
    pub host_name: String,
    pub address: String,
    pub app_id: i32,
    pub app_uuid: String,
    pub app_name: String,
    pub running_app_name: String,
    pub resume: bool,
    pub confirm_replace: bool,
    pub quit_first: bool,
    pub client: HostClient,
    pub info: ServerInfo,
    pub settings: Settings,
    pub display: XjarDisplayInfo,
}

pub struct RunningStream {
    pub host_uuid: String,
    #[allow(dead_code)]
    pub app_id: i32,
    pub app_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    #[allow(dead_code)]
    pub hdr: bool,
    #[allow(dead_code)]
    pub vrr: bool,
    pub codec: Arc<AtomicU32>,
    pub session: Session,
    pub input: InputHandle,
    pub render_us: Arc<AtomicU32>,
    pub hdr_active: Arc<AtomicBool>,
    pub tearing_active: Arc<AtomicBool>,
    pub video_bytes_rx: Arc<AtomicU64>,
    pub presented_frames: Arc<AtomicU64>,
    pub audio_packets_received: Arc<AtomicU64>,
    pub arrived_pads: Mutex<u16>,
}

pub fn codec_name(codec: u32) -> &'static str {
    match codec {
        XJAR_CODEC_AV1 => "AV1",
        XJAR_CODEC_HEVC => "HEVC",
        XJAR_CODEC_H264 => "H.264",
        _ => "Video",
    }
}

impl RunningStream {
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
        if slot >= 4 {
            return;
        }
        let bit = 1u16 << slot;
        let need_arrival = {
            let mut arrived = self.arrived_pads.lock().unwrap_or_else(|e| e.into_inner());
            if *arrived & bit == 0 {
                *arrived |= bit;
                true
            } else {
                false
            }
        };
        let _ = self.input.input(|q| {
            if need_arrival {
                let _ = q.send_controller_arrival(
                    slot,
                    active_mask,
                    0x01, // LI_CTYPE_XBOX
                    0xFFFF,
                    0x01 | 0x02, // rumble + trigger rumble
                );
            }
            q.send_controller(u16::from(slot), active_mask, buttons, lt, rt, (lx, ly), (rx, ry))
        });
    }

    pub fn push_key(&self, vk: u16, pressed: bool, modifiers: u8) {
        // Moonlight / Sunshine / Rubylight require the 0x8000 VK prefix on keyboard events.
        let wire_vk = if vk < 0x8000 { 0x8000 | (vk & 0x7FFF) } else { vk };
        let _ = self
            .input
            .input(|q| q.send_keyboard(wire_vk, pressed, modifiers, 0));
    }

    pub fn push_text(&self, text: &str) {
        let _ = self.input.input(|q| q.send_text(text));
    }

    pub fn push_mouse_move(&self, dx: i16, dy: i16) {
        let _ = self.input.input(|q| q.send_mouse_move(dx, dy));
    }

    pub fn push_mouse_button(&self, button: u8, pressed: bool) {
        let _ = self.input.input(|q| q.send_mouse_button(button, pressed));
    }

    pub fn push_mouse_scroll(&self, delta: i16) {
        let _ = self.input.input(|q| q.send_high_res_scroll(delta));
    }

    pub fn stop(self) {
        self.session.stop();
    }
}

struct XboxVideoDecoder {
    platform: Platform,
    codec: Arc<AtomicU32>,
    bytes_rx: Arc<AtomicU64>,
}

impl VideoDecoder for XboxVideoDecoder {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        let codec = if setup.format & VIDEO_FORMAT_MASK_AV1 != 0 {
            XJAR_CODEC_AV1
        } else if setup.format & VIDEO_FORMAT_MASK_H265 != 0 {
            XJAR_CODEC_HEVC
        } else {
            XJAR_CODEC_H264
        };
        let hdr10 = setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
        self.codec.store(codec, Ordering::Relaxed);
        self.platform.log(
            0,
            &format!(
                "STREAM video_setup codec={} {}x{}@{} hdr10={} format=0x{:x}",
                codec_name(codec),
                setup.width,
                setup.height,
                setup.fps,
                hdr10,
                setup.format
            ),
        );
        if self.platform.video_setup(
            codec,
            setup.width.max(1) as u32,
            setup.height.max(1) as u32,
            setup.fps.max(1) as u32,
            hdr10,
        ) {
            Ok(())
        } else {
            Err(-1)
        }
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        let data = frame.data();
        self.bytes_rx.fetch_add(data.len() as u64, Ordering::Relaxed);
        let is_idr = frame.frame_type == FrameType::Idr;
        if self
            .platform
            .video_submit(data, is_idr, frame.presentation_time_us)
        {
            DecodeStatus::Ok
        } else {
            DecodeStatus::NeedIdr
        }
    }

    fn stop(&mut self) {
        self.platform.video_stop();
    }
}

struct XboxAudioRenderer {
    platform: Platform,
    packets: Arc<AtomicU64>,
}

impl AudioRenderer for XboxAudioRenderer {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        let mut mapping = [0u8; 8];
        let count = setup.opus.mapping.len().min(8);
        mapping[..count].copy_from_slice(&setup.opus.mapping[..count]);
        let cfg = XjarAudioConfig {
            sample_rate: setup.opus.sample_rate.max(48000) as u32,
            channels: setup.opus.channel_count.clamp(1, 8) as u32,
            streams: setup.opus.streams.max(1) as u32,
            coupled_streams: setup.opus.coupled_streams as u32,
            samples_per_frame: setup.samples_per_frame.max(240),
            channel_mapping: mapping,
        };
        self.platform.log(
            0,
            &format!(
                "STREAM audio_init codec={} rate={} ch={} streams={}/{} spf={} dur_ms={} map={:?}",
                setup.codec,
                cfg.sample_rate,
                cfg.channels,
                cfg.streams,
                cfg.coupled_streams,
                cfg.samples_per_frame,
                setup.packet_duration_ms,
                &cfg.channel_mapping[..cfg.channels as usize]
            ),
        );
        if self.platform.audio_init(&cfg) {
            Ok(())
        } else {
            Err(-1)
        }
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        if packet.is_some() {
            self.packets.fetch_add(1, Ordering::Relaxed);
        }
        self.platform.audio_play(packet);
    }

    fn stop(&mut self) {
        self.platform.audio_stop();
    }
}

/// Main motors, then impulse triggers. The PC sets the two pairs with separate messages, so each
/// message has to leave the other pair running.
type Motors = [u16; 4];

struct XboxListener {
    platform: Platform,
    tx: Sender<StreamEvent>,
    motors: Mutex<[Motors; 4]>,
}

fn set_motor_pair(
    motors: &mut [Motors; 4],
    controller: u16,
    first: usize,
    pair: [u16; 2],
) -> Option<Motors> {
    let pad = motors.get_mut(usize::from(controller))?;
    pad[first..first + 2].copy_from_slice(&pair);
    Some(*pad)
}

impl XboxListener {
    fn rumble(&self, controller: u16, first: usize, pair: [u16; 2]) {
        if let Some([low, high, left, right]) =
            set_motor_pair(&mut lock(&self.motors), controller, first, pair)
        {
            self.platform.rumble(controller, low, high, left, right);
        }
    }
}

impl Listener for XboxListener {
    fn stage_starting(&self, stage: Stage) {
        let _ = self.tx.send(StreamEvent::Stage(stage.name().to_owned()));
    }

    fn stage_failed(&self, stage: Stage, error: i32) {
        self.platform.log(
            2,
            &format!("STREAM stage {} failed error={error}", stage.name()),
        );
    }

    fn connection_terminated(&self, error: i32) {
        let _ = self.tx.send(StreamEvent::Terminated(error));
    }

    fn control_event(&self, event: ControlEvent) {
        match event {
            ControlEvent::Rumble {
                controller,
                low_frequency,
                high_frequency,
            } => self.rumble(controller, 0, [low_frequency, high_frequency]),
            ControlEvent::RumbleTriggers {
                controller,
                left,
                right,
            } => self.rumble(controller, 2, [left, right]),
            _ => {}
        }
    }

    fn log(&self, message: &str) {
        self.platform.log(0, message);
    }
}

/// Always auto-negotiates the best hardware codecs supported by Xbox and host PC.
pub fn pick_video_formats(settings: &Settings, display: &XjarDisplayInfo) -> u32 {
    let want_hdr = settings.hdr && display.supports_hdr;
    let mut formats = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265;
    if want_hdr {
        formats |= VIDEO_FORMAT_H265_MAIN10;
    }
    if display.supports_av1 {
        formats |= VIDEO_FORMAT_AV1_MAIN8;
        if want_hdr {
            formats |= VIDEO_FORMAT_AV1_MAIN10;
        }
    }
    formats
}

pub fn pick_audio_config(audio: AudioChannels) -> AudioConfiguration {
    match audio {
        AudioChannels::Stereo => AudioConfiguration::STEREO,
        AudioChannels::Surround51 => AudioConfiguration::SURROUND_51,
        AudioChannels::Surround71 | AudioChannels::Surround714 => AudioConfiguration::SURROUND_71,
    }
}

/// Wi-Fi-friendly auto bitrate table tuned for crisp low-latency hardware encode/decode.
pub fn lan_auto_bitrate_kbps(_width: u32, height: u32, fps: u32) -> u32 {
    let high_fps = fps > 60;
    if height >= 2160 {
        if high_fps { 70_000 } else { 45_000 }
    } else if height >= 1440 {
        if high_fps { 45_000 } else { 30_000 }
    } else if height >= 1080 {
        if high_fps { 30_000 } else { 20_000 }
    } else if high_fps {
        18_000
    } else {
        12_000
    }
}

/// Computes even-aligned `(width, height, fps, bitrate_kbps)` cleanly without hidden Nightjar knobs.
pub fn resolve_stream_params(settings: &Settings, display: &XjarDisplayInfo) -> (u32, u32, u32, u32) {
    let (raw_w, raw_h) = if settings.width > 0 && settings.height > 0 {
        (settings.width, settings.height)
    } else {
        (
            if display.width > 0 { display.width } else { 1920 },
            if display.height > 0 { display.height } else { 1080 },
        )
    };
    let width = (raw_w.clamp(640, 3840) + 1) & !1;
    let height = (raw_h.clamp(360, 2160) + 1) & !1;
    let fps = if settings.fps == 0 {
        if display.refresh_hz >= 100 { 120 } else { 60 }
    } else {
        settings.fps.clamp(30, 120)
    };
    let bitrate_kbps = if settings.bitrate_kbps == 0 {
        lan_auto_bitrate_kbps(width, height, fps)
    } else {
        settings.bitrate_kbps.clamp(10_000, 150_000)
    };
    (width, height, fps, bitrate_kbps)
}

fn random_key_and_id() -> ([u8; 16], i32) {
    let rng = SystemRandom::new();
    let mut ri_key = [0u8; 16];
    let mut id_bytes = [0u8; 4];
    if rng.fill(&mut ri_key).is_ok() && rng.fill(&mut id_bytes).is_ok() {
        return (ri_key, i32::from_be_bytes(id_bytes) & 0x7FFF_FFFF);
    }
    let now_seed = nightjar_core::session::now_us();
    for (i, b) in ri_key.iter_mut().enumerate() {
        *b = ((now_seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(i as u64))
            >> 24) as u8;
    }
    (ri_key, (now_seed as i32) & 0x7FFF_FFFF)
}

/// Spawns the async HTTP launch/resume + `Session::start` worker thread.
pub fn spawn_launch(
    args: StreamLaunchArgs,
    platform: Platform,
    slot: Arc<StreamSlot>,
    interrupt: Arc<Interrupt>,
    tx: Sender<StreamEvent>,
) {
    let _ = std::thread::Builder::new()
        .name("xjar-launch".into())
        .spawn(move || {
            let (width, height, fps, bitrate_kbps) =
                resolve_stream_params(&args.settings, &args.display);
            let hdr = args.settings.hdr && args.display.supports_hdr;
            let sync = DisplaySync::from_settings(&args.settings, &args.display);
            let vrr = sync.tearing_requested(&args.display);
            let fast_refresh = sync.fast_refresh_requested(&args.display);
            let audio_cfg = pick_audio_config(args.settings.audio);

            let _ = tx.send(StreamEvent::Stage(format!(
                "Starting {} on {}…",
                args.app_name, args.host_name
            )));

            let (ri_key, ri_key_id) = random_key_and_id();

            if args.quit_first {
                platform.log(0, "STREAM cancelling running app before launch");
                if let Err(e) = args.client.cancel() {
                    platform.log(1, &format!("STREAM pre-launch cancel failed: {e}"));
                }
                if interrupt.is_interrupted() {
                    return;
                }
            }

            let req = LaunchRequest {
                app_id: args.app_id,
                app_uuid: args.app_uuid.clone(),
                width,
                height,
                fps,
                client_refresh_rate_x100: fps * 100,
                vrr,
                play_local_audio: args.settings.play_audio_on_host,
                hdr,
                ten_bit_sdr: false,
                audio: audio_cfg,
                ri_key,
                ri_key_id,
                gamepad_mask: 0x0F,
                rate_change: true,
                confirm_replace: args.confirm_replace,
                ..LaunchRequest::default()
            };

            let verb = if args.resume { "resume" } else { "launch" };
            platform.log(
                0,
                &format!(
                    "STREAM http {verb} host={} ({}) app={} ({}) {width}x{height}@{fps} bitrate={bitrate_kbps}kbps sync={} pc_speakers={} confirm_replace={}",
                    args.host_name, args.address, args.app_name, args.app_id, sync.label(),
                    args.settings.play_audio_on_host, args.confirm_replace
                ),
            );

            let launch_res = if args.resume {
                args.client.resume(&req, &args.info)
            } else {
                args.client.launch(&req, &args.info)
            };

            let reply = match launch_res {
                Ok(Some(r)) => r,
                Ok(None) => {
                    platform.log(2, &format!("STREAM http {verb} returned gamesession=0"));
                    let _ = tx.send(StreamEvent::Failed(
                        "Host declined to start the session".into(),
                    ));
                    return;
                }
                Err(e) if asks_to_confirm_replace(&e) => {
                    platform.log(1, "STREAM host asked to confirm replacing running app");
                    let _ = tx.send(StreamEvent::NeedsConfirmReplace {
                        running: args.running_app_name,
                    });
                    return;
                }
                Err(e) => {
                    platform.log(2, &format!("STREAM http {verb} error: {e}"));
                    let _ = tx.send(StreamEvent::Failed(format!("Host refused launch: {e}")));
                    return;
                }
            };

            if interrupt.is_interrupted() {
                return;
            }

            let stream_addr = reply
                .stream_address
                .clone()
                .unwrap_or_else(|| args.address.clone());
            platform.log(
                0,
                &format!(
                    "STREAM http ok stream_addr={stream_addr} rtsp_url={}",
                    reply.rtsp_session_url.as_deref().unwrap_or("<none>")
                ),
            );
            let scm = {
                let raw = args.info.trusted_codec_mode_support();
                if raw != 0 { raw } else { SCM_H264 }
            };
            let supported_formats = pick_video_formats(&args.settings, &args.display);
            let encryption_flags = ENCFLG_ALL;
            let mut ri_iv = [0u8; 16];
            ri_iv[..4].copy_from_slice(&ri_key_id.to_be_bytes());
            let mut stream_cfg = StreamConfig::default();
            stream_cfg.width = width as i32;
            stream_cfg.height = height as i32;
            stream_cfg.fps = fps as i32;
            stream_cfg.bitrate_kbps = bitrate_kbps as i32;
            stream_cfg.audio = audio_cfg;
            stream_cfg.remote_input_aes_key = ri_key;
            stream_cfg.remote_input_aes_iv = ri_iv;
            stream_cfg.supported_video_formats = supported_formats;
            stream_cfg.client_refresh_rate_x100 = (fps * 100) as i32;
            stream_cfg.screen_rate_x100 = if fast_refresh {
                12_000
            } else {
                args.display.refresh_hz.max(60) * 100
            };
            stream_cfg.color_space = if hdr {
                COLORSPACE_REC_2020
            } else {
                COLORSPACE_REC_709
            };
            stream_cfg.color_range = COLOR_RANGE_LIMITED;
            stream_cfg.encryption_flags = encryption_flags;
            // Do NOT set CAPABILITY_DIRECT_SUBMIT on video: run D3D11VA decode on its own thread
            // so GPU/driver locks never stall the UDP receive thread.
            stream_cfg.video_capabilities = CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC
                | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1;
            stream_cfg.audio_capabilities = CAPABILITY_DIRECT_SUBMIT;

            platform.log(
                0,
                &format!(
                    "STREAM launch {width}x{height}@{fps} bitrate={bitrate_kbps}kbps formats=0x{supported_formats:x} scm=0x{scm:x} hdr={hdr} vrr={vrr} fast={fast_refresh} enc=0x{encryption_flags:x}"
                ),
            );

            let host_info = HostInfo {
                address: stream_addr,
                app_version: args
                    .info
                    .app_version
                    .clone()
                    .unwrap_or_else(|| "7.1.431.-1".into()),
                rtsp_session_url: reply.rtsp_session_url.clone(),
                server_codec_mode_support: scm,
            };

            let session_cfg = SessionConfig {
                stream: stream_cfg,
                location: Location::Auto,
                network_grace: Duration::from_secs(5),
                unbatched_input: true,
                network_priority: true,
                receive_decode_priority: true,
                receive_coalescing: true,
                // Keep nightjar-core's default bound (15). Bound=1 overflows on normal Wi-Fi 2-frame
                // bursts and triggers IDR storms; VideoDecoder::publish() already drops superseded
                // decoded frames after decode so display latency stays at 0-1 frame.
                decode_queue_bound: 0,
                ..SessionConfig::default()
            };

            let codec = Arc::new(AtomicU32::new(0));
            let video_bytes_rx = Arc::new(AtomicU64::new(0));
            let audio_packets_received = Arc::new(AtomicU64::new(0));
            let decoder = Box::new(XboxVideoDecoder {
                platform: platform.clone(),
                codec: Arc::clone(&codec),
                bytes_rx: Arc::clone(&video_bytes_rx),
            });
            let audio = Box::new(XboxAudioRenderer {
                platform: platform.clone(),
                packets: Arc::clone(&audio_packets_received),
            });
            let listener = Arc::new(XboxListener {
                platform: platform.clone(),
                tx: tx.clone(),
                motors: Mutex::default(),
            });

            let _starting = slot.start();
            if interrupt.is_interrupted() {
                return;
            }
            match Session::start(&host_info, session_cfg, decoder, audio, listener, &interrupt) {
                Ok(session) if interrupt.is_interrupted() => session.stop(),
                Ok(session) => {
                    let input = session.input_handle();
                    platform.request_display_mode(width, height, fps, hdr, vrr);
                    let _ = tx.send(StreamEvent::Started(Box::new(RunningStream {
                        host_uuid: args.host_uuid,
                        app_id: args.app_id,
                        app_name: args.app_name,
                        width,
                        height,
                        fps,
                        bitrate_kbps,
                        hdr,
                        vrr,
                        codec,
                        session,
                        input,
                        render_us: Arc::new(AtomicU32::new(0)),
                        hdr_active: Arc::new(AtomicBool::new(false)),
                        tearing_active: Arc::new(AtomicBool::new(false)),
                        video_bytes_rx,
                        presented_frames: Arc::new(AtomicU64::new(0)),
                        audio_packets_received,
                        arrived_pads: Mutex::new(0),
                    })));
                }
                Err(e) => {
                    platform.log(
                        2,
                        &format!(
                            "STREAM Session::start failed stage={} code={} msg={}",
                            e.stage.name(),
                            e.code,
                            e.message
                        ),
                    );
                    let _ = tx.send(StreamEvent::Failed(format!(
                        "{} failed (code {}): {}",
                        e.stage.name(),
                        e.code,
                        e.message
                    )));
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopping_stream_leaves_the_caller_free_and_holds_the_next_start() {
        let slot = Arc::new(StreamSlot::default());
        let (release, released) = std::sync::mpsc::channel::<()>();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stopped);
        slot.stop_in_background(move || {
            let _ = released.recv();
            flag.store(true, Ordering::SeqCst);
        });
        let next = std::thread::spawn({
            let (slot, stopped) = (Arc::clone(&slot), Arc::clone(&stopped));
            move || {
                let _starting = slot.start();
                stopped.load(Ordering::SeqCst)
            }
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(!next.is_finished(), "the next stream must wait for the decoder");
        release.send(()).unwrap();
        assert!(next.join().unwrap());
        slot.drain();
    }

    #[test]
    fn missing_sound_is_traced_to_where_it_stops() {
        let find = AudioProblem::find;
        let fine = AudioHealth { decoded_packets: 9_000, audible_packets: 5, playing: true };
        let silent = AudioHealth { audible_packets: 0, ..fine };
        let stuck = AudioHealth { playing: false, ..fine };
        let none = AudioHealth::default();
        assert_eq!(find(60.0, 9_000, &fine), None);
        assert_eq!(find(5.0, 0, &none), None, "still starting");
        assert_eq!(find(12.0, 0, &none), Some(AudioProblem::NothingReceived));
        assert_eq!(find(12.0, 900, &silent), None, "a quiet loading screen");
        assert_eq!(find(45.0, 9_000, &silent), Some(AudioProblem::PcSilent));
        assert_eq!(find(45.0, 9_000, &stuck), Some(AudioProblem::NotPlaying));
        assert_eq!(find(45.0, 9_000, &none), Some(AudioProblem::NotPlaying));
    }

    #[test]
    fn trigger_and_main_rumble_do_not_stop_each_other() {
        let mut motors = [Motors::default(); 4];
        assert_eq!(set_motor_pair(&mut motors, 1, 0, [10, 20]), Some([10, 20, 0, 0]));
        assert_eq!(set_motor_pair(&mut motors, 1, 2, [30, 40]), Some([10, 20, 30, 40]));
        assert_eq!(set_motor_pair(&mut motors, 1, 0, [0, 0]), Some([0, 0, 30, 40]));
        assert_eq!(set_motor_pair(&mut motors, 4, 0, [1, 1]), None);
    }

    #[test]
    fn resolve_stream_params_uses_lan_auto_bitrates() {
        let settings = Settings::default();
        assert_eq!(settings.bitrate_kbps, 0);

        let fhd60 = XjarDisplayInfo {
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            ..Default::default()
        };
        assert_eq!(
            resolve_stream_params(&settings, &fhd60),
            (1920, 1080, 60, 20_000)
        );

        let uhd60 = XjarDisplayInfo {
            width: 3840,
            height: 2160,
            refresh_hz: 60,
            ..Default::default()
        };
        assert_eq!(
            resolve_stream_params(&settings, &uhd60),
            (3840, 2160, 60, 45_000)
        );

        let mut custom = Settings::default();
        custom.bitrate_kbps = 60_000;
        assert_eq!(
            resolve_stream_params(&custom, &fhd60),
            (1920, 1080, 60, 60_000)
        );

        assert_eq!(lan_auto_bitrate_kbps(1280, 720, 60), 12_000);
        assert_eq!(lan_auto_bitrate_kbps(1280, 720, 120), 18_000);
        assert_eq!(lan_auto_bitrate_kbps(1920, 1080, 120), 30_000);
        assert_eq!(lan_auto_bitrate_kbps(2560, 1440, 60), 30_000);
        assert_eq!(lan_auto_bitrate_kbps(2560, 1440, 120), 45_000);
        assert_eq!(lan_auto_bitrate_kbps(3840, 2160, 120), 70_000);
    }

    #[test]
    fn resolve_stream_params_handles_120hz_hdr_and_display_sync_fallback() {
        let mut settings = Settings::default();
        let uhd120 = XjarDisplayInfo {
            width: 3840,
            height: 2160,
            refresh_hz: 120,
            supports_hdr: true,
            supports_av1: true,
            supports_120hz: true,
            supports_vrr: false,
            ..Default::default()
        };
        assert_eq!(
            resolve_stream_params(&settings, &uhd120),
            (3840, 2160, 120, 70_000)
        );
        // When default vrr=true and TV supports 120 Hz without VRR, automatically select Vsync120.
        assert_eq!(DisplaySync::from_settings(&settings, &uhd120), DisplaySync::Vsync120);

        let tv60 = XjarDisplayInfo {
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            ..Default::default()
        };
        assert_eq!(DisplaySync::from_settings(&settings, &tv60), DisplaySync::Vsync);

        DisplaySync::Vsync.apply_to(&mut settings);
        assert_eq!(DisplaySync::from_settings(&settings, &uhd120), DisplaySync::Vsync);

        settings.hdr = true;
        let formats = pick_video_formats(&settings, &uhd120);
        assert_ne!(formats & VIDEO_FORMAT_H265, 0);
        assert_ne!(formats & VIDEO_FORMAT_H265_MAIN10, 0);
        assert_ne!(formats & VIDEO_FORMAT_AV1_MAIN8, 0);
        assert_ne!(formats & VIDEO_FORMAT_AV1_MAIN10, 0);
    }
}
