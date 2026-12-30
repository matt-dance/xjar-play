// SPDX-License-Identifier: GPL-3.0-only
//! Simplified 12-row Xbox Settings model mapped onto `nightjar-desktop-config::Settings`.

use nightjar_desktop_config::config::{AudioChannels, Settings};

use crate::ffi_types::{
    XJAR_CONSOLE_SERIES_S, XJAR_CONSOLE_SERIES_X, XJAR_CONSOLE_XBOX_ONE, XjarDisplayInfo,
};
use crate::stream::{DisplaySync, resolve_stream_params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Standard,
    Balanced,
    Best,
    Custom,
}

impl Preset {
    pub fn label(self) -> &'static str {
        match self {
            Preset::Standard => "Standard",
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
    Hdr = 4,
    DisplaySync = 5,
    Audio = 6,
    PcSpeakers = 7,
    StreamStats = 8,
    Deadzone = 9,
    Vibration = 10,
    UiSounds = 11,
}

impl SettingId {
    pub const ALL: [SettingId; 12] = [
        SettingId::Preset,
        SettingId::Resolution,
        SettingId::FrameRate,
        SettingId::Bitrate,
        SettingId::Hdr,
        SettingId::DisplaySync,
        SettingId::Audio,
        SettingId::PcSpeakers,
        SettingId::StreamStats,
        SettingId::Deadzone,
        SettingId::Vibration,
        SettingId::UiSounds,
    ];

    pub fn heading(self) -> Option<&'static str> {
        match self {
            SettingId::Preset => Some("Picture"),
            SettingId::DisplaySync => Some("Playback"),
            SettingId::Deadzone => Some("Controller & App"),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SettingId::Preset => "Preset",
            SettingId::Resolution => "Resolution",
            SettingId::FrameRate => "Frame rate",
            SettingId::Bitrate => "Bitrate",
            SettingId::Hdr => "HDR",
            SettingId::DisplaySync => "Display sync",
            SettingId::Audio => "Audio",
            SettingId::PcSpeakers => "PC speakers",
            SettingId::StreamStats => "Stream statistics",
            SettingId::Deadzone => "Stick dead zone",
            SettingId::Vibration => "Vibration",
            SettingId::UiSounds => "Menu sounds",
        }
    }

