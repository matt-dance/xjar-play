// SPDX-License-Identifier: GPL-3.0-only
//! XNOW-Play-styled Settings model mapped directly onto `nightjar-desktop-config::Settings`.

use nightjar_desktop_config::config::{AudioChannels, CodecPreference, Settings, Upscaling};

use crate::ffi_types::{
    XJAR_CONSOLE_SERIES_S, XJAR_CONSOLE_SERIES_X, XJAR_CONSOLE_XBOX_ONE, XjarDisplayInfo,
};
use crate::stream::{DisplaySync, resolve_stream_params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Compatible,
    Balanced,
    Best,
    Custom,
}

impl Preset {
    pub fn label(self) -> &'static str {
        match self {
            Preset::Compatible => "Most compatible",
            Preset::Balanced => "Balanced",
            Preset::Best => "Best",
            Preset::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum SettingId {
    Preset = 0,
    Resolution = 1,
    FrameRate = 2,
    Bitrate = 3,
    Codec = 4,
    Hdr = 5,
    Upscaling = 6,
    DisplaySync = 7,
    StreamStats = 8,
    AudioChannels = 9,
    PlayAudioOnHost = 10,
    UiSounds = 11,
    Deadzone = 12,
    Vibration = 13,
}

impl SettingId {
    pub const ALL: [SettingId; 14] = [
        SettingId::Preset,
        SettingId::Resolution,
        SettingId::FrameRate,
        SettingId::Bitrate,
        SettingId::Codec,
        SettingId::Hdr,
        SettingId::Upscaling,
        SettingId::DisplaySync,
        SettingId::StreamStats,
        SettingId::AudioChannels,
        SettingId::PlayAudioOnHost,
        SettingId::UiSounds,
        SettingId::Deadzone,
        SettingId::Vibration,
    ];

    pub fn heading(self) -> Option<&'static str> {
        match self {
            SettingId::Preset => Some("Picture"),
            SettingId::DisplaySync => Some("While playing"),
            SettingId::Deadzone => Some("Controller"),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SettingId::Preset => "Preset",
            SettingId::Resolution => "Resolution",
            SettingId::FrameRate => "Frame rate",
            SettingId::Bitrate => "Bitrate",
            SettingId::Codec => "Video codec",
            SettingId::Hdr => "HDR",
            SettingId::Upscaling => "Upscaling",
            SettingId::DisplaySync => "Display sync",
            SettingId::StreamStats => "Stream statistics",
            SettingId::AudioChannels => "Audio channels",
            SettingId::PlayAudioOnHost => "Play audio on PC",
            SettingId::UiSounds => "Menu sounds",
            SettingId::Deadzone => "Stick dead zone",
            SettingId::Vibration => "Vibration",
        }
    }

    pub fn applies_in_game(self) -> bool {
        matches!(
            self,
            SettingId::Upscaling
                | SettingId::DisplaySync
                | SettingId::StreamStats
                | SettingId::UiSounds
                | SettingId::Deadzone
                | SettingId::Vibration
        )
    }
}

pub fn console_name(kind: u32) -> &'static str {
    match kind {
        XJAR_CONSOLE_SERIES_X => "Xbox Series X",
        XJAR_CONSOLE_SERIES_S => "Xbox Series S",
        XJAR_CONSOLE_XBOX_ONE => "Xbox One",
        _ => "Xbox",
    }
}

pub fn hdmi_output_text(d: &XjarDisplayInfo) -> String {
    if d.height == 0 || d.refresh_hz == 0 {
        return "Not reported".into();
    }
    format!(
        "{} × {} at {} Hz{}",
        d.width,
        d.height,
        d.refresh_hz,
        if d.hdr_active { " HDR" } else { "" }
    )
}

pub fn picture_summary(settings: &Settings, display: &XjarDisplayInfo) -> String {
    let (_w, h, fps, _br) = resolve_stream_params(settings, display);
    let res = if h >= 2160 {
        "4K".to_owned()
    } else {
        format!("{h}p")
    };
    let hdr = if settings.hdr && display.supports_hdr {
        " HDR"
    } else {
        ""
    };
    format!("{res} at {fps} FPS{hdr}")
}

