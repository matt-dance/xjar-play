// SPDX-License-Identifier: GPL-3.0-only
//! Direct 1920x1080 egui painter renderer mirroring XNOW Play's layout, motion, and typography.

use egui::{Align2, Color32, Painter, Pos2, Rect, pos2, vec2};
use nightjar_desktop_config::config::Settings;

use super::grid;
use super::settings::{
    SettingId, console_name, hdmi_output_text, picture_summary, setting_help, setting_value,
};
use super::state::{
    ConsoleTab, GameItem, HostAppsState, HostView, Modal, QuickMenuRow, ScreenOverlay,
    StreamOverlaySnapshot, UiMotion,
};
use super::style::{
    ACCENT, ACCENT_SOFT, BLACK, BOTTOM, CARD, CONTENT_W, CONTENT_X, GRID_Y, H, INK, LEFT,
    MESSAGE_X, MUTED, ONLINE, PANEL, PANEL_RADIUS, RESULTS_Y, SHELL, SURFACE, TILE_RADIUS, TOP,
    TRAY, W, WARN, alpha, artwork_uncropped, busy_bar, button, chevron, cover_crop, eased, fill,
    focus_ring, font_body, font_code, font_headline, font_item, font_key, font_label, font_large,
    font_note, font_small, font_strong_small, font_title, glyph, hints, hline, ink_alpha,
    latency_color, lerp_rect, measure, shadow, star, stroke, tab_icon, text_ellipsis, text_single,
    text_wrapped, top_pill, vertical_gradient, vline, xjar_logo_mark, Glyph, Hint,
};
use crate::ffi_types::XjarDisplayInfo;
use crate::stream::DisplaySync;

pub struct UiSnapshot<'a> {
    pub now_secs: f64,
    pub clock_text: &'a str,
    pub tab: ConsoleTab,
    pub hosts: &'a [HostView],
    pub active_pc_filter: Option<&'a str>,
    pub games: &'a [GameItem],
    pub games_loading: bool,
    pub games_error: Option<&'a str>,
    pub selected_game: usize,
    pub selected_pc: usize,
    pub search_text: &'a str,
    pub search_on_results: bool,
    pub keyboard_open: bool,
    pub setting_row: usize,
    pub settings: &'a Settings,
    pub display: &'a XjarDisplayInfo,
    pub modal: &'a Modal,
    pub overlay: &'a ScreenOverlay,
}

fn active_pc_label(snap: &UiSnapshot<'_>) -> (String, Color32) {
    if let Some(uuid) = snap.active_pc_filter {
        if let Some(h) = snap.hosts.iter().find(|h| h.uuid == uuid) {
            let dot = if h.online && h.paired {
                ONLINE
            } else if h.online {
                ACCENT
            } else {
                MUTED
            };
            return (h.name.clone(), dot);
        }
    }
    let online_paired = snap.hosts.iter().filter(|h| h.online && h.paired).count();
    if snap.hosts.is_empty() {
        ("Add PC".into(), MUTED)
    } else if snap.hosts.len() == 1 {
        let h = &snap.hosts[0];
        let dot = if h.online && h.paired {
            ONLINE
        } else if h.online {
            ACCENT
        } else {
            MUTED
        };
        (h.name.clone(), dot)
    } else if online_paired > 0 {
        (format!("All PCs ({online_paired})"), ONLINE)
    } else {
        ("All PCs".into(), MUTED)
    }
}

fn first_letter(title: &str) -> &str {
    let ch = title.chars().next();
    match ch {
        Some(c) if c.is_ascii() => &title[..1],
        _ => "",
    }
}

pub fn draw_shell(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    motion.step_time(snap.now_secs);

    let modal_open = !matches!(snap.modal, Modal::None);
    if modal_open && !motion.last_modal_open {
        motion.opened_at = snap.now_secs;
        motion.dialog_focus_rect = None;
    }
    if !modal_open && motion.last_modal_open {
        motion.dialog_focus_rect = None;
    }
    motion.last_modal_open = modal_open;

    if snap.tab != motion.last_tab {
        motion.tab_at = snap.now_secs;
        motion.last_tab = snap.tab;
        motion.focus_rect = None;
        motion.scroll_y = -1.0;
        motion.last_selected = usize::MAX;
    }

    let place = format!(
        "{}-{}-{}-{}-{}",
        snap.tab as usize,
        if snap.tab == ConsoleTab::Search && !snap.search_on_results { "k" } else { "" },
        if snap.games_loading { "l" } else { "" },
        snap.active_pc_filter.unwrap_or("*"),
        snap.search_text
    );
    if place != motion.last_place {
        motion.last_place = place;
        motion.focus_rect = None;
        motion.scroll_y = -1.0;
        motion.last_selected = usize::MAX;
    }

    if !snap.games_loading {
        motion.loading_since = 0.0;
    } else if motion.loading_since == 0.0 {
        motion.loading_since = snap.now_secs;
    }

    // 1. Dynamic cross-fading game artwork backdrop + Nocturne vertical gradient scrim.
    draw_backdrop(p, snap, motion);

    // Full-screen Connecting or Error screens match XNOW Play's clean left-aligned layout.
    match snap.overlay {
        ScreenOverlay::Connecting {
            app_name,
            host_name,
            stage,
        } => {
            draw_connecting(p, app_name, host_name, stage, snap.now_secs);
            return;
        }
        ScreenOverlay::Error {
            title,
            body,
            can_retry,
            focus,
        } => {
            draw_error_screen(p, title, body, *can_retry, *focus, snap.now_secs);
            return;
        }
        ScreenOverlay::None => {}
    }

    // 2. Centered Top Bar (XJAR emblem + PC chip | LB Tabs RB | status + clock).
    draw_top_bar(p, snap, motion);

    // 3. Main tab content.
    match snap.tab {
        ConsoleTab::Favorites | ConsoleTab::Games => draw_catalog(p, snap, motion),
        ConsoleTab::Pcs => draw_pcs(p, snap, motion),
        ConsoleTab::Search => draw_search(p, snap, motion),
        ConsoleTab::Settings => draw_settings(p, snap, motion),
    }

    // 4. Bottom Xbox glyph action footer bar.
    draw_footer(p, snap);

    // 5. Centered modals on top.
    match snap.modal {
        Modal::None => {}
        Modal::GameDetails {
            host_uuid,
            app_id,
            focus,
        } => draw_game_details_modal(p, snap, motion, host_uuid, *app_id, *focus),
        Modal::PcActions { host_uuid, focus } => {
            draw_pc_actions_modal(p, snap, motion, host_uuid, *focus)
        }
        Modal::AddPc { text, error, focus } => {
            draw_add_pc_modal(p, snap, motion, text, error.as_deref(), *focus)
        }
        Modal::PairingPin {
            host_name,
            pin,
            error,
            ..
        } => draw_pairing_modal(p, host_name, pin, error.as_deref(), snap.now_secs),
        Modal::ConfirmReplace {
            app_name,
            running_name,
            focus,
        } => draw_confirm_replace_modal(p, snap, motion, app_name, running_name, *focus),
        Modal::PcFilter { focus } => draw_pc_filter_modal(p, snap, motion, *focus),
    }
}

fn draw_backdrop(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    let full = Rect::from_min_size(Pos2::ZERO, vec2(W, H));
    let searching = snap.tab == ConsoleTab::Search && !snap.search_on_results;
    if matches!(snap.tab, ConsoleTab::Favorites | ConsoleTab::Games | ConsoleTab::Search)
        && !searching
        && let Some(game) = snap.games.get(snap.selected_game)
        && let Some(tex) = &game.cover
    {
        let key = (game.host_uuid.clone(), game.app_id);
        if motion.backdrop_key.as_ref() != Some(&key) {
            motion.backdrop_prev = motion.backdrop_cur.take();
            motion.backdrop_cur = Some(tex.clone());
            motion.backdrop_key = Some(key);
            motion.backdrop_at = snap.now_secs;
        }
    }

    let t = eased(snap.now_secs, motion.backdrop_at, 0.30);
    if t >= 1.0 {
        motion.backdrop_prev = None;
    }

    p.rect_filled(full, 0.0, SHELL);
    if let Some(prev) = &motion.backdrop_prev {
        cover_crop(p, prev, full, 1.0);
    }
    if let Some(cur) = &motion.backdrop_cur {
        cover_crop(p, cur, full, t);
    } else if motion.backdrop_prev.is_some() {
        p.rect_filled(full, 0.0, alpha(SHELL, t));
    }

    let is_message = !matches!(snap.overlay, ScreenOverlay::None);
    if is_message {
        vertical_gradient(p, full, alpha(SHELL, 0.70), alpha(SHELL, 0.94));
    } else {
        vertical_gradient(p, full, alpha(SHELL, 0.74), alpha(SHELL, 0.97));
    }
}