    pub fn applies_in_game(self) -> bool {
        matches!(
            self,
            SettingId::DisplaySync
                | SettingId::StreamStats
                | SettingId::Deadzone
                | SettingId::Vibration
                | SettingId::UiSounds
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

pub fn display_features_text(d: &XjarDisplayInfo) -> String {
    let mut parts = Vec::new();
    if d.supports_4k {
        parts.push("4K");
    }
    if d.supports_120hz {
        parts.push("120 Hz");
    }
    if d.supports_hdr {
        parts.push("HDR");
    }
    if d.supports_vrr {
        parts.push("VRR");
    }
    if parts.is_empty() {
        "Standard HD".into()
    } else {
        parts.join(" · ")
    }
}

fn short_res_label(height: u32) -> String {
    if height >= 2160 {
        "4K".into()
    } else {
        format!("{height}p")
    }
}

pub fn picture_summary(settings: &Settings, display: &XjarDisplayInfo) -> String {
    let (_w, h, fps, _br) = resolve_stream_params(settings, display);
    let hdr = if settings.hdr && display.supports_hdr {
        " HDR"
    } else {
        ""
    };
    format!("{} at {fps} FPS{hdr}", short_res_label(h))
}

fn preset_values(preset: Preset, d: &XjarDisplayInfo) -> (u32, u32, u32, u32) {
    match preset {
        Preset::Standard => (1920, 1080, 60, 0),
        Preset::Balanced => {
            if d.console_kind == XJAR_CONSOLE_SERIES_X {
                (2560, 1440, 60, 0)
            } else {
                (1920, 1080, if d.supports_120hz { 120 } else { 60 }, 0)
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
            (w, h, fps, 0)
        }
        Preset::Custom => (0, 0, 0, 0),
    }
}

pub fn current_preset(s: &Settings, d: &XjarDisplayInfo) -> Preset {
    for p in [Preset::Standard, Preset::Balanced, Preset::Best] {
        let (w, h, fps, br) = preset_values(p, d);
        if s.width == w && s.height == h && s.fps == fps && s.bitrate_kbps == br {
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
                let (_rw, rh, _, _) = resolve_stream_params(s, d);
                format!("Auto ({})", short_res_label(rh))
            } else {
                short_res_label(s.height)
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
        SettingId::Hdr => {
            if s.hdr {
                if d.supports_hdr {
                    "On".into()
                } else {
                    "On (TV SDR)".into()
                }
            } else {
                "Off".into()
            }
        }
        SettingId::DisplaySync => DisplaySync::from_settings(s, d).label().to_owned(),
        SettingId::Audio => match s.audio {
            AudioChannels::Surround51 => "5.1 Surround".into(),
            AudioChannels::Surround71 | AudioChannels::Surround714 => "7.1 Surround".into(),
            _ => "Stereo".into(),
        },
        SettingId::PcSpeakers => if s.play_audio_on_host { "On" } else { "Muted" }.into(),
        SettingId::StreamStats => if s.overlay { "Shown" } else { "Hidden" }.into(),
        SettingId::Deadzone => format!("{}%", s.deadzone.clamp(0, 30)),
        SettingId::Vibration => if !s.disable_rumble { "On" } else { "Off" }.into(),
        SettingId::UiSounds => if s.ui_sounds { "On" } else { "Off" }.into(),
    }
}

pub fn setting_help(id: SettingId, s: &Settings, d: &XjarDisplayInfo) -> String {
    match id {
        SettingId::Preset => format!(
            "Simple starting points for {}. Adjusting resolution, frame rate, or bitrate switches this to Custom.",
            console_name(d.console_kind)
        ),
        SettingId::Resolution => {
            "Choose how sharp your game stream should be. Auto matches your TV resolution.".into()
        }
        SettingId::FrameRate => {
            if !d.supports_120hz {
                "Target smoothness for your stream. Your TV currently reports 60 Hz.".into()
            } else {
                "Higher frame rates feel smoother and more responsive.".into()
            }
        }
        SettingId::Bitrate => {
            "How much network bandwidth to use. Auto picks a great rate for home networks; lower it if video stutters.".into()
        }
        SettingId::Hdr => {
            if d.supports_hdr {
                "Turns on HDR when a game outputs HDR. Standard SDR games stay in SDR automatically.".into()
            } else {
                "Your TV did not report HDR support, so games will stay in standard SDR.".into()
            }
        }
        SettingId::DisplaySync => match DisplaySync::from_settings(s, d) {
            DisplaySync::Vrr => {
                "Lowest delay. Shows each frame as soon as it arrives. Keep VRR on in Xbox display settings for smooth motion.".into()
            }
            DisplaySync::Vsync120 => {
                "No screen tearing. Refreshes your TV twice as fast so frames appear sooner.".into()
            }
            DisplaySync::Vsync => {
                "No screen tearing. Waits cleanly for each TV refresh.".into()
            }
        },
        SettingId::Audio => {
            "Choose stereo or surround sound. Surround automatically switches to stereo if your TV only supports stereo.".into()
        }
        SettingId::PcSpeakers => {
            "Muted plays sound only on your Xbox. If games stream without sound, try On: the PC keeps its own speakers and streams what they play.".into()
        }
        SettingId::StreamStats => {
            "Shows a small live bar with frame rate, delay, and bitrate while playing.".into()
        }
        SettingId::Deadzone => {
            "Ignores tiny stick drift near the center. Raise it if your camera moves on its own.".into()
        }
        SettingId::Vibration => {
            "Lets games rumble your controller and triggers.".into()
        }
        SettingId::UiSounds => {
            "Plays gentle clicks as you move through menus.".into()
        }
    }
}

pub fn cycle_setting(s: &mut Settings, id: SettingId, dir: i32, d: &XjarDisplayInfo) -> bool {
    let step = if dir < 0 { -1isize } else { 1isize };
    match id {
        SettingId::Preset => {
            let presets = [Preset::Standard, Preset::Balanced, Preset::Best];
            let cur = current_preset(s, d);
            let cur_i = match cur {
                Preset::Standard => 0isize,
                Preset::Balanced => 1,
                Preset::Best => 2,
                Preset::Custom => if step > 0 { -1 } else { 3 },
            };
            let next = presets[(cur_i + step).rem_euclid(3) as usize];
            let (w, h, fps, br) = preset_values(next, d);
            s.width = w;
            s.height = h;
            s.fps = fps;
            s.bitrate_kbps = br;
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
            let rates: [u32; 3] = [0, 60, 120];
            let cur = rates.iter().position(|&f| f == s.fps).unwrap_or(0) as isize;
            s.fps = rates[(cur + step).rem_euclid(rates.len() as isize) as usize];
            true
        }
        SettingId::Bitrate => {
            // Cycle: 0 (Auto) -> 20..=150 Mb/s in clean 10 Mb/s steps.
            let mbps = s.bitrate_kbps / 1000;
            let next_mbps = if mbps == 0 {
                if step > 0 { 20 } else { 150 }
            } else if step > 0 {
                if mbps >= 150 { 0 } else { ((mbps / 10) + 1) * 10 }
            } else if mbps <= 20 {
                0
            } else {
                ((mbps.saturating_sub(1)) / 10) * 10
            };
            s.bitrate_kbps = next_mbps * 1000;
            true
        }
        SettingId::Hdr => {
            s.hdr = !s.hdr;
            true
        }
        SettingId::DisplaySync => {
            let cur = DisplaySync::from_settings(s, d);
            let next = cur.cycle(dir, d);
            next.apply_to(s);
            next != cur
        }
        SettingId::Audio => {
            let list = [
                AudioChannels::Stereo,
                AudioChannels::Surround51,
                AudioChannels::Surround71,
            ];
            let cur = match s.audio {
                AudioChannels::Surround51 => 1isize,
                AudioChannels::Surround71 | AudioChannels::Surround714 => 2,
                _ => 0,
            };
            s.audio = list[(cur + step).rem_euclid(list.len() as isize) as usize];
            true
        }
        SettingId::PcSpeakers => {
            s.play_audio_on_host = !s.play_audio_on_host;
            true
        }
        SettingId::StreamStats => {
            s.overlay = !s.overlay;
            true
        }
        SettingId::Deadzone => {
            let next = (s.deadzone as i32 + step as i32 * 2).clamp(0, 30) as u32;
            let changed = next != s.deadzone;
            s.deadzone = next;
            changed
        }
        SettingId::Vibration => {
            s.disable_rumble = !s.disable_rumble;
            true
        }
        SettingId::UiSounds => {
            s.ui_sounds = !s.ui_sounds;
            true
        }
    }
}