fn preset_values(preset: Preset, d: &XjarDisplayInfo) -> (u32, u32, u32, u32, CodecPreference) {
    match preset {
        Preset::Compatible => (1920, 1080, 60, 0, CodecPreference::Auto),
        Preset::Balanced => {
            if d.console_kind == XJAR_CONSOLE_SERIES_X {
                (2560, 1440, 60, 0, CodecPreference::Auto)
            } else {
                (1920, 1080, if d.supports_120hz { 120 } else { 60 }, 0, CodecPreference::Auto)
            }
        }
        Preset::Best => {
            let uhd = d.console_kind == XJAR_CONSOLE_SERIES_X && d.supports_4k;
            let (w, h) = if uhd { (3840, 2160) } else { (2560, 1440) };
            let fps = if d.supports_120hz && (!uhd || d.supports_4k120) {
                120
            } else {
                60
            };
            (w, h, fps, 0, CodecPreference::Auto)
        }
        Preset::Custom => (0, 0, 0, 0, CodecPreference::Auto),
    }
}

pub fn current_preset(s: &Settings, d: &XjarDisplayInfo) -> Preset {
    for p in [Preset::Compatible, Preset::Balanced, Preset::Best] {
        let (w, h, fps, br, codec) = preset_values(p, d);
        if s.width == w && s.height == h && s.fps == fps && s.bitrate_kbps == br && s.codec == codec {
            return p;
        }
    }
    Preset::Custom
}

pub fn setting_value(id: SettingId, s: &Settings, d: &XjarDisplayInfo) -> String {
    match id {
        SettingId::Preset => current_preset(s, d).label().to_owned(),
        SettingId::Resolution => {
            if s.width == 0 || s.height == 0 {
                let (rw, rh, _, _) = resolve_stream_params(s, d);
                format!("Auto ({rw} × {rh})")
            } else {
                format!("{} × {}", s.width, s.height)
            }
        }
        SettingId::FrameRate => {
            if s.fps == 0 {
                let (_, _, rf, _) = resolve_stream_params(s, d);
                format!("Auto ({rf} FPS)")
            } else {
                format!("{} FPS", s.fps)
            }
        }
        SettingId::Bitrate => {
            if s.bitrate_kbps == 0 {
                let (_, _, _, br) = resolve_stream_params(s, d);
                format!("Auto ({} Mb/s)", (br + 500) / 1000)
            } else {
                format!("{} Mb/s", (s.bitrate_kbps + 500) / 1000)
            }
        }
        SettingId::Codec => match s.codec {
            CodecPreference::H264 => "H.264".into(),
            CodecPreference::Hevc => "HEVC (H.265)".into(),
            CodecPreference::Av1 => {
                if d.supports_av1 {
                    "AV1".into()
                } else {
                    "AV1 (HEVC fallback)".into()
                }
            }
            _ => {
                if d.supports_av1 {
                    "Automatic (AV1/HEVC)".into()
                } else {
                    "Automatic (HEVC)".into()
                }
            }
        },
        SettingId::Hdr => {
            if s.hdr {
                if d.supports_hdr {
                    "On (HDR10)".into()
                } else {
                    "On (TV SDR)".into()
                }
            } else {
                "Off (SDR)".into()
            }
        }
        SettingId::Upscaling => match s.upscaling {
            Upscaling::Fsr1 => "FSR 1".into(),
            Upscaling::Sgsr1 => "SGSR 1".into(),
            _ => "Bilinear".into(),
        },
        SettingId::DisplaySync => DisplaySync::from_settings(s, d).label().to_owned(),
        SettingId::StreamStats => if s.overlay { "Shown" } else { "Hidden" }.into(),
        SettingId::AudioChannels => match s.audio {
            AudioChannels::Surround51 => "5.1 Surround".into(),
            AudioChannels::Surround71 | AudioChannels::Surround714 => "7.1 Surround".into(),
            _ => "Stereo".into(),
        },
        SettingId::PlayAudioOnHost => if s.play_audio_on_host { "On" } else { "Off" }.into(),
        SettingId::UiSounds => if s.ui_sounds { "On" } else { "Off" }.into(),
        SettingId::Deadzone => format!("{}%", s.deadzone.clamp(0, 30)),
        SettingId::Vibration => if !s.disable_rumble { "On" } else { "Off" }.into(),
    }
}

