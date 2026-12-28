// SPDX-License-Identifier: GPL-3.0-only
//! Bridges `nightjar_core::session::Session` to the Xbox C++/WinRT shell callbacks.

use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nightjar_core::control::ControlEvent;
use nightjar_core::http::{HostClient, LaunchRequest};
use nightjar_core::sdp::{
    AudioConfiguration, CAPABILITY_DIRECT_SUBMIT, CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1,
    CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC, COLOR_RANGE_FULL, COLOR_RANGE_LIMITED,
    COLORSPACE_REC_709, COLORSPACE_REC_2020, ENCFLG_ALL, StreamConfig, VIDEO_FORMAT_AV1_MAIN8,
    VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
    VIDEO_FORMAT_MASK_AV1, VIDEO_FORMAT_MASK_H265, VIDEO_FORMAT_MASK_10BIT,
};
use nightjar_core::session::{
    AudioRenderer, AudioSetup, DecodeStatus, HostInfo, InputHandle, Interrupt, Listener, Location,
    Session, SessionConfig, Stage, VideoDecoder, VideoSetup,
};
use nightjar_core::video::{Frame, FrameType};
use nightjar_desktop_config::config::{AudioChannels, CodecPreference, Settings};
use nightjar_policy::http::ServerInfo;

use crate::ffi_types::{
    Platform, XJAR_CODEC_AV1, XJAR_CODEC_H264, XJAR_CODEC_HEVC, XjarAudioConfig, XjarDisplayInfo,
};

pub enum StreamEvent {
    Stage(String),
    Started(Box<RunningStream>),
    Failed(String),
    Terminated(i32),
}

pub struct StreamLaunchArgs {
    pub host_uuid: String,
    pub host_name: String,
    pub address: String,
    pub app_id: i32,
    pub app_name: String,
    pub resume: bool,
    pub client: HostClient,
    pub info: ServerInfo,
    pub settings: Settings,
    pub display: XjarDisplayInfo,
}

pub struct RunningStream {
    pub host_uuid: String,
    #[allow(dead_code)]
    pub app_id: i32,
    #[allow(dead_code)]
    pub app_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hdr: bool,
    pub vrr: bool,
    pub session: Session,
    pub input: InputHandle,
    pub render_us: Arc<AtomicU32>,
    pub hdr_active: Arc<AtomicBool>,
    pub arrived_pads: Mutex<u16>,
}

impl RunningStream {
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
        let _ = self
            .input
            .input(|q| q.send_keyboard(vk, pressed, modifiers, 0));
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
        let is_idr = frame.frame_type == FrameType::Idr;
        if self
            .platform
            .video_submit(frame.data(), is_idr, frame.presentation_time_us)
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
        if self.platform.audio_init(&cfg) {
            Ok(())
        } else {
            Err(-1)
        }
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        self.platform.audio_play(packet);
    }

    fn stop(&mut self) {
        self.platform.audio_stop();
    }
}

struct XboxListener {
    platform: Platform,
    tx: Sender<StreamEvent>,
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
            } => {
                self.platform
                    .rumble(controller, low_frequency, high_frequency, 0, 0);
            }
            ControlEvent::RumbleTriggers {
                controller,
                left,
                right,
            } => {
                self.platform.rumble(controller, 0, 0, left, right);
            }
            _ => {}
        }
    }

    fn log(&self, message: &str) {
        self.platform.log(0, message);
    }
}