fn draw_top_bar(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    let y = 80.0;
    let tab_gap = 24.0;
    let mut widths = [0.0f32; 5];
    let mut total_w = 0.0;
    for (i, tab) in ConsoleTab::ALL.iter().enumerate() {
        let on = *tab == snap.tab;
        let f = if on { font_strong_small() } else { font_small() };
        widths[i] = measure(p, tab.label(), &f) + 44.0;
        total_w += widths[i] + if i > 0 { tab_gap } else { 0.0 };
    }
    let first = (W - total_w) * 0.5;
    glyph(p, Glyph::Lb, first - 66.0, y);
    glyph(p, Glyph::Rb, first + total_w + 16.0, y);

    let mut xs = [0.0f32; 5];
    let mut cur_x = first;
    let mut target_x = first;
    let mut target_w = widths[0];
    for (i, tab) in ConsoleTab::ALL.iter().enumerate() {
        xs[i] = cur_x;
        if *tab == snap.tab {
            target_x = cur_x;
            target_w = widths[i];
        }
        cur_x += widths[i] + tab_gap;
    }

    match motion.tab_line_x {
        None => {
            motion.tab_line_x = Some(target_x);
            motion.tab_line_w = target_w;
        }
        Some(ref mut lx) => {
            *lx += (target_x - *lx) * motion.fast_ease;
            if (target_x - *lx).abs() < 0.4 {
                *lx = target_x;
            }
            motion.tab_line_w += (target_w - motion.tab_line_w) * motion.fast_ease;
            if (target_w - motion.tab_line_w).abs() < 0.4 {
                motion.tab_line_w = target_w;
            }
        }
    }
    let lx = motion.tab_line_x.unwrap_or(target_x);
    fill(
        p,
        Rect::from_min_size(pos2(lx - 10.0, y - 22.0), vec2(motion.tab_line_w + 20.0, 44.0)),
        10.0,
        ink_alpha(0.08),
    );
    fill(
        p,
        Rect::from_min_size(pos2(lx, y + 26.0), vec2(motion.tab_line_w, 4.5)),
        2.25,
        ACCENT,
    );

    for (i, tab) in ConsoleTab::ALL.iter().enumerate() {
        let on = *tab == snap.tab;
        let f = if on { font_strong_small() } else { font_small() };
        let col = if on { INK } else { MUTED };
        let x = xs[i];
        let w = widths[i];
        tab_icon(p, *tab, x + 14.0, y, if on { ACCENT } else { col });
        text_single(
            p,
            tab.label(),
            Rect::from_min_size(pos2(x + 36.0, y - 20.0), vec2(w - 32.0, 40.0)),
            f,
            col,
            Align2::LEFT_CENTER,
        );
    }

    // Left: XJAR geometric emblem + active PC selector pill (View button opens switcher).
    let mut left_x = CONTENT_X;
    xjar_logo_mark(p, pos2(left_x + 16.0, y), 32.0);
    left_x += 40.0;
    let brand_w = measure(p, "XJAR", &font_title());
    text_single(
        p,
        "XJAR",
        Rect::from_min_size(pos2(left_x, y - 20.0), vec2(brand_w + 4.0, 40.0)),
        font_title(),
        INK,
        Align2::LEFT_CENTER,
    );
    left_x += brand_w + 18.0;

    let (pc_name, pc_dot) = active_pc_label(snap);
    let max_pc_w = (first - 92.0 - left_x).max(90.0);
    let pc_text_w = measure(p, &pc_name, &font_key()).min(max_pc_w - 68.0).max(20.0);
    let pill_w = (pc_text_w + 68.0).min(max_pc_w);
    let pill = Rect::from_min_size(pos2(left_x, y - 19.0), vec2(pill_w, 38.0));
    fill(p, pill, 9.0, ink_alpha(0.08));
    stroke(p, pill, 9.0, 1.25, ink_alpha(0.14));
    glyph(p, Glyph::View, pill.left() + 4.0, y);
    p.circle_filled(pos2(pill.left() + 46.0, y), 4.5, pc_dot);
    text_ellipsis(
        p,
        &pc_name,
        Rect::from_min_size(pos2(pill.left() + 56.0, y - 19.0), vec2((pill_w - 64.0).max(10.0), 38.0)),
        font_key(),
        INK,
        Align2::LEFT_CENTER,
    );

    // Right: host status dot + divider + live console clock.
    let right_end = CONTENT_X + CONTENT_W;
    let clock_w = if snap.clock_text.is_empty() {
        0.0
    } else {
        measure(p, snap.clock_text, &font_item()).min(180.0) + 4.0
    };
    let clock_x = right_end - clock_w;
    if !snap.clock_text.is_empty() {
        text_single(
            p,
            snap.clock_text,
            Rect::from_min_size(pos2(clock_x, y - 20.0), vec2(clock_w, 40.0)),
            font_item(),
            INK,
            Align2::RIGHT_CENTER,
        );
    }

    let status_end = if clock_w > 0.0 {
        vline(p, clock_x - 20.0, y - 13.0, y + 13.0, 2.0, ink_alpha(0.22));
        clock_x - 38.0
    } else {
        right_end
    };
    let online_count = snap.hosts.iter().filter(|h| h.online && h.paired).count();
    let status_text = if online_count > 0 {
        format!("{online_count} PC{} ready", if online_count == 1 { "" } else { "s" })
    } else if !snap.hosts.is_empty() {
        "Offline".to_owned()
    } else {
        "No PCs".to_owned()
    };
    let dot_col = if online_count > 0 { ONLINE } else { MUTED };
    let sw = measure(p, &status_text, &font_strong_small()) + 4.0;
    let max_status_x = first + total_w + 80.0;
    if status_end - sw - 16.0 > max_status_x {
        p.circle_filled(pos2(status_end - sw - 12.0, y), 4.5, dot_col);
        text_single(
            p,
            &status_text,
            Rect::from_min_size(pos2(status_end - sw, y - 20.0), vec2(sw, 40.0)),
            font_strong_small(),
            if online_count > 0 { INK } else { MUTED },
            Align2::RIGHT_CENTER,
        );
    }
}

fn draw_footer(p: &Painter, snap: &UiSnapshot<'_>) {
    let y = 990.0;
    hline(p, CONTENT_X, CONTENT_X + CONTENT_W, 954.0, 1.5, ink_alpha(0.15));

    let mut items: Vec<Hint<'_>> = Vec::new();
    match snap.tab {
        ConsoleTab::Settings => {
            items.push(Hint { glyphs: &[Glyph::A], label: "Change" });
            items.push(Hint { glyphs: &[Glyph::B], label: "Back" });
        }
        ConsoleTab::Pcs => {
            items.push(Hint { glyphs: &[Glyph::A], label: "Select" });
            items.push(Hint { glyphs: &[Glyph::X], label: "Add PC" });
            items.push(Hint { glyphs: &[Glyph::Y], label: "Refresh" });
            items.push(Hint { glyphs: &[Glyph::Menu], label: "Settings" });
        }
        ConsoleTab::Search if !snap.search_on_results => {
            items.push(Hint { glyphs: &[Glyph::A], label: "Type" });
            items.push(Hint { glyphs: &[Glyph::Y], label: "Browse results" });
            items.push(Hint { glyphs: &[Glyph::X], label: "Clear" });
            items.push(Hint { glyphs: &[Glyph::B], label: "Back" });
        }
        ConsoleTab::Favorites | ConsoleTab::Games | ConsoleTab::Search => {
            if !snap.games.is_empty() && !snap.games_loading {
                let fav = snap.games.get(snap.selected_game).is_some_and(|g| g.favorite);
                items.push(Hint { glyphs: &[Glyph::A], label: "Select" });
                items.push(Hint {
                    glyphs: &[Glyph::X],
                    label: if fav { "Unfavorite" } else { "Favorite" },
                });
                items.push(Hint {
                    glyphs: &[Glyph::Y],
                    label: if snap.tab == ConsoleTab::Search { "Edit search" } else { "Search" },
                });
            } else if !snap.games_loading {
                items.push(Hint { glyphs: &[Glyph::A], label: "Open" });
                items.push(Hint { glyphs: &[Glyph::Y], label: "Refresh" });
            }
            items.push(Hint { glyphs: &[Glyph::Menu], label: "Settings" });
        }
    }
    hints(p, &items, CONTENT_X, y, Align2::LEFT_CENTER);

    let summary = picture_summary(snap.settings, snap.display);
    text_single(
        p,
        &summary,
        Rect::from_min_size(pos2(CONTENT_X + CONTENT_W - 420.0, y - 20.0), vec2(420.0, 40.0)),
        font_small(),
        MUTED,
        Align2::RIGHT_CENTER,
    );
}