pub fn setting_help(id: SettingId, s: &Settings, d: &XjarDisplayInfo) -> String {
    match id {
        SettingId::Preset => format!(
            "Starting points for {}. Changing resolution, frame rate, bitrate, or codec switches this to Custom.",
            console_name(d.console_kind)
        ),
        SettingId::Resolution => {
            "Stream resolution requested from your PC. Your Xbox scales the image to its HDMI output.".into()
        }
        SettingId::FrameRate => {
            if !d.supports_120hz {
                "You can request 120 FPS, though Xbox has not reported a 120 Hz TV mode.".into()
            } else {
                "Target stream frame rate. Higher frame rates cut motion blur and input delay.".into()
            }
        }
        SettingId::Bitrate => {
            "Target video bandwidth sent over your network. Auto picks an ideal bitrate for your resolution and FPS; lower it if frames drop.".into()
        }
        SettingId::Codec => {
            "H.264 stops at 1080p60 SDR on Xbox. HEVC supports 4K120 and HDR10; AV1 requires Series X/S hardware decode support.".into()
        }
        SettingId::Hdr => {
            if d.supports_hdr {
                "Requests HDR10 (10-bit BT.2020 PQ). Your TV switches to HDR10 automatically when an HDR frame arrives.".into()
            } else {
                "Xbox has not reported HDR10 support for the current display, so streams remain in SDR.".into()
            }
        }
        SettingId::Upscaling => {
            "Spatial upscaler applied on the Xbox GPU when the stream resolution is smaller than your TV output.".into()
        }
        SettingId::DisplaySync => match DisplaySync::from_settings(s, d) {
            DisplaySync::Vrr => {
                "Least delay: presents each frame immediately with ALLOW_TEARING. Turn on VRR in Xbox Display settings for tear-free pacing.".into()
            }
            DisplaySync::Vsync120 => {
                "No tearing. Refreshes your TV at 120 Hz so even 60 FPS games wait half as long to appear.".into()
            }
            DisplaySync::Vsync => {
                if d.supports_120hz || d.supports_vrr {
                    "No tearing. Standard refresh sync; VSync at 120 Hz or VRR (fastest) lowers latency further.".into()
                } else {
                    "No tearing. Waits for each TV refresh before showing the newest decoded frame.".into()
                }
            }
        },
        SettingId::StreamStats => {
            "Shows live frame rate, network delay, and bitrate along the top-left while playing.".into()
        }
        SettingId::AudioChannels => {
            "Opus audio channel layout. Surround layouts fall back cleanly to stereo downmix if the Xbox output is stereo.".into()
        }
        SettingId::PlayAudioOnHost => {
            "Keep playing game audio through your PC's speakers as well as your Xbox.".into()
        }
        SettingId::UiSounds => {
            "Play soft tactile feedback sounds when moving focus, switching tabs, and launching games.".into()
        }
        SettingId::Deadzone => {
            "Ignore small resting stick drift up to this percentage. Applied immediately in game.".into()
        }
        SettingId::Vibration => {
            "Pass host controller motor and Xbox impulse trigger rumble through to your controller.".into()
        }
    }
}