pub fn pick_video_formats(settings: &Settings, display: &XjarDisplayInfo) -> u32 {
    let want_hdr = settings.hdr && display.supports_hdr;
    let av1_ok = display.supports_av1;
    let mut formats = VIDEO_FORMAT_H264;
    match settings.codec {
        CodecPreference::H264 => {}
        CodecPreference::Hevc => {
            formats |= VIDEO_FORMAT_H265;
            if want_hdr || settings.sdr_10bit {
                formats |= VIDEO_FORMAT_H265_MAIN10;
            }
        }
        CodecPreference::Av1 => {
            formats |= VIDEO_FORMAT_H265;
            if want_hdr || settings.sdr_10bit {
                formats |= VIDEO_FORMAT_H265_MAIN10;
            }
            if av1_ok {
                formats |= VIDEO_FORMAT_AV1_MAIN8;
                if want_hdr || settings.sdr_10bit {
                    formats |= VIDEO_FORMAT_AV1_MAIN10;
                }
            }
        }
        CodecPreference::Auto | CodecPreference::PyroWave | CodecPreference::PyroWave444 => {
            formats |= VIDEO_FORMAT_H265;
            if want_hdr || settings.sdr_10bit {
                formats |= VIDEO_FORMAT_H265_MAIN10;
            }
            if av1_ok {
                formats |= VIDEO_FORMAT_AV1_MAIN8;
                if want_hdr || settings.sdr_10bit {
                    formats |= VIDEO_FORMAT_AV1_MAIN10;
                }
            }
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

/// Spawns the async HTTP launch/resume + `Session::start` worker thread.
pub fn spawn_launch(
    args: StreamLaunchArgs,
    platform: Platform,
    interrupt: Arc<Interrupt>,
    tx: Sender<StreamEvent>,
) {
    let _ = std::thread::Builder::new()
        .name("xjar-launch".into())
        .spawn(move || {
            let width = if args.settings.width == 0 {
                args.display.width.clamp(1280, 3840)
            } else {
                args.settings.width.clamp(1280, 3840)
            };
            let height = if args.settings.height == 0 {
                args.display.height.clamp(720, 2160)
            } else {
                args.settings.height.clamp(720, 2160)
            };
            let fps = if args.settings.fps == 0 {
                args.display.refresh_hz.clamp(30, 120)
            } else {
                args.settings.fps.clamp(30, 120)
            };
            let hdr = args.settings.hdr && args.display.supports_hdr;
            let vrr = args.settings.vrr && args.display.supports_vrr;
            let audio_cfg = pick_audio_config(args.settings.audio);

            let _ = tx.send(StreamEvent::Stage(format!(
                "Starting {} on {}…",
                args.app_name, args.host_name
            )));

            let mut ri_key = [0u8; 16];
            let now_seed = nightjar_core::session::now_us();
            for (i, b) in ri_key.iter_mut().enumerate() {
                *b = ((now_seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(i as u64))
                    >> 24) as u8;
            }
            let ri_key_id = (now_seed as i32) & 0x7FFF_FFFF;

            let req = LaunchRequest {
                app_id: args.app_id,
                width,
                height,
                fps,
                client_refresh_rate_x100: args.display.refresh_hz * 100,
                vrr,
                play_local_audio: args.settings.play_audio_on_host,
                hdr,
                ten_bit_sdr: !hdr && args.settings.sdr_10bit,
                audio: audio_cfg,
                ri_key,
                ri_key_id,
                gamepad_mask: 0x0F,
                ..LaunchRequest::default()
            };

            let launch_res = if args.resume {
                args.client.resume(&req, &args.info)
            } else {
                args.client.launch(&req, &args.info)
            };

            let reply = match launch_res {
                Ok(Some(r)) => r,
                Ok(None) => {
                    let _ = tx.send(StreamEvent::Failed(
                        "Host declined to start the session".into(),
                    ));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(StreamEvent::Failed(format!("Host refused launch: {e}")));
                    return;
                }
            };

            if interrupt.is_interrupted() {
                return;
            }

            let supported_formats = pick_video_formats(&args.settings, &args.display);
            let mut ri_iv = [0u8; 16];
            ri_iv[..4].copy_from_slice(&ri_key_id.to_be_bytes());
            let mut stream_cfg = StreamConfig::default();
            stream_cfg.width = width as i32;
            stream_cfg.height = height as i32;
            stream_cfg.fps = fps as i32;
            stream_cfg.bitrate_kbps = args.settings.bitrate_kbps.max(2000) as i32;
            stream_cfg.audio = audio_cfg;
            stream_cfg.remote_input_aes_key = ri_key;
            stream_cfg.remote_input_aes_iv = ri_iv;
            stream_cfg.supported_video_formats = supported_formats;
            stream_cfg.client_refresh_rate_x100 = (fps * 100) as i32;
            stream_cfg.screen_rate_x100 = args.display.refresh_hz * 100;
            stream_cfg.color_space = if hdr {
                COLORSPACE_REC_2020
            } else {
                COLORSPACE_REC_709
            };
            stream_cfg.color_range = if args.settings.full_range {
                COLOR_RANGE_FULL
            } else {
                COLOR_RANGE_LIMITED
            };
            stream_cfg.encryption_flags = ENCFLG_ALL;
            stream_cfg.video_capabilities = CAPABILITY_DIRECT_SUBMIT
                | CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC
                | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1;
            stream_cfg.audio_capabilities = CAPABILITY_DIRECT_SUBMIT;

            let host_info = HostInfo {
                address: args.address.clone(),
                app_version: args.info.app_version.clone().unwrap_or_default(),
                rtsp_session_url: reply.rtsp_session_url.clone(),
                server_codec_mode_support: args.info.trusted_codec_mode_support(),
            };

            let session_cfg = SessionConfig {
                stream: stream_cfg,
                location: Location::Auto,
                network_grace: Duration::from_secs(5),
                network_priority: true,
                receive_decode_priority: true,
                receive_coalescing: true,
                ..SessionConfig::default()
            };

            let decoder = Box::new(XboxVideoDecoder {
                platform: platform.clone(),
            });
            let audio = Box::new(XboxAudioRenderer {
                platform: platform.clone(),
            });
            let listener = Arc::new(XboxListener {
                platform: platform.clone(),
                tx: tx.clone(),
            });

            match Session::start(&host_info, session_cfg, decoder, audio, listener, &interrupt) {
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
                        hdr,
                        vrr,
                        session,
                        input,
                        render_us: Arc::new(AtomicU32::new(0)),
                        hdr_active: Arc::new(AtomicBool::new(hdr)),
                        arrived_pads: Mutex::new(0),
                    })));
                }
                Err(e) => {
                    let _ = tx.send(StreamEvent::Failed(format!("Stream connection failed: {e}")));
                }
            }
        });
}