fn draw_catalog(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    let favs = snap.tab == ConsoleTab::Favorites;
    let featured = !favs;
    if snap.games_loading && snap.games.is_empty() {
        draw_skeleton(p, GRID_Y, 2, featured, false, snap.now_secs, motion.loading_since);
        return;
    }
    if let Some(err) = snap.games_error
        && snap.games.is_empty()
    {
        draw_notice(
            p,
            "Could not load games",
            err,
            &[Hint { glyphs: &[Glyph::A], label: "Try again" }],
            410.0,
        );
        return;
    }
    if !snap.games.is_empty() {
        draw_game_grid(p, snap, motion, featured, GRID_Y, matches!(snap.modal, Modal::None), false);
        return;
    }
    if favs {
        draw_notice(
            p,
            "No favorites yet",
            "Press X on any game in Games or Search to pin it here for instant access.",
            &[Hint { glyphs: &[Glyph::A], label: "Browse Games" }],
            400.0,
        );
    } else if snap.hosts.is_empty() {
        draw_notice(
            p,
            "No gaming PCs yet",
            "Add your Sunshine, Apollo, or Rubylight PC to start streaming to Xbox.",
            &[Hint { glyphs: &[Glyph::A], label: "Open PCs" }],
            400.0,
        );
    } else if snap.hosts.iter().all(|h| !h.paired) {
        draw_notice(
            p,
            "Pair a PC to see your games",
            "Open the PCs tab and enter the 4-digit PIN on your PC.",
            &[Hint { glyphs: &[Glyph::A], label: "Open PCs" }],
            400.0,
        );
    } else if snap.hosts.iter().all(|h| !h.online) {
        draw_notice(
            p,
            "Your PC is offline",
            "Wake your PC from the PCs tab or make sure Sunshine / Apollo / Rubylight is running.",
            &[Hint { glyphs: &[Glyph::A], label: "Open PCs" }],
            400.0,
        );
    } else {
        draw_notice(
            p,
            "No games found",
            "Your PC did not return any apps yet. Press Y to refresh.",
            &[Hint { glyphs: &[Glyph::Y], label: "Refresh" }],
            410.0,
        );
    }
}

fn draw_search(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    let field = Rect::from_min_size(pos2(CONTENT_X, 132.0), vec2(CONTENT_W, 58.0));
    let bar_focused = !snap.search_on_results && matches!(snap.modal, Modal::None);
    fill(p, field, PANEL_RADIUS, alpha(PANEL, 0.92));
    stroke(
        p,
        field,
        PANEL_RADIUS,
        2.0,
        if bar_focused { alpha(ACCENT, 0.65) } else { ink_alpha(0.14) },
    );
    if bar_focused {
        let (r, _) = lerp_rect(&mut motion.focus_rect, field, motion.fast_ease);
        focus_ring(p, r, PANEL_RADIUS, snap.now_secs);
    }
    tab_icon(
        p,
        ConsoleTab::Search,
        field.left() + 30.0,
        field.center().y,
        if bar_focused { ACCENT } else { MUTED },
    );
    let right_tag = if snap.keyboard_open {
        "Xbox keyboard active"
    } else if bar_focused {
        "Press A to type with Xbox keyboard"
    } else {
        "Press Y to edit search"
    };
    let tag_w = measure(p, right_tag, &font_small()) + 28.0;
    let text_x = field.left() + 58.0;
    let text_w = (field.width() - tag_w - 84.0).max(40.0);
    if snap.search_text.is_empty() {
        text_single(
            p,
            "Search your PC games...",
            Rect::from_min_size(pos2(text_x, field.min.y), vec2(text_w, field.height() - 2.0)),
            font_label(),
            MUTED,
            Align2::LEFT_CENTER,
        );
    } else {
        text_ellipsis(
            p,
            snap.search_text,
            Rect::from_min_size(pos2(text_x, field.min.y), vec2(text_w, field.height() - 2.0)),
            font_item(),
            INK,
            Align2::LEFT_CENTER,
        );
    }
    if (bar_focused || snap.keyboard_open) && ((snap.now_secs / 0.53) as u64).is_multiple_of(2) {
        let caret_dx = if snap.search_text.is_empty() {
            0.0
        } else {
            measure(p, snap.search_text, &font_item()).min(text_w - 6.0) + 4.0
        };
        fill(
            p,
            Rect::from_min_size(pos2(text_x + caret_dx, field.min.y + 14.0), vec2(3.0, 30.0)),
            1.5,
            ACCENT,
        );
    }
    text_single(
        p,
        right_tag,
        Rect::from_min_size(pos2(field.right() - tag_w - 18.0, field.min.y), vec2(tag_w, field.height() - 2.0)),
        font_small(),
        if snap.keyboard_open { ACCENT } else { MUTED },
        Align2::RIGHT_CENTER,
    );

    if snap.games_loading && snap.games.is_empty() {
        draw_skeleton(p, RESULTS_Y, 2, false, true, snap.now_secs, motion.loading_since);
    } else if !snap.games.is_empty() {
        draw_game_grid(
            p,
            snap,
            motion,
            false,
            RESULTS_Y,
            snap.search_on_results && matches!(snap.modal, Modal::None),
            true,
        );
    } else if !snap.search_text.is_empty() {
        draw_notice(
            p,
            &format!("Nothing found for \"{}\"", snap.search_text),
            "Check the spelling, or press A to try a shorter name.",
            &[Hint { glyphs: &[Glyph::A], label: "Edit search" }],
            460.0,
        );
    } else {
        draw_notice(
            p,
            "Find any game across your PCs",
            "Press A to open the Xbox keyboard. Press X on any result to pin it to Favorites.",
            &[Hint { glyphs: &[Glyph::A], label: "Open Xbox keyboard" }],
            440.0,
        );
    }
}

fn draw_game_grid(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    featured: bool,
    y: f32,
    focused_grid: bool,
    compact: bool,
) {
    let count = snap.games.len();
    if count == 0 {
        return;
    }
    let m = grid::metrics(compact);
    let at = snap.selected_game.min(count - 1);
    let target_scroll = if focused_grid {
        (grid::first_row(at, featured) as f32) * m.row_pitch
    } else {
        0.0
    };
    if motion.scroll_y < 0.0 {
        motion.scroll_y = target_scroll;
    } else {
        motion.scroll_y += (target_scroll - motion.scroll_y) * motion.ease;
        if (target_scroll - motion.scroll_y).abs() < 0.4 {
            motion.scroll_y = target_scroll;
        }
    }
    if focused_grid {
        if at != motion.last_selected {
            motion.last_selected = at;
            motion.tile_lift = 0.0;
        }
        motion.tile_lift += (1.0 - motion.tile_lift) * motion.fast_ease;
        if 1.0 - motion.tile_lift < 0.01 {
            motion.tile_lift = 1.0;
        }
    }

    let shown = (if focused_grid { grid::VISIBLE_ROWS } else { 1 } as f32) * m.row_pitch;
    let view = Rect::from_min_size(pos2(TRAY.min.x + 2.0, y - 14.0), vec2(TRAY.width() - 4.0, shown + 12.0));
    let cp = p.with_clip_rect(view);

    let rows = grid::total_rows(count, featured);
    let first = (motion.scroll_y / m.row_pitch).floor().max(0.0) as usize;
    let mut focused_box: Option<Rect> = None;

    for r in first..rows.min(first + 3) {
        if y + (r as f32) * m.row_pitch - motion.scroll_y > view.bottom() {
            break;
        }
        let start = grid::row_start(r, featured);
        let len = grid::row_length(r, count, featured);
        for i in start..(start + len) {
            let mut b = grid::tile_rect(i, featured, y, compact);
            b = b.translate(vec2(0.0, -motion.scroll_y));
            if focused_grid && i == at {
                focused_box = Some(b);
            } else {
                draw_tile(&cp, &snap.games[i], b, m.tile_w, m.cover_h, false, 0.0);
            }
        }
    }

    if let Some(fb) = focused_box {
        draw_tile(&cp, &snap.games[at], fb, m.tile_w, m.cover_h, true, motion.tile_lift);
        let raw_art = grid::art_rect(fb, compact);
        let grow = 3.5 * motion.tile_lift;
        let grow_y = grow * (raw_art.height() / raw_art.width().max(1.0));
        let target_ring = raw_art.expand2(vec2(grow, grow_y));
        // Store unscrolled target so focus smoothly animates across rows.
        let unscrolled = target_ring.translate(vec2(0.0, motion.scroll_y));
        let (ring_unscrolled, _) = lerp_rect(&mut motion.focus_rect, unscrolled, motion.ease);
        let ring = ring_unscrolled.translate(vec2(0.0, -motion.scroll_y));
        focus_ring(&cp, ring, TILE_RADIUS, snap.now_secs);
    }

    if focused_grid && rows > grid::VISIBLE_ROWS {
        let track_h = shown - 16.0;
        let part = track_h * (grid::VISIBLE_ROWS as f32) / (rows as f32);
        let sx = TRAY.right() - 18.0;
        fill(p, Rect::from_min_size(pos2(sx, y), vec2(4.0, track_h)), 2.0, ink_alpha(0.08));
        let thumb_y = y + motion.scroll_y / ((rows as f32) * m.row_pitch) * track_h;
        fill(p, Rect::from_min_size(pos2(sx, thumb_y), vec2(4.0, part)), 2.0, alpha(ACCENT, 0.60));
    }
}