pub fn cycle_setting(s: &mut Settings, id: SettingId, dir: i32, d: &XjarDisplayInfo) -> bool {
    let step = if dir < 0 { -1isize } else { 1isize };
    match id {
        SettingId::Preset => {
            let presets = [Preset::Compatible, Preset::Balanced, Preset::Best];
            let cur = current_preset(s, d);
            let cur_i = match cur {
                Preset::Compatible => 0isize,
                Preset::Balanced => 1,
                Preset::Best => 2,
                Preset::Custom => if step > 0 { -1 } else { 3 },
            };
            let next = presets[(cur_i + step).rem_euclid(3) as usize];
            let (w, h, fps, br, codec) = preset_values(next, d);
            s.width = w;
            s.height = h;
            s.fps = fps;
            s.bitrate_kbps = br;
            s.codec = codec;
            true
        }
        SettingId::Resolution => {
            let modes: [(u32, u32); 5] = [
                (0, 0),
                (1280, 720),
                (1920, 1080),
                (2560, 1440),
                (3840, 2160),
            ];
            let cur = modes
                .iter()
                .position(|&(w, h)| w == s.width && h == s.height)
                .unwrap_or(0) as isize;
            let next = modes[(cur + step).rem_euclid(modes.len() as isize) as usize];
            s.width = next.0;
            s.height = next.1;
            true
        }
        SettingId::FrameRate => {
            let rates: [u32; 4] = [0, 30, 60, 120];
            let cur = rates.iter().position(|&f| f == s.fps).unwrap_or(0) as isize;
            s.fps = rates[(cur + step).rem_euclid(rates.len() as isize) as usize];
            true
        }
        SettingId::Bitrate => {
            // Cycle: 0 (Auto) -> 10..=150 Mb/s step 5
            let mbps = s.bitrate_kbps / 1000;
            let next_mbps = if mbps == 0 {
                if step > 0 { 10 } else { 150 }
            } else if step > 0 {
                if mbps >= 150 { 0 } else { ((mbps / 5) + 1) * 5 }
            } else if mbps <= 10 {
                0
            } else {
                ((mbps.saturating_sub(1)) / 5) * 5
            };
            s.bitrate_kbps = next_mbps * 1000;
            true
        }
        SettingId::Codec => {
            let list = [
                CodecPreference::Auto,
                CodecPreference::H264,
                CodecPreference::Hevc,
                CodecPreference::Av1,
            ];
            let cur = list.iter().position(|&c| c == s.codec).unwrap_or(0) as isize;
            s.codec = list[(cur + step).rem_euclid(list.len() as isize) as usize];
            true
        }
        SettingId::Hdr => {
            s.hdr = !s.hdr;
            true
        }
        SettingId::Upscaling => {
            let list = [Upscaling::Bilinear, Upscaling::Fsr1, Upscaling::Sgsr1];
            let cur = list.iter().position(|&u| u == s.upscaling).unwrap_or(0) as isize;
            s.upscaling = list[(cur + step).rem_euclid(list.len() as isize) as usize];
            true
        }
        SettingId::DisplaySync => {
            let cur = DisplaySync::from_settings(s, d);
            let next = cur.cycle(dir, d);
            if next != cur {
                next.apply_to(s);
                true
            } else {
                false
            }
        }
        SettingId::StreamStats => {
            s.overlay = !s.overlay;
            true
        }
        SettingId::AudioChannels => {
            let list = [
                AudioChannels::Stereo,
                AudioChannels::Surround51,
                AudioChannels::Surround71,
            ];
            let cur = list.iter().position(|&a| a == s.audio).unwrap_or(0) as isize;
            s.audio = list[(cur + step).rem_euclid(list.len() as isize) as usize];
            true
        }
        SettingId::PlayAudioOnHost => {
            s.play_audio_on_host = !s.play_audio_on_host;
            true
        }
        SettingId::UiSounds => {
            s.ui_sounds = !s.ui_sounds;
            true
        }
        SettingId::Deadzone => {
            let next = (s.deadzone as i32 + dir * 2).clamp(0, 30) as u32;
            if next != s.deadzone {
                s.deadzone = next;
                true
            } else {
                false
            }
        }
        SettingId::Vibration => {
            s.disable_rumble = !s.disable_rumble;
            true
        }
    }
}
