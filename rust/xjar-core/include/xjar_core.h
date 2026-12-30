// SPDX-License-Identifier: GPL-3.0-only
// C ABI boundary between the Xbox C++/WinRT shell and the Rust xjar-core staticlib.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct XjarEngine XjarEngine;

// Video codec identifiers passed to video_setup.
enum XjarVideoCodec {
    XJAR_CODEC_H264 = 1,
    XJAR_CODEC_HEVC = 2,
    XJAR_CODEC_AV1 = 3,
};

// Console hardware class detected via GetGamingDeviceModelInformation.
enum XjarConsoleKind {
    XJAR_CONSOLE_UNKNOWN = 0,
    XJAR_CONSOLE_XBOX_ONE = 1,
    XJAR_CONSOLE_SERIES_S = 2,
    XJAR_CONSOLE_SERIES_X = 3,
};

// Navigation keys injected from Xbox gamepad/remote into egui Launcher.
enum XjarNavKey {
    XJAR_NAV_UP = 1,
    XJAR_NAV_DOWN = 2,
    XJAR_NAV_LEFT = 3,
    XJAR_NAV_RIGHT = 4,
    XJAR_NAV_CONFIRM = 5,   // A / Enter
    XJAR_NAV_BACK = 6,      // B / Escape
    XJAR_NAV_X = 7,         // Secondary action / Search
    XJAR_NAV_Y = 8,         // Context / Options
    XJAR_NAV_LB = 9,        // Previous tab / section
    XJAR_NAV_RB = 10,       // Next tab / section
    XJAR_NAV_MENU = 11,     // Start / Settings
    XJAR_NAV_VIEW = 12,     // Back / Info
    XJAR_NAV_BACKSPACE = 13,
    XJAR_NAV_DELETE = 14,
};

// UI sound cues matching xbox/Assets/Sounds/*.wav.
enum XjarUiSound {
    XJAR_SOUND_NONE = 0,
    XJAR_SOUND_FOCUS_MOVE = 1,
    XJAR_SOUND_TAB_SWITCH = 2,
    XJAR_SOUND_SELECT = 3,
    XJAR_SOUND_BACK = 4,
    XJAR_SOUND_TOGGLE = 5,
    XJAR_SOUND_QUICK_MENU = 6,
    XJAR_SOUND_LAUNCH_GAME = 7,
    XJAR_SOUND_ERROR_SOFT = 8,
};

// Xbox display & console capability snapshot supplied by the C++/WinRT shell.
typedef struct XjarDisplayInfo {
    uint32_t width;
    uint32_t height;
    uint32_t refresh_hz;
    bool supports_4k;
    bool supports_120hz;
    bool supports_4k120;
    bool supports_hdr;
    bool hdr_active;
    bool supports_vrr;
    bool supports_av1;
    uint32_t console_kind; // enum XjarConsoleKind
} XjarDisplayInfo;

// Opus multistream configuration passed to audio_init.
typedef struct XjarAudioConfig {
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t streams;
    uint32_t coupled_streams;
    uint32_t samples_per_frame;
    uint8_t channel_mapping[8];
} XjarAudioConfig;

// Platform callbacks implemented by the Xbox C++/WinRT shell.
typedef struct XjarCallbacks {
    void *user;

    void (*log)(void *user, uint32_t level, const char *msg_utf8);

    // Video decode lifecycle (called from nightjar-core's video decode thread).
    bool (*video_setup)(void *user, uint32_t codec, uint32_t width, uint32_t height, uint32_t fps, bool hdr10);
    // Returns true if frame decoded cleanly, false to request IDR recovery.
    bool (*video_submit)(void *user, const uint8_t *data, size_t len, bool is_idr, uint64_t pts_us);
    void (*video_stop)(void *user);

    // Audio decode/playout lifecycle (called from nightjar-core's audio thread).
    bool (*audio_init)(void *user, const XjarAudioConfig *config);
    // data == NULL signals packet loss concealment (PLC).
    void (*audio_play)(void *user, const uint8_t *opus_data, size_t len);
    void (*audio_stop)(void *user);

    // Controller vibration: the full state of all four motors (called from control thread).
    void (*rumble)(void *user, uint16_t controller_index, uint16_t low_freq, uint16_t high_freq,
                   uint16_t left_trigger, uint16_t right_trigger);

    // Request HDMI / swapchain mode match (called on UI tick or stream start/end).
    void (*request_display_mode)(void *user, uint32_t width, uint32_t height, uint32_t fps, bool hdr, bool vrr);

    // Native Xbox on-screen keyboard (CoreTextEditContext / InputPane).
    void (*osk_show)(void *user, const char *initial_utf8, float x, float y, float w, float h);
    void (*osk_hide)(void *user);

    // UI sound cue (enum XjarUiSound).
    void (*ui_sound)(void *user, uint32_t cue);
} XjarCallbacks;