fn draw_tile(
    p: &Painter,
    game: &GameItem,
    b: Rect,
    base_tile_w: f32,
    cover_h: f32,
    focused: bool,
    lift: f32,
) {
    let wide = b.width() > base_tile_w + 1.0;
    let raw_h = if wide { b.width() * 9.0 / 16.0 } else { cover_h };
    let raw_art = Rect::from_min_size(b.min, vec2(b.width(), raw_h));
    let grow = if focused { 3.5 * lift } else { 0.0 };
    let grow_y = grow * (raw_art.height() / raw_art.width().max(1.0));
    let art = raw_art.expand2(vec2(grow, grow_y));

    if focused {
        shadow(p, art, TILE_RADIUS, 12.0, 0.38 * lift);
    } else {
        shadow(p, art, TILE_RADIUS, 6.0, 0.20);
    }

    fill(p, art, TILE_RADIUS, SURFACE);
    if let Some(tex) = &game.cover {
        artwork_uncropped(p, tex, art, TILE_RADIUS, 1.0);
    } else {
        let letter = first_letter(&game.title);
        p.text(art.center(), Align2::CENTER_CENTER, letter, font_code(), ink_alpha(0.18));
    }
    stroke(p, art, TILE_RADIUS, 1.25, ink_alpha(if focused { 0.22 } else { 0.09 }));

    if game.favorite {
        let center = pos2(art.right() - 24.0, art.top() + 24.0);
        p.circle_filled(center, 15.0, alpha(SHELL, 0.84));
        star(p, center.x, center.y, 8.5, ACCENT, true);
    }
    if game.running {
        let badge = Rect::from_min_size(pos2(art.left() + 10.0, art.top() + 10.0), vec2(84.0, 26.0));
        fill(p, badge, 6.0, alpha(ONLINE, 0.92));
        p.text(badge.center(), Align2::CENTER_CENTER, "RUNNING", font_key(), SHELL);
    }

    let cy = raw_art.bottom() + if wide { 12.0 } else { 6.0 } + if focused { grow_y * 0.6 } else { 0.0 };
    let th = if wide { 40.0 } else { 30.0 };
    text_ellipsis(
        p,
        &game.title,
        Rect::from_min_size(pos2(b.left() + 2.0, cy), vec2(b.width() - 4.0, th)),
        if wide { font_title() } else { font_strong_small() },
        if focused { INK } else { ink_alpha(0.92) },
        Align2::LEFT_CENTER,
    );
    if game.running {
        p.circle_filled(pos2(b.left() + 7.0, cy + th + 14.0), 4.0, ONLINE);
        text_ellipsis(
            p,
            &format!("Running on {}", game.host_name),
            Rect::from_min_size(pos2(b.left() + 18.0, cy + th), vec2(b.width() - 20.0, 28.0)),
            font_small(),
            ONLINE,
            Align2::LEFT_CENTER,
        );
    } else {
        text_ellipsis(
            p,
            &game.host_name,
            Rect::from_min_size(pos2(b.left() + 2.0, cy + th), vec2(b.width() - 4.0, 28.0)),
            font_small(),
            MUTED,
            Align2::LEFT_CENTER,
        );
    }
}

fn draw_skeleton(
    p: &Painter,
    y: f32,
    rows: usize,
    featured: bool,
    compact: bool,
    now_secs: f64,
    loading_since: f64,
) {
    if loading_since > 0.0 && now_secs < loading_since + 0.15 {
        return;
    }
    let count = rows * grid::COLUMNS - usize::from(featured);
    let sweep = ((now_secs % 1.6) / 1.6) as f32 * std::f32::consts::TAU;
    for i in 0..count {
        let c = grid::cell_of(i, featured);
        let art = grid::art_rect(grid::tile_rect(i, featured, y, compact), compact);
        let wave = 0.5 + 0.5 * (sweep - (c.col as f32) * 0.55 - (c.row as f32) * 0.45).sin();
        let col = ink_alpha(0.045 + 0.055 * wave * wave);
        fill(p, art, TILE_RADIUS, col);
        stroke(p, art, TILE_RADIUS, 1.0, ink_alpha(0.06));
        fill(p, Rect::from_min_size(pos2(art.left() + 2.0, art.bottom() + 12.0), vec2(art.width() * 0.7, 16.0)), 6.0, col);
        fill(p, Rect::from_min_size(pos2(art.left() + 2.0, art.bottom() + 38.0), vec2(art.width() * 0.4, 14.0)), 6.0, col);
    }
}

fn draw_pcs(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    shadow(p, TRAY, PANEL_RADIUS, 10.0, 0.24);
    fill(p, TRAY, PANEL_RADIUS, alpha(PANEL, 0.90));
    stroke(p, TRAY, PANEL_RADIUS, 1.5, ink_alpha(0.10));

    text_single(
        p,
        "Your gaming PCs",
        Rect::from_min_size(pos2(CONTENT_X, 152.0), vec2(760.0, 48.0)),
        font_headline(),
        INK,
        Align2::LEFT_CENTER,
    );
    text_single(
        p,
        "Sunshine, Apollo, and Rubylight hosts discovered on your network appear automatically.",
        Rect::from_min_size(pos2(CONTENT_X, 204.0), vec2(1200.0, 34.0)),
        font_body(),
        MUTED,
        Align2::LEFT_CENTER,
    );

    let cols = 3usize;
    let gap = 24.0;
    let card_w = (CONTENT_W - gap * ((cols - 1) as f32)) / (cols as f32);
    let card_h = 204.0;
    let start_y = 264.0;
    let total_cards = snap.hosts.len() + 1; // +1 for "+ Add PC"
    let focused_tab = matches!(snap.modal, Modal::None);
    let sel = snap.selected_pc.min(total_cards - 1);

    for idx in 0..total_cards {
        let row = idx / cols;
        let col = idx % cols;
        let rect = Rect::from_min_size(
            pos2(CONTENT_X + (col as f32) * (card_w + gap), start_y + (row as f32) * (card_h + gap)),
            vec2(card_w, card_h),
        );
        if rect.bottom() > TRAY.bottom() - 12.0 {
            break;
        }
        let is_focus = focused_tab && idx == sel;
        if idx < snap.hosts.len() {
            let h = &snap.hosts[idx];
            fill(p, rect, PANEL_RADIUS, if is_focus { SURFACE } else { alpha(CARD, 0.88) });
            if is_focus {
                let (rf, _) = lerp_rect(&mut motion.focus_rect, rect, motion.ease);
                focus_ring(p, rf, PANEL_RADIUS, snap.now_secs);
            } else {
                stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.11));
            }
            let (status_label, status_col) = if h.online && h.paired {
                ("Online · Paired", ONLINE)
            } else if h.online {
                ("Needs pairing", ACCENT)
            } else if h.paired {
                ("Offline · Paired", MUTED)
            } else {
                ("Offline", MUTED)
            };
            p.circle_filled(pos2(rect.left() + 28.0, rect.top() + 34.0), 6.0, status_col);
            text_single(
                p,
                status_label,
                Rect::from_min_size(pos2(rect.left() + 44.0, rect.top() + 18.0), vec2(card_w - 64.0, 32.0)),
                font_strong_small(),
                status_col,
                Align2::LEFT_CENTER,
            );
            text_ellipsis(
                p,
                &h.name,
                Rect::from_min_size(pos2(rect.left() + 24.0, rect.top() + 62.0), vec2(card_w - 48.0, 44.0)),
                font_title(),
                INK,
                Align2::LEFT_CENTER,
            );
            text_ellipsis(
                p,
                &format!("{}:{}", h.address, h.port),
                Rect::from_min_size(pos2(rect.left() + 24.0, rect.top() + 110.0), vec2(card_w - 48.0, 30.0)),
                font_small(),
                MUTED,
                Align2::LEFT_CENTER,
            );
            let sub = match &h.apps {
                HostAppsState::Loaded(apps) if h.running_game_id != 0 => {
                    let g = apps
                        .iter()
                        .find(|a| a.id == h.running_game_id)
                        .map(|a| a.name.as_str())
                        .unwrap_or("Game running");
                    format!("Running: {g}")
                }
                HostAppsState::Loaded(apps) => format!("{} apps available", apps.len()),
                HostAppsState::Loading => "Loading games…".into(),
                HostAppsState::Failed(_) => "Could not read games".into(),
                HostAppsState::NotLoaded => if h.paired { "Waiting to connect".into() } else { "Press A to pair".into() },
            };
            text_ellipsis(
                p,
                &sub,
                Rect::from_min_size(pos2(rect.left() + 24.0, rect.top() + 150.0), vec2(card_w - 48.0, 32.0)),
                font_small(),
                if h.running_game_id != 0 { ONLINE } else { ACCENT_SOFT },
                Align2::LEFT_CENTER,
            );
        } else {
            // "+ Add PC by IP" card.
            fill(p, rect, PANEL_RADIUS, if is_focus { SURFACE } else { ink_alpha(0.06) });
            if is_focus {
                let (rf, _) = lerp_rect(&mut motion.focus_rect, rect, motion.ease);
                focus_ring(p, rf, PANEL_RADIUS, snap.now_secs);
            } else {
                stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.14));
            }
            p.text(pos2(rect.center().x, rect.center().y - 20.0), Align2::CENTER_CENTER, "+", font_headline(), ACCENT);
            p.text(pos2(rect.center().x, rect.center().y + 24.0), Align2::CENTER_CENTER, "Add PC by IP", font_title(), INK);
        }
    }
}

fn draw_settings(p: &Painter, snap: &UiSnapshot<'_>, motion: &mut UiMotion) {
    shadow(p, TRAY, PANEL_RADIUS, 10.0, 0.26);
    fill(p, TRAY, PANEL_RADIUS, alpha(PANEL, 0.92));
    stroke(p, TRAY, PANEL_RADIUS, 1.5, ink_alpha(0.10));

    let row_h = 46.0;
    let list_w = 1072.0;
    let mut ys = [0.0f32; 14];
    let mut y = 132.0;
    for (i, id) in SettingId::ALL.iter().enumerate() {
        if id.heading().is_some() {
            y += 38.0;
        }
        ys[i] = y;
        y += row_h;
    }

    let sel = snap.setting_row.min(SettingId::ALL.len() - 1);
    let target = Rect::from_min_size(pos2(CONTENT_X, ys[sel]), vec2(list_w, row_h - 4.0));
    let (rf, _) = lerp_rect(&mut motion.focus_rect, target, motion.fast_ease);
    fill(p, rf, TILE_RADIUS, ink_alpha(0.11));
    focus_ring(p, rf, TILE_RADIUS, snap.now_secs);

    for (i, id) in SettingId::ALL.iter().enumerate() {
        if let Some(heading) = id.heading() {
            text_single(
                p,
                heading,
                Rect::from_min_size(pos2(CONTENT_X + 20.0, ys[i] - 34.0), vec2(600.0, 30.0)),
                font_strong_small(),
                alpha(ACCENT, 0.90),
                Align2::LEFT_CENTER,
            );
        }
        let on = i == sel;
        let mid_y = ys[i] + row_h * 0.5 - 2.0;
        let end = CONTENT_X + list_w - if on { 56.0 } else { 20.0 };
        let val = setting_value(*id, snap.settings, snap.display);
        text_single(
            p,
            id.name(),
            Rect::from_min_size(pos2(CONTENT_X + 20.0, ys[i]), vec2(380.0, row_h - 6.0)),
            if on { font_item() } else { font_label() },
            INK,
            Align2::LEFT_CENTER,
        );
        text_ellipsis(
            p,
            &val,
            Rect::from_min_size(pos2(CONTENT_X + 410.0, ys[i]), vec2((end - CONTENT_X - 410.0).max(40.0), row_h - 6.0)),
            if on { font_item() } else { font_label() },
            if on { INK } else { MUTED },
            Align2::RIGHT_CENTER,
        );
        if on {
            let vw = measure(p, &val, &font_item()).min(end - CONTENT_X - 410.0);
            chevron(p, end - vw - 28.0, mid_y, -1, ACCENT);
            chevron(p, end + 28.0, mid_y, 1, ACCENT);
        }
    }

    // Right-hand contextual Help & Hardware Facts Card.
    let card_x = 1232.0;
    let card_w = CONTENT_X + CONTENT_W - card_x;
    let info_card = Rect::from_min_size(pos2(card_x, 154.0), vec2(card_w, 760.0));
    fill(p, info_card, PANEL_RADIUS, alpha(CARD, 0.78));
    stroke(p, info_card, PANEL_RADIUS, 1.5, ink_alpha(0.10));

    let x = card_x + 28.0;
    let w = card_w - 56.0;
    let sel_id = SettingId::ALL[sel];
    text_single(p, sel_id.name(), Rect::from_min_size(pos2(x, 182.0), vec2(w, 48.0)), font_title(), INK, Align2::LEFT_CENTER);
    text_wrapped(p, &setting_help(sel_id, snap.settings, snap.display), Rect::from_min_size(pos2(x, 240.0), vec2(w, 190.0)), font_body(), INK);
    text_wrapped(
        p,
        if sel_id.applies_in_game() {
            "Changes right away, even during a game."
        } else {
            "Applies to the next game you start."
        },
        Rect::from_min_size(pos2(x, 442.0), vec2(w, 60.0)),
        font_note(),
        ONLINE,
    );
    hline(p, x, x + w, 514.0, 1.5, ink_alpha(0.14));

    let mut fy = 534.0;
    let mut fact = |label: &str, value: String| {
        text_single(p, label, Rect::from_min_size(pos2(x, fy), vec2(170.0, 36.0)), font_small(), MUTED, Align2::LEFT_CENTER);
        text_ellipsis(p, &value, Rect::from_min_size(pos2(x + 174.0, fy), vec2(w - 174.0, 36.0)), font_small(), INK, Align2::LEFT_CENTER);
        fy += 44.0;
    };
    let d = snap.display;
    fact("Console", console_name(d.console_kind).to_owned());
    fact("HDMI output", hdmi_output_text(d));
    fact(
        "120 Hz modes",
        if d.supports_4k120 {
            "Up to 4K".into()
        } else if d.supports_120hz {
            "Below 4K".into()
        } else {
            "Not reported".into()
        },
    );
    fact(
        "HDR10",
        if d.hdr_active {
            "Active".into()
        } else if d.supports_hdr {
            "Supported".into()
        } else {
            "Not reported".into()
        },
    );
    fact(
        "VRR / Tearing",
        if d.supports_vrr {
            "Supported".into()
        } else {
            "Not reported".into()
        },
    );
    fact(
        "AV1 decode",
        if d.supports_av1 {
            "Hardware".into()
        } else {
            "Not available".into()
        },
    );
    let (pc_name, _) = active_pc_label(snap);
    fact("Active PC", pc_name);
}