// One egui vertex matching D3D11 input layout: float2 pos, float2 uv, unorm4 color.
typedef struct XjarVertex {
    float pos_x;
    float pos_y;
    float uv_x;
    float uv_y;
    uint8_t r;
    uint8_t g;
    uint8_t b;
    uint8_t a;
} XjarVertex;

// Full or partial RGBA8 texture upload requested by egui::TexturesDelta.
typedef struct XjarTextureDelta {
    uint64_t id;
    uint32_t width;
    uint32_t height;
    uint32_t pos_x;
    uint32_t pos_y;
    bool is_partial;
    const uint8_t *rgba_data;
    size_t rgba_len;
} XjarTextureDelta;

// One clipped triangle mesh draw call from egui.
typedef struct XjarMesh {
    uint64_t texture_id;
    float clip_min_x;
    float clip_min_y;
    float clip_max_x;
    float clip_max_y;
    const XjarVertex *vertices;
    uint32_t vertex_count;
    const uint32_t *indices;
    uint32_t index_count;
} XjarMesh;

// Output of xjar_tick(). All pointers stay valid until the next xjar_tick() or xjar_destroy().
typedef struct XjarFrame {
    const XjarTextureDelta *textures_set;
    size_t textures_set_count;
    const uint64_t *textures_free;
    size_t textures_free_count;
    const XjarMesh *meshes;
    size_t mesh_count;
    float clear_rgba[4];
    bool streaming;
    bool streaming_input;
    bool hdr_requested;
    bool vrr_requested;
    bool fast_refresh_requested;
    bool interactive_overlay;
    bool overlay_dirty;
    uint32_t deadzone_pct;
    bool vibration_enabled;
    uint32_t repaint_after_ms;
} XjarFrame;

// Lifecycle
XjarEngine *xjar_create(const char *config_dir_utf8, const XjarDisplayInfo *display, const XjarCallbacks *callbacks);
void xjar_destroy(XjarEngine *engine);

// Display & lifecycle updates
void xjar_set_display(XjarEngine *engine, const XjarDisplayInfo *display);
void xjar_set_clock(XjarEngine *engine, const char *clock_utf8);
void xjar_suspend(XjarEngine *engine);
void xjar_resume(XjarEngine *engine);

// UI navigation & OSK events (called on UI thread)
void xjar_push_nav_key(XjarEngine *engine, uint32_t nav_key, bool pressed, bool repeat);
void xjar_push_text(XjarEngine *engine, const char *text_utf8);
void xjar_set_osk_text(XjarEngine *engine, const char *full_text_utf8);
void xjar_osk_closed(XjarEngine *engine, bool submitted);
void xjar_toggle_control_center(XjarEngine *engine);
void xjar_trigger_alt_tab(XjarEngine *engine);
void xjar_set_chord_hold_progress(XjarEngine *engine, float progress);

// Real-time streaming input (thread-safe: may be called from the 250 Hz WGI gamepad thread)
void xjar_push_gamepad(XjarEngine *engine, uint8_t slot, uint16_t active_mask, uint32_t buttons,
                       uint8_t left_trigger, uint8_t right_trigger,
                       int16_t lx, int16_t ly, int16_t rx, int16_t ry);
void xjar_push_key(XjarEngine *engine, uint16_t vk, bool pressed, uint8_t modifiers);
void xjar_push_mouse_move(XjarEngine *engine, int16_t dx, int16_t dy);
void xjar_push_mouse_button(XjarEngine *engine, uint8_t button, bool pressed);
void xjar_push_mouse_scroll(XjarEngine *engine, int16_t delta);

// Stream presentation feedback from Xbox renderer
void xjar_note_frame_presented(XjarEngine *engine, uint32_t render_us, bool hdr_active, bool tearing_active);

// Playout state of the running stream, about once a second (UI thread). `audible_packets` counts
// the decoded packets that were not digital silence.
void xjar_note_audio(XjarEngine *engine, uint64_t decoded_packets, uint64_t audible_packets, bool playing);

// Frame step (UI thread): runs XJAR TV UI / stream overlay and fills out_frame.
bool xjar_tick(XjarEngine *engine, uint32_t screen_width, uint32_t screen_height,
               float pixels_per_point, double now_secs, XjarFrame *out_frame);

// Fast queries (thread-safe)
bool xjar_is_streaming(const XjarEngine *engine);
bool xjar_wants_game_input(const XjarEngine *engine);

#ifdef __cplusplus
}
#endif