fn draw_notice(p: &Painter, heading: &str, body: &str, actions: &[Hint<'_>], y: f32) {
    let w = 960.0;
    let x = (W - w) * 0.5;
    text_single(p, heading, Rect::from_min_size(pos2(x, y), vec2(w, 56.0)), font_headline(), INK, Align2::CENTER_CENTER);
    text_wrapped(p, body, Rect::from_min_size(pos2(x, y + 70.0), vec2(w, 100.0)), font_body(), MUTED);
    if !actions.is_empty() {
        hints(p, actions, W * 0.5, y + 190.0, Align2::CENTER_CENTER);
    }
}

fn draw_connecting(p: &Painter, app_name: &str, host_name: &str, stage: &str, now_secs: f64) {
    text_single(
        p,
        &format!("Starting {app_name}"),
        Rect::from_min_size(pos2(MESSAGE_X, 340.0), vec2(1240.0, 74.0)),
        font_large(),
        INK,
        Align2::LEFT_CENTER,
    );
    text_single(
        p,
        &format!("{host_name} · {stage}"),
        Rect::from_min_size(pos2(MESSAGE_X, 428.0), vec2(1200.0, 44.0)),
        font_body(),
        MUTED,
        Align2::LEFT_CENTER,
    );
    busy_bar(p, MESSAGE_X, 502.0, 520.0, now_secs);
    hints(
        p,
        &[Hint { glyphs: &[Glyph::B], label: "Cancel" }],
        MESSAGE_X,
        580.0,
        Align2::LEFT_CENTER,
    );
    hints(
        p,
        &[
            Hint { glyphs: &[Glyph::View, Glyph::Menu], label: "Hold 2s for Quick Menu" },
            Hint { glyphs: &[Glyph::Lb, Glyph::Rb, Glyph::View], label: "Switch Window (Alt+Tab)" },
        ],
        MESSAGE_X,
        BOTTOM - 24.0,
        Align2::LEFT_CENTER,
    );
}

fn draw_error_screen(
    p: &Painter,
    title: &str,
    body: &str,
    can_retry: bool,
    focus: usize,
    now_secs: f64,
) {
    text_single(
        p,
        title,
        Rect::from_min_size(pos2(MESSAGE_X, 320.0), vec2(1280.0, 76.0)),
        font_large(),
        INK,
        Align2::LEFT_CENTER,
    );
    text_wrapped(
        p,
        body,
        Rect::from_min_size(pos2(MESSAGE_X, 418.0), vec2(1020.0, 140.0)),
        font_body(),
        INK,
    );
    if can_retry {
        button(p, Rect::from_min_size(pos2(MESSAGE_X, 590.0), vec2(280.0, 64.0)), "Try again", focus == 0, false, now_secs);
        button(p, Rect::from_min_size(pos2(MESSAGE_X + 300.0, 590.0), vec2(280.0, 64.0)), "Back to games", focus == 1, false, now_secs);
    } else {
        button(p, Rect::from_min_size(pos2(MESSAGE_X, 590.0), vec2(280.0, 64.0)), "Back to games", true, false, now_secs);
    }
}

fn dim_backdrop(p: &Painter, amount: f32, now_secs: f64, opened_at: f64) {
    let t = eased(now_secs, opened_at, 0.19);
    p.rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(W, H)), 0.0, alpha(BLACK, amount * t));
}

fn draw_game_details_modal(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    host_uuid: &str,
    app_id: i32,
    focus: usize,
) {
    let Some(game) = snap
        .games
        .iter()
        .find(|g| g.host_uuid == host_uuid && g.app_id == app_id)
    else {
        return;
    };
    let w = 1040.0;
    let art_h = 420.0;
    let h = 16.0 + art_h + 252.0;
    let box_rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h));
    dim_backdrop(p, 0.72, snap.now_secs, motion.opened_at);
    shadow(p, box_rect, PANEL_RADIUS, 16.0, 0.48);
    fill(p, box_rect, PANEL_RADIUS, PANEL);
    stroke(p, box_rect, PANEL_RADIUS, 1.5, ink_alpha(0.16));

    let art = Rect::from_min_size(pos2(box_rect.left() + 16.0, box_rect.top() + 16.0), vec2(w - 32.0, art_h));
    fill(p, art, TILE_RADIUS, SURFACE);
    if let Some(tex) = &game.cover {
        artwork_uncropped(p, tex, art, TILE_RADIUS, 1.0);
    } else {
        p.text(art.center(), Align2::CENTER_CENTER, first_letter(&game.title), font_code(), ink_alpha(0.18));
    }
    let below = art.bottom();
    if game.favorite {
        star(p, box_rect.right() - 62.0, below + 42.0, 14.0, ACCENT, true);
    }
    text_ellipsis(
        p,
        &game.title,
        Rect::from_min_size(pos2(box_rect.left() + 48.0, below + 16.0), vec2(w - 144.0, 54.0)),
        font_headline(),
        INK,
        Align2::LEFT_CENTER,
    );
    text_single(
        p,
        &game.host_name,
        Rect::from_min_size(pos2(box_rect.left() + 48.0, below + 72.0), vec2(420.0, 32.0)),
        font_small(),
        if game.running { ONLINE } else { MUTED },
        Align2::LEFT_CENTER,
    );
    let summary = format!("Plays in {}", picture_summary(snap.settings, snap.display));
    text_single(
        p,
        &summary,
        Rect::from_min_size(pos2(box_rect.right() - 48.0 - 520.0, below + 72.0), vec2(520.0, 32.0)),
        font_small(),
        MUTED,
        Align2::RIGHT_CENTER,
    );

    let bx = box_rect.left() + 48.0;
    let by = below + 122.0;
    let inner = w - 96.0;
    if game.running {
        let bw = (inner - 24.0) / 3.0;
        button(p, Rect::from_min_size(pos2(bx, by), vec2(bw, 60.0)), "Resume", focus == 0, false, snap.now_secs);
        button(p, Rect::from_min_size(pos2(bx + bw + 12.0, by), vec2(bw, 60.0)), "Quit game", focus == 1, true, snap.now_secs);
        button(
            p,
            Rect::from_min_size(pos2(bx + (bw + 12.0) * 2.0, by), vec2(bw, 60.0)),
            if game.favorite { "Unfavorite" } else { "Favorite" },
            focus == 2,
            false,
            snap.now_secs,
        );
    } else {
        let bw = (inner - 16.0) / 2.0;
        button(p, Rect::from_min_size(pos2(bx, by), vec2(bw, 60.0)), "Play", focus == 0, false, snap.now_secs);
        button(
            p,
            Rect::from_min_size(pos2(bx + bw + 16.0, by), vec2(bw, 60.0)),
            if game.favorite { "Unfavorite" } else { "Favorite" },
            focus == 1,
            false,
            snap.now_secs,
        );
    }

    hline(p, box_rect.left() + 48.0, box_rect.right() - 48.0, below + 198.0, 1.5, ink_alpha(0.12));
    hints(
        p,
        &[
            Hint { glyphs: &[Glyph::A], label: "Select" },
            Hint { glyphs: &[Glyph::Y], label: if game.favorite { "Unfavorite" } else { "Favorite" } },
            Hint { glyphs: &[Glyph::B], label: "Back" },
        ],
        box_rect.right() - 48.0,
        below + 224.0,
        Align2::RIGHT_CENTER,
    );
}

fn draw_pc_actions_modal(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    host_uuid: &str,
    focus: usize,
) {
    let Some(h) = snap.hosts.iter().find(|x| x.uuid == host_uuid) else {
        return;
    };
    let mut actions: Vec<(&str, bool)> = Vec::new();
    if h.paired {
        actions.push(("View games", false));
        actions.push(("Refresh apps", false));
    } else {
        actions.push(("Pair with PIN", false));
    }
    actions.push(("Wake PC (WoL)", false));
    if h.running_game_id != 0 {
        actions.push(("Quit running app", true));
    }
    actions.push(("Remove PC", true));

    let w = 680.0;
    let h_box = 160.0 + (actions.len() as f32) * 72.0;
    let rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h_box));
    dim_backdrop(p, 0.72, snap.now_secs, motion.opened_at);
    shadow(p, rect, PANEL_RADIUS, 16.0, 0.48);
    fill(p, rect, PANEL_RADIUS, PANEL);
    stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.16));

    text_ellipsis(p, &h.name, Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 30.0), vec2(w - 80.0, 48.0)), font_headline(), INK, Align2::LEFT_CENTER);
    text_single(p, &format!("{}:{}", h.address, h.port), Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 80.0), vec2(w - 80.0, 32.0)), font_small(), MUTED, Align2::LEFT_CENTER);

    let sel = focus.min(actions.len() - 1);
    for (i, (label, danger)) in actions.iter().enumerate() {
        let br = Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 128.0 + (i as f32) * 72.0), vec2(w - 80.0, 58.0));
        button(p, br, label, i == sel, *danger, snap.now_secs);
    }
}

fn draw_add_pc_modal(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    text: &str,
    error: Option<&str>,
    focus: usize,
) {
    let w = 780.0;
    let h = 420.0;
    let rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h));
    dim_backdrop(p, 0.72, snap.now_secs, motion.opened_at);
    shadow(p, rect, PANEL_RADIUS, 16.0, 0.48);
    fill(p, rect, PANEL_RADIUS, PANEL);
    stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.16));

    let x = rect.left() + 48.0;
    let inner = w - 96.0;
    text_single(p, "Add PC by address", Rect::from_min_size(pos2(x, rect.top() + 36.0), vec2(inner, 48.0)), font_headline(), INK, Align2::LEFT_CENTER);
    text_single(p, "Enter your PC's IP address or hostname (for example 192.168.1.50).", Rect::from_min_size(pos2(x, rect.top() + 92.0), vec2(inner, 36.0)), font_body(), MUTED, Align2::LEFT_CENTER);

    let field = Rect::from_min_size(pos2(x, rect.top() + 148.0), vec2(inner, 64.0));
    fill(p, field, TILE_RADIUS, CARD);
    stroke(p, field, TILE_RADIUS, 2.0, if focus == 0 { ACCENT } else { ink_alpha(0.16) });
    if focus == 0 {
        focus_ring(p, field, TILE_RADIUS, snap.now_secs);
    }
    if text.is_empty() {
        text_single(p, "192.168.1.50", field.shrink2(vec2(20.0, 0.0)), font_label(), MUTED, Align2::LEFT_CENTER);
    } else {
        text_ellipsis(p, text, field.shrink2(vec2(20.0, 0.0)), font_item(), INK, Align2::LEFT_CENTER);
    }

    if let Some(err) = error {
        text_wrapped(p, err, Rect::from_min_size(pos2(x, rect.top() + 226.0), vec2(inner, 56.0)), font_small(), Color32::from_rgb(255, 118, 114));
    }

    let bw = (inner - 20.0) * 0.5;
    button(p, Rect::from_min_size(pos2(x, rect.bottom() - 108.0), vec2(bw, 60.0)), "Add PC", focus == 1, false, snap.now_secs);
    button(p, Rect::from_min_size(pos2(x + bw + 20.0, rect.bottom() - 108.0), vec2(bw, 60.0)), "Cancel", focus == 2, false, snap.now_secs);
}

fn draw_pairing_modal(
    p: &Painter,
    host_name: &str,
    pin: &str,
    error: Option<&str>,
    now_secs: f64,
) {
    let w = 820.0;
    let h = 440.0;
    let rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h));
    p.rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(W, H)), 0.0, alpha(BLACK, 0.78));
    shadow(p, rect, PANEL_RADIUS, 16.0, 0.52);
    fill(p, rect, PANEL_RADIUS, PANEL);
    stroke(p, rect, PANEL_RADIUS, 1.5, alpha(ACCENT, 0.45));

    let cx = W * 0.5;
    text_single(p, &format!("Pair with {host_name}"), Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 42.0), vec2(w - 80.0, 52.0)), font_headline(), INK, Align2::CENTER_CENTER);
    text_single(p, "Enter this PIN in Sunshine, Apollo, or Rubylight on your PC:", Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 102.0), vec2(w - 80.0, 38.0)), font_body(), MUTED, Align2::CENTER_CENTER);
    p.text(pos2(cx, rect.top() + 214.0), Align2::CENTER_CENTER, pin, font_code(), ACCENT_SOFT);
    if let Some(err) = error {
        text_wrapped(p, err, Rect::from_min_size(pos2(rect.left() + 48.0, rect.top() + 290.0), vec2(w - 96.0, 60.0)), font_small(), Color32::from_rgb(255, 118, 114));
    } else {
        busy_bar(p, cx - 180.0, rect.top() + 306.0, 360.0, now_secs);
    }
    hints(
        p,
        &[Hint { glyphs: &[Glyph::B], label: "Cancel" }],
        cx,
        rect.bottom() - 48.0,
        Align2::CENTER_CENTER,
    );
}

fn draw_confirm_replace_modal(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    app_name: &str,
    running_name: &str,
    focus: usize,
) {
    let w = 780.0;
    let h = 380.0;
    let rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h));
    dim_backdrop(p, 0.76, snap.now_secs, motion.opened_at);
    shadow(p, rect, PANEL_RADIUS, 16.0, 0.48);
    fill(p, rect, PANEL_RADIUS, PANEL);
    stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.16));

    let x = rect.left() + 48.0;
    let inner = w - 96.0;
    text_single(p, "Close running game?", Rect::from_min_size(pos2(x, rect.top() + 38.0), vec2(inner, 48.0)), font_headline(), INK, Align2::LEFT_CENTER);
    text_wrapped(
        p,
        &format!("{running_name} is currently running on your PC. Closing it to launch {app_name} may lose unsaved progress."),
        Rect::from_min_size(pos2(x, rect.top() + 104.0), vec2(inner, 112.0)),
        font_body(),
        MUTED,
    );
    let bw = (inner - 20.0) * 0.5;
    button(p, Rect::from_min_size(pos2(x, rect.bottom() - 108.0), vec2(bw, 60.0)), "Close and launch", focus == 0, true, snap.now_secs);
    button(p, Rect::from_min_size(pos2(x + bw + 20.0, rect.bottom() - 108.0), vec2(bw, 60.0)), "Keep running", focus == 1, false, snap.now_secs);
}

fn draw_pc_filter_modal(
    p: &Painter,
    snap: &UiSnapshot<'_>,
    motion: &mut UiMotion,
    focus: usize,
) {
    let count = snap.hosts.len() + 1;
    let w = 640.0;
    let h = 128.0 + (count as f32) * 68.0;
    let rect = Rect::from_center_size(pos2(W * 0.5, H * 0.5), vec2(w, h));
    dim_backdrop(p, 0.72, snap.now_secs, motion.opened_at);
    shadow(p, rect, PANEL_RADIUS, 16.0, 0.48);
    fill(p, rect, PANEL_RADIUS, PANEL);
    stroke(p, rect, PANEL_RADIUS, 1.5, ink_alpha(0.16));

    text_single(p, "Choose PC", Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 28.0), vec2(w - 80.0, 48.0)), font_headline(), INK, Align2::LEFT_CENTER);
    let sel = focus.min(count - 1);
    for i in 0..count {
        let label = if i == 0 {
            "All PCs".to_owned()
        } else {
            let host = &snap.hosts[i - 1];
            format!("{} ({})", host.name, if host.online { "Online" } else { "Offline" })
        };
        let br = Rect::from_min_size(pos2(rect.left() + 40.0, rect.top() + 94.0 + (i as f32) * 68.0), vec2(w - 80.0, 56.0));
        button(p, br, &label, i == sel, false, snap.now_secs);
    }
}

/// Renders all in-stream overlays: top-left compact stats pill, hold progress pill,
/// interactive Alt+Tab switcher pill, and XNOW Play's left-sliding Quick Menu drawer.
pub fn draw_stream_overlay(
    p: &Painter,
    ov: &StreamOverlaySnapshot,
    display: &XjarDisplayInfo,
    motion: &mut UiMotion,
    now_secs: f64,
) {
    motion.step_time(now_secs);
    if ov.quick_menu_open && !motion.last_quick_open {
        motion.quick_opened_at = now_secs;
        motion.focus_rect = None;
        motion.focus_moving = false;
    }
    if !ov.quick_menu_open {
        motion.focus_rect = None;
        motion.focus_moving = false;
    }
    motion.last_quick_open = ov.quick_menu_open;

    if ov.quick_menu_open {
        draw_quick_menu(p, ov, display, motion, now_secs);
    } else if ov.stats_shown {
        draw_stats_pill(p, ov);
    }

    if ov.alt_tab_active && !ov.quick_menu_open {
        top_pill(
            p,
            "Window Switcher — D-Pad / LB / RB to pick  •  A to Focus  •  B to Cancel",
            None,
            ACCENT,
        );
    } else if ov.hold_progress_step > 0 && !ov.quick_menu_open {
        let prog = (ov.hold_progress_step as f32) / 60.0;
        top_pill(p, "Hold View + Menu for Quick Menu", Some(prog), WARN);
    }
}

fn draw_stats_pill(p: &Painter, ov: &StreamOverlaySnapshot) {
    let fps_s = if ov.shown_fps >= 0 { format!("{}", ov.shown_fps) } else { "--".into() };
    let ms_s = if ov.rtt_ms >= 0 { format!("{}", ov.rtt_ms) } else { "--".into() };
    let mbps_s = if ov.received_mbps_tenths >= 0 {
        format!("{:.0}", (ov.received_mbps_tenths as f32) / 10.0)
    } else {
        "--".into()
    };
    let line = format!("{fps_s} FPS    {ms_s} ms    {mbps_s} Mb/s");
    let f = font_strong_small();
    let w = measure(p, &line, &f) + 52.0;
    let rect = Rect::from_min_size(pos2(LEFT, TOP), vec2(w, 42.0));
    fill(p, rect, 10.0, alpha(SHELL, 0.86));
    stroke(p, rect, 10.0, 1.25, ink_alpha(0.16));
    p.circle_filled(pos2(LEFT + 18.0, TOP + 21.0), 4.5, latency_color(ov.rtt_ms));
    p.text(pos2(LEFT + 34.0, TOP + 21.0), Align2::LEFT_CENTER, line, f, INK);
}

fn draw_quick_menu(
    p: &Painter,
    ov: &StreamOverlaySnapshot,
    display: &XjarDisplayInfo,
    motion: &mut UiMotion,
    now_secs: f64,
) {
    let t = eased(now_secs, motion.quick_opened_at, 0.19);
    let slide_dx = -(1.0 - t) * 76.0;
    let w = 640.0;
    let h = BOTTOM - TOP;
    let x = LEFT + slide_dx;
    let y = TOP;
    let inner = w - 80.0;
    let guide = Rect::from_min_size(pos2(0.0, 0.0), vec2(LEFT + w + slide_dx, H));

    p.rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(W, H)), 0.0, alpha(BLACK, 0.36 * t));
    fill(p, guide, 0.0, alpha(PANEL, 0.96));
    vline(p, guide.right(), 0.0, H, 2.0, ink_alpha(0.14));

    fill(p, Rect::from_min_size(pos2(x + 40.0, y + 34.0), vec2(6.0, 40.0)), 3.0, ACCENT);
    text_ellipsis(
        p,
        if ov.app_name.is_empty() { "Quick Menu" } else { &ov.app_name },
        Rect::from_min_size(pos2(x + 62.0, y + 28.0), vec2(inner - 24.0, 52.0)),
        font_title(),
        INK,
        Align2::LEFT_CENTER,
    );

    // 2x2 live metric cards matching XNOW Play.
    let col_w = (inner - 14.0) * 0.5;
    let metrics: [(&str, String, Option<Color32>); 4] = [
        (
            "Network delay",
            if ov.rtt_ms >= 0 { format!("{} ms", ov.rtt_ms) } else { "Measuring".into() },
            (ov.rtt_ms >= 0).then(|| latency_color(ov.rtt_ms)),
        ),
        (
            "Console delay",
            if ov.render_tenths_ms >= 0 {
                format!("{:.1} ms", (ov.render_tenths_ms as f32) / 10.0)
            } else {
                "Measuring".into()
            },
            None,
        ),
        (
            "Frame rate",
            if ov.shown_fps >= 0 { format!("{} FPS", ov.shown_fps) } else { "Measuring".into() },
            (ov.shown_fps >= 0).then_some(ACCENT),
        ),
        (
            "Bitrate",
            if ov.received_mbps_tenths >= 0 {
                format!("{:.0} Mb/s", (ov.received_mbps_tenths as f32) / 10.0)
            } else {
                "Measuring".into()
            },
            None,
        ),
    ];
    for (i, (label, val, dot)) in metrics.iter().enumerate() {
        let mx = x + 40.0 + ((i % 2) as f32) * (col_w + 14.0);
        let my = y + 98.0 + ((i / 2) as f32) * 90.0;
        let card = Rect::from_min_size(pos2(mx, my), vec2(col_w, 78.0));
        fill(p, card, 10.0, alpha(CARD, 0.88));
        stroke(p, card, 10.0, 1.0, ink_alpha(0.09));
        if let Some(dc) = dot {
            p.circle_filled(pos2(mx + 18.0, my + 22.0), 4.0, *dc);
            text_single(p, label, Rect::from_min_size(pos2(mx + 30.0, my + 6.0), vec2(col_w - 38.0, 30.0)), font_small(), MUTED, Align2::LEFT_CENTER);
        } else {
            text_single(p, label, Rect::from_min_size(pos2(mx + 14.0, my + 6.0), vec2(col_w - 24.0, 30.0)), font_small(), MUTED, Align2::LEFT_CENTER);
        }
        text_single(p, val, Rect::from_min_size(pos2(mx + 14.0, my + 34.0), vec2(col_w - 24.0, 38.0)), font_title(), INK, Align2::LEFT_CENTER);
    }

    hline(p, x + 40.0, x + w - 40.0, y + 290.0, 1.5, ink_alpha(0.14));

    if ov.quit_confirm {
        text_single(p, "Quit this game?", Rect::from_min_size(pos2(x + 40.0, y + 324.0), vec2(inner, 50.0)), font_title(), INK, Align2::LEFT_CENTER);
        text_wrapped(p, "Anything the game has not saved yet will be lost.", Rect::from_min_size(pos2(x + 40.0, y + 382.0), vec2(inner, 64.0)), font_body(), MUTED);
        button(p, Rect::from_min_size(pos2(x + 40.0, y + 468.0), vec2(inner, 64.0)), "Keep playing", ov.quit_confirm_focus == 0, false, now_secs);
        button(p, Rect::from_min_size(pos2(x + 40.0, y + 548.0), vec2(inner, 64.0)), "Quit game on PC", ov.quit_confirm_focus == 1, true, now_secs);
        hints(
            p,
            &[Hint { glyphs: &[Glyph::A], label: "Select" }, Hint { glyphs: &[Glyph::B], label: "Back" }],
            x + 40.0,
            y + h - 46.0,
            Align2::LEFT_CENTER,
        );
        return;
    }

    let row_h = 60.0;
    let list_top = y + 308.0;
    let sel = ov.quick_row.min(QuickMenuRow::ALL.len() - 1);
    let target = Rect::from_min_size(pos2(x + 24.0, list_top + (sel as f32) * row_h), vec2(w - 48.0, row_h - 6.0));
    let (rf, moving) = lerp_rect(&mut motion.focus_rect, target, motion.ease);
    motion.focus_moving = moving;
    fill(p, rf, TILE_RADIUS, ink_alpha(0.11));
    focus_ring(p, rf, TILE_RADIUS, now_secs);

    for (i, row) in QuickMenuRow::ALL.iter().enumerate() {
        let br = Rect::from_min_size(pos2(x + 24.0, list_top + (i as f32) * row_h), vec2(w - 48.0, row_h - 6.0));
        let on = i == sel;
        let val = match row {
            QuickMenuRow::StreamStats => if ov.stats_shown { "Shown" } else { "Hidden" },
            QuickMenuRow::DisplaySync => ov.sync.label(),
            _ => "",
        };
        let label_w = if val.is_empty() { br.width() - 36.0 } else { 300.0 };
        text_single(p, row.label(), Rect::from_min_size(pos2(br.left() + 18.0, br.min.y), vec2(label_w, br.height())), if on { font_item() } else { font_label() }, INK, Align2::LEFT_CENTER);
        if !val.is_empty() {
            let inset = if on { 48.0 } else { 18.0 };
            let vw = measure(p, val, &font_item());
            text_single(p, val, Rect::from_min_size(pos2(br.left() + 310.0, br.min.y), vec2(br.width() - 310.0 - inset, br.height())), if on { font_item() } else { font_label() }, if on { INK } else { MUTED }, Align2::RIGHT_CENTER);
            if on {
                let end = br.right() - inset;
                chevron(p, end - vw - 24.0, br.center().y, -1, ACCENT);
                chevron(p, end + 24.0, br.center().y, 1, ACCENT);
            }
        }
    }

    // Bottom live Stream + HDMI + VRR verification lines.
    let res = if ov.height >= 2160 { "4K".to_owned() } else { format!("{}p", ov.height) };
    let stream_line = format!(
        "Stream   {res} at {} FPS{} · {}",
        ov.fps,
        if ov.hdr_active { " HDR" } else { "" },
        ov.codec
    );
    let sync_tag = if ov.tearing_active {
        " · VRR"
    } else if ov.sync == DisplaySync::Vrr {
        " · VSync fallback"
    } else {
        " · VSync"
    };
    let hdmi_line = format!("HDMI     {}{sync_tag}", hdmi_output_text(display));
    text_ellipsis(p, &stream_line, Rect::from_min_size(pos2(x + 42.0, y + h - 148.0), vec2(inner, 34.0)), font_small(), INK, Align2::LEFT_CENTER);
    text_ellipsis(p, &hdmi_line, Rect::from_min_size(pos2(x + 42.0, y + h - 110.0), vec2(inner, 34.0)), font_small(), MUTED, Align2::LEFT_CENTER);
    hints(
        p,
        &[Hint { glyphs: &[Glyph::A], label: "Select" }, Hint { glyphs: &[Glyph::B], label: "Back to the game" }],
        x + 40.0,
        y + h - 46.0,
        Align2::LEFT_CENTER,
    );
}
