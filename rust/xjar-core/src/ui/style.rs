// SPDX-License-Identifier: GPL-3.0-only
//! Exact XNOW Play 1920x1080 geometry, Nocturne + XJAR sky-cyan palette, Figtree typography,
//! and custom painter primitives (focus ring, Xbox button glyphs, brand mark, artwork, gradients).

use std::sync::Arc;

use egui::epaint::{PathShape, Vertex};
use egui::text::TextFormat;
use egui::{
    Align2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Mesh,
    Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, pos2, vec2,
};

pub const W: f32 = 1920.0;
pub const H: f32 = 1080.0;
pub const LEFT: f32 = 96.0;
pub const RIGHT: f32 = 1824.0;
pub const TOP: f32 = 54.0;
pub const BOTTOM: f32 = 1026.0;
pub const CONTENT_X: f32 = 128.0;
pub const CONTENT_W: f32 = 1664.0;
pub const GRID_Y: f32 = 144.0;
pub const RESULTS_Y: f32 = 212.0;
pub const GAP: f32 = 20.0;
pub const TILE_RADIUS: f32 = 8.0;
pub const PANEL_RADIUS: f32 = 14.0;
pub const MESSAGE_X: f32 = 160.0;

pub const TRAY: Rect = Rect {
    min: Pos2::new(LEFT, 120.0),
    max: Pos2::new(RIGHT, 120.0 + 826.0),
};

// Nocturne dark shell matching XNOW Play, paired with XJAR sky-cyan accent for sibling identity.
pub const SHELL: Color32 = Color32::from_rgb(12, 14, 20);       // #0C0E14
pub const PANEL: Color32 = Color32::from_rgb(25, 28, 34);       // #191C22
pub const CARD: Color32 = Color32::from_rgb(28, 31, 40);        // #1C1F28
pub const SURFACE: Color32 = Color32::from_rgb(38, 42, 51);     // #262A33
pub const INK: Color32 = Color32::from_rgb(250, 251, 252);      // #FAFBFC
pub const MUTED: Color32 = Color32::from_rgb(189, 194, 204);    // #BDC2CC
pub const ACCENT: Color32 = Color32::from_rgb(56, 189, 248);    // #38BDF8 XJAR sky-cyan
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(125, 211, 252); // #7DD3FC
pub const ONLINE: Color32 = Color32::from_rgb(117, 230, 79);    // #75E64F XNOW green for live status
pub const WARN: Color32 = Color32::from_rgb(255, 204, 87);      // #FFCC57
pub const DANGER: Color32 = Color32::from_rgb(209, 56, 61);     // #D1383D
pub const BLACK: Color32 = Color32::BLACK;

pub const FIGTREE: &[u8] = include_bytes!("../../../../nightjar/desktop/assets/Figtree-400.ttf");
pub const FIGTREE_SEMIBOLD: &[u8] =
    include_bytes!("../../../../nightjar/desktop/assets/Figtree-600.ttf");
pub const FIGTREE_BOLD: &[u8] = include_bytes!("../../../../nightjar/desktop/assets/Figtree-700.ttf");

pub fn alpha(c: Color32, a: f32) -> Color32 {
    let byte = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), byte)
}

pub fn ink_alpha(a: f32) -> Color32 {
    alpha(INK, a)
}

pub fn latency_color(ms: i32) -> Color32 {
    if ms <= 0 {
        MUTED
    } else if ms < 35 {
        ONLINE
    } else if ms < 75 {
        WARN
    } else {
        DANGER
    }
}

pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("figtree".into(), Arc::new(FontData::from_static(FIGTREE)));
    fonts.font_data.insert(
        "figtree-semibold".into(),
        Arc::new(FontData::from_static(FIGTREE_SEMIBOLD)),
    );
    fonts.font_data.insert(
        "figtree-bold".into(),
        Arc::new(FontData::from_static(FIGTREE_BOLD)),
    );

    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    let mut prop = vec!["figtree".to_owned()];
    prop.extend(fallback.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, prop);

    let mut semi = vec!["figtree-semibold".to_owned(), "figtree".to_owned()];
    semi.extend(fallback.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), semi);

    let mut bold = vec!["figtree-bold".to_owned(), "figtree-semibold".to_owned()];
    bold.extend(fallback);
    fonts.families.insert(FontFamily::Name("bold".into()), bold);

    ctx.set_fonts(fonts);
}

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

// XNOW Play exact type scale on 1920x1080 logical canvas.
pub fn font_large() -> FontId {
    bold(54.0)
}
pub fn font_headline() -> FontId {
    bold(40.0)
}
pub fn font_title() -> FontId {
    semibold(30.0)
}
pub fn font_item() -> FontId {
    semibold(26.0)
}
pub fn font_label() -> FontId {
    regular(26.0)
}
pub fn font_small() -> FontId {
    regular(22.0)
}
pub fn font_strong_small() -> FontId {
    semibold(22.0)
}
pub fn font_key() -> FontId {
    bold(20.0)
}
pub fn font_body() -> FontId {
    regular(24.0)
}
pub fn font_note() -> FontId {
    regular(22.0)
}
pub fn font_code() -> FontId {
    bold(92.0)
}

/// Cubic ease-out over `duration_secs` starting at `since_secs`.
pub fn eased(now_secs: f64, since_secs: f64, duration_secs: f64) -> f32 {
    if duration_secs <= 0.0 || now_secs >= since_secs + duration_secs || now_secs < since_secs {
        return 1.0;
    }
    let t = 1.0 - ((now_secs - since_secs) / duration_secs) as f32;
    1.0 - t * t * t
}

pub fn fill(p: &Painter, rect: Rect, radius: f32, color: Color32) {
    p.rect_filled(rect, CornerRadius::same(radius.round() as u8), color);
}

pub fn stroke(p: &Painter, rect: Rect, radius: f32, thickness: f32, color: Color32) {
    p.rect_stroke(
        rect,
        CornerRadius::same(radius.round() as u8),
        Stroke::new(thickness, color),
        StrokeKind::Middle,
    );
}

pub fn shadow(p: &Painter, rect: Rect, radius: f32, spread: f32, a: f32) {
    let outer = Rect::from_min_size(
        pos2(rect.min.x - spread * 0.4, rect.min.y + spread * 0.55),
        vec2(rect.width() + spread * 0.8, rect.height() + spread * 0.4),
    );
    fill(p, outer, radius + spread * 0.35, alpha(BLACK, a * 0.45));
    let inner = Rect::from_min_size(
        pos2(rect.min.x - spread * 0.15, rect.min.y + spread * 0.25),
        vec2(rect.width() + spread * 0.3, rect.height() + spread * 0.15),
    );
    fill(p, inner, radius + spread * 0.15, alpha(BLACK, a * 0.55));
}

pub fn vertical_gradient(p: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    let i0 = mesh.vertices.len() as u32;
    mesh.vertices.push(Vertex {
        pos: rect.left_top(),
        uv: egui::epaint::WHITE_UV,
        color: top,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_top(),
        uv: egui::epaint::WHITE_UV,
        color: top,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_bottom(),
        uv: egui::epaint::WHITE_UV,
        color: bottom,
    });
    mesh.vertices.push(Vertex {
        pos: rect.left_bottom(),
        uv: egui::epaint::WHITE_UV,
        color: bottom,
    });
    mesh.indices.extend_from_slice(&[i0, i0 + 1, i0 + 2, i0, i0 + 2, i0 + 3]);
    p.add(Shape::mesh(mesh));
}

pub fn hline(p: &Painter, x1: f32, x2: f32, y: f32, thickness: f32, color: Color32) {
    p.line_segment([pos2(x1, y), pos2(x2, y)], Stroke::new(thickness, color));
}

pub fn vline(p: &Painter, x: f32, y1: f32, y2: f32, thickness: f32, color: Color32) {
    p.line_segment([pos2(x, y1), pos2(x, y2)], Stroke::new(thickness, color));
}

pub fn chevron(p: &Painter, x: f32, y: f32, dir: i32, color: Color32) {
    let d = if dir < 0 { -5.0 } else { 5.0 };
    let st = Stroke::new(3.0, color);
    p.line_segment([pos2(x - d, y - 9.0), pos2(x + d, y)], st);
    p.line_segment([pos2(x + d, y), pos2(x - d, y + 9.0)], st);
}

pub fn star(p: &Painter, cx: f32, cy: f32, radius: f32, color: Color32, filled: bool) {
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { radius } else { radius * 0.44 };
        pts.push(pos2(cx + r * angle.cos(), cy + r * angle.sin()));
    }
    if filled {
        let mut mesh = egui::Mesh::default();
        mesh.vertices.push(Vertex {
            pos: pos2(cx, cy),
            uv: egui::epaint::WHITE_UV,
            color,
        });
        for &pt in &pts {
            mesh.vertices.push(Vertex {
                pos: pt,
                uv: egui::epaint::WHITE_UV,
                color,
            });
        }
        for i in 0..10u32 {
            mesh.indices.extend_from_slice(&[0, i + 1, ((i + 1) % 10) + 1]);
        }
        p.add(Shape::mesh(mesh));
    } else {
        p.add(PathShape::closed_line(pts, Stroke::new(2.0, color)));
    }
}

/// Faceted geometric blue X emblem matching the regenerated Xbox Store/App tiles.
pub fn xjar_logo_mark(p: &Painter, center: Pos2, size: f32) {
    let r = size * 0.48;
    let t = size * 0.16;
    let c = center;
    let top_left = vec![
        pos2(c.x - r, c.y - r + t * 0.4),
        pos2(c.x - r + t * 1.15, c.y - r),
        pos2(c.x + t * 0.15, c.y - t * 0.15),
        pos2(c.x - t * 0.45, c.y + t * 0.35),
    ];
    let bot_right = vec![
        pos2(c.x - t * 0.15, c.y + t * 0.15),
        pos2(c.x + t * 0.45, c.y - t * 0.35),
        pos2(c.x + r, c.y + r - t * 0.4),
        pos2(c.x + r - t * 1.15, c.y + r),
    ];
    let top_right = vec![
        pos2(c.x + r - t * 1.15, c.y - r),
        pos2(c.x + r, c.y - r + t * 0.4),
        pos2(c.x - r + t * 1.15, c.y + r),
        pos2(c.x - r, c.y + r - t * 0.4),
    ];
    p.add(PathShape::convex_polygon(
        top_left,
        Color32::from_rgb(56, 189, 248),
        Stroke::NONE,
    ));
    p.add(PathShape::convex_polygon(
        bot_right,
        Color32::from_rgb(14, 165, 233),
        Stroke::NONE,
    ));
    p.add(PathShape::convex_polygon(
        top_right,
        Color32::from_rgb(125, 211, 252),
        Stroke::NONE,
    ));
}

/// Soft outer glow + dark contrast separator + breathing cyan accent ring.
pub fn focus_ring(p: &Painter, rect: Rect, radius: f32, now_secs: f64) {
    let phase = ((now_secs % 2.4) / 2.4) as f32 * std::f32::consts::TAU;
    let pulse = 0.92 + 0.08 * phase.sin();
    let ring = rect.expand(5.0);
    stroke(p, ring.expand(4.0), radius + 9.0, 7.0, alpha(ACCENT, 0.13 * pulse));
    stroke(p, ring.expand(1.5), radius + 6.5, 5.0, alpha(ACCENT, 0.25 * pulse));
    stroke(p, ring, radius + 5.0, 9.0, alpha(BLACK, 0.82));
    stroke(p, ring, radius + 5.0, 4.2, alpha(ACCENT, pulse));
}

pub fn measure(p: &Painter, text: &str, font: &FontId) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    p.layout_no_wrap(text.to_owned(), font.clone(), INK)
        .size()
        .x
        .ceil()
}

pub fn text_single(
    p: &Painter,
    text: &str,
    rect: Rect,
    font: FontId,
    color: Color32,
    align: Align2,
) {
    if text.is_empty() {
        return;
    }
    let clipped = p.with_clip_rect(rect);
    let anchor = match align {
        Align2::LEFT_CENTER => pos2(rect.left(), rect.center().y),
        Align2::RIGHT_CENTER => pos2(rect.right(), rect.center().y),
        Align2::CENTER_CENTER => rect.center(),
        _ => rect.left_top(),
    };
    clipped.text(anchor, align, text, font, color);
}

/// Single-line text ellipsized cleanly to `rect.width()`.
pub fn text_ellipsis(
    p: &Painter,
    text: &str,
    rect: Rect,
    font: FontId,
    color: Color32,
    align: Align2,
) {
    if text.is_empty() || rect.width() <= 4.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, rect.width());
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = p.layout_job(job);
    let sz = galley.size();
    let pos = match align {
        Align2::RIGHT_CENTER => pos2(rect.right() - sz.x, rect.center().y - sz.y * 0.5),
        Align2::CENTER_CENTER => pos2(rect.center().x - sz.x * 0.5, rect.center().y - sz.y * 0.5),
        Align2::LEFT_TOP => rect.left_top(),
        _ => pos2(rect.left(), rect.center().y - sz.y * 0.5),
    };
    p.galley(pos, galley, color);
}

pub fn text_wrapped(p: &Painter, text: &str, rect: Rect, font: FontId, color: Color32) {
    if text.is_empty() || rect.width() <= 4.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = rect.width();
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    let galley = p.layout_job(job);
    p.with_clip_rect(rect).galley(rect.left_top(), galley, color);
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    View,
    Menu,
}

impl Glyph {
    pub fn width(self) -> f32 {
        match self {
            Glyph::Lb | Glyph::Rb | Glyph::Lt | Glyph::Rt => 50.0,
            _ => 34.0,
        }
    }
}

pub fn glyph(p: &Painter, g: Glyph, x: f32, cy: f32) -> f32 {
    let w = g.width();
    let back = alpha(SHELL, 0.92);
    match g {
        Glyph::A | Glyph::B | Glyph::X | Glyph::Y => {
            let (col, name) = match g {
                Glyph::A => (ONLINE, "A"),
                Glyph::B => (Color32::from_rgb(255, 97, 87), "B"),
                Glyph::X => (Color32::from_rgb(89, 184, 255), "X"),
                Glyph::Y => (Color32::from_rgb(255, 209, 64), "Y"),
                _ => unreachable!(),
            };
            p.circle_filled(pos2(x + 17.0, cy), 17.0, col);
            p.text(
                pos2(x + 17.0, cy),
                Align2::CENTER_CENTER,
                name,
                font_strong_small(),
                SHELL,
            );
        }
        Glyph::Lb | Glyph::Rb | Glyph::Lt | Glyph::Rt => {
            let (name, rad) = match g {
                Glyph::Lb => ("LB", 6.0),
                Glyph::Rb => ("RB", 6.0),
                Glyph::Lt => ("LT", 13.0),
                Glyph::Rt => ("RT", 13.0),
                _ => unreachable!(),
            };
            let shape = Rect::from_min_size(pos2(x + 1.0, cy - 15.0), vec2(w - 2.0, 30.0));
            fill(p, shape, rad, back);
            stroke(p, shape, rad, 2.0, MUTED);
            p.text(
                shape.center(),
                Align2::CENTER_CENTER,
                name,
                font_key(),
                INK,
            );
        }
        Glyph::View => {
            p.circle_filled(pos2(x + 17.0, cy), 17.0, MUTED);
            p.circle_filled(pos2(x + 17.0, cy), 15.0, back);
            stroke(p, Rect::from_min_size(pos2(x + 9.0, cy - 7.0), vec2(11.0, 9.0)), 1.5, 2.0, INK);
            stroke(p, Rect::from_min_size(pos2(x + 14.0, cy - 2.0), vec2(11.0, 9.0)), 1.5, 2.0, INK);
        }
        Glyph::Menu => {
            p.circle_filled(pos2(x + 17.0, cy), 17.0, MUTED);
            p.circle_filled(pos2(x + 17.0, cy), 15.0, back);
            for dy in [-6.0, 0.0, 6.0] {
                hline(p, x + 10.0, x + 24.0, cy + dy, 2.5, INK);
            }
        }
    }
    w
}

pub struct Hint<'a> {
    pub glyphs: &'a [Glyph],
    pub label: &'a str,
}

pub fn hints(p: &Painter, items: &[Hint<'_>], mut x: f32, cy: f32, align: Align2) -> f32 {
    let inner = 10.0;
    let between = 30.0;
    let font = font_small();
    let mut total = 0.0;
    let mut galleys = Vec::with_capacity(items.len());
    for (i, h) in items.iter().enumerate() {
        let g = p.layout_no_wrap(h.label.to_owned(), font.clone(), INK);
        let lw = g.size().x.ceil();
        galleys.push(g);
        if i > 0 {
            total += between;
        }
        for (gi, gl) in h.glyphs.iter().enumerate() {
            total += gl.width() + if gi + 1 < h.glyphs.len() { 6.0 } else { 0.0 };
        }
        total += inner + lw;
    }
    if align == Align2::RIGHT_CENTER {
        x -= total;
    } else if align == Align2::CENTER_CENTER {
        x -= total * 0.5;
    }
    for (h, galley) in items.iter().zip(galleys) {
        for (gi, gl) in h.glyphs.iter().enumerate() {
            x += glyph(p, *gl, x, cy) + if gi + 1 < h.glyphs.len() { 6.0 } else { 0.0 };
        }
        x += inner;
        let sz = galley.size();
        p.galley(pos2(x, cy - sz.y * 0.5), galley, INK);
        x += sz.x.ceil() + between;
    }
    total
}

pub fn button(p: &Painter, rect: Rect, label: &str, focused: bool, danger: bool, now_secs: f64) {
    let bg = if focused {
        if danger { DANGER } else { SURFACE }
    } else {
        ink_alpha(0.08)
    };
    fill(p, rect, TILE_RADIUS, bg);
    if focused {
        focus_ring(p, rect, TILE_RADIUS, now_secs);
    } else {
        stroke(p, rect, TILE_RADIUS, 1.5, ink_alpha(0.12));
    }
    p.text(
        pos2(rect.center().x, rect.center().y - 1.0),
        Align2::CENTER_CENTER,
        label,
        font_item(),
        INK,
    );
}

pub fn busy_bar(p: &Painter, x: f32, y: f32, w: f32, now_secs: f64) {
    let t = (now_secs % 1.5) as f32 / 1.5;
    let s = 0.5 - 0.5 * (t * std::f32::consts::TAU).cos();
    let part = w * 0.3;
    fill(p, Rect::from_min_size(pos2(x, y), vec2(w, 7.0)), 3.5, ink_alpha(0.14));
    fill(
        p,
        Rect::from_min_size(pos2(x + (w - part) * s - 6.0, y - 2.0), vec2(part + 12.0, 11.0)),
        5.5,
        alpha(ACCENT, 0.22),
    );
    fill(
        p,
        Rect::from_min_size(pos2(x + (w - part) * s, y), vec2(part, 7.0)),
        3.5,
        ACCENT,
    );
}

/// Fills `rect` with `tex`, cropping overflow (used for full-bleed backdrops).
pub fn cover_crop(p: &Painter, tex: &TextureHandle, rect: Rect, opacity: f32) {
    let sz = tex.size_vec2();
    if sz.x <= 0.0 || sz.y <= 0.0 {
        return;
    }
    let src_ar = sz.x / sz.y;
    let dst_ar = rect.width() / rect.height().max(1.0);
    let uv = if src_ar > dst_ar {
        let frac = dst_ar / src_ar;
        let pad = (1.0 - frac) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        let frac = src_ar / dst_ar;
        let pad = (1.0 - frac) * 0.5;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
    };
    p.image(tex.id(), rect, uv, alpha(Color32::WHITE, opacity));
}

/// Shows the entire cover artwork uncropped on a darkened copy if aspect ratios differ.
pub fn artwork_uncropped(p: &Painter, tex: &TextureHandle, rect: Rect, radius: f32, opacity: f32) {
    let sz = tex.size_vec2();
    if sz.x <= 0.0 || sz.y <= 0.0 {
        return;
    }
    let scale = (rect.width() / sz.x).min(rect.height() / sz.y);
    let w = sz.x * scale;
    let h = sz.y * scale;
    let clipped = p.with_clip_rect(rect);
    let full = rect;
    cover_crop(&clipped, tex, full, opacity);
    if w > rect.width() * 0.97 && h > rect.height() * 0.97 {
        return;
    }
    fill(p, rect, radius, alpha(SHELL, 0.72 * opacity));
    let fit = Rect::from_center_size(rect.center(), vec2(w, h));
    clipped.image(
        tex.id(),
        fit,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        alpha(Color32::WHITE, opacity),
    );
}

pub fn top_pill(p: &Painter, label: &str, progress: Option<f32>, bar_color: Color32) {
    let font = font_strong_small();
    let w = measure(p, label, &font) + 64.0;
    let h = if progress.is_some() { 66.0 } else { 54.0 };
    let rect = Rect::from_min_size(pos2((W - w) * 0.5, TOP), vec2(w, h));
    shadow(p, rect, 16.0, 10.0, 0.35);
    fill(p, rect, 16.0, alpha(SHELL, 0.92));
    stroke(p, rect, 16.0, 1.5, ink_alpha(0.16));
    p.text(
        pos2(rect.center().x, rect.min.y + 26.0),
        Align2::CENTER_CENTER,
        label,
        font,
        INK,
    );
    if let Some(prog) = progress {
        let track = Rect::from_min_size(pos2(rect.min.x + 32.0, rect.min.y + 50.0), vec2(w - 64.0, 6.0));
        fill(p, track, 3.0, ink_alpha(0.20));
        let fill_w = (track.width() * prog.clamp(0.0, 1.0)).max(6.0);
        fill(p, Rect::from_min_size(track.min, vec2(fill_w, 6.0)), 3.0, bar_color);
    }
}

pub fn lerp_rect(cur: &mut Option<Rect>, target: Rect, ease: f32) -> (Rect, bool) {
    let Some(r) = cur.as_mut() else {
        *cur = Some(target);
        return (target, false);
    };
    let mut moving = false;
    for (v, t) in [
        (&mut r.min.x, target.min.x),
        (&mut r.min.y, target.min.y),
        (&mut r.max.x, target.max.x),
        (&mut r.max.y, target.max.y),
    ] {
        *v += (t - *v) * ease;
        if (t - *v).abs() < 0.4 {
            *v = t;
        } else {
            moving = true;
        }
    }
    (*r, moving)
}

pub fn tab_icon(p: &Painter, tab: super::state::ConsoleTab, x: f32, y: f32, color: Color32) {
    use super::state::ConsoleTab;
    let w = 2.5;
    match tab {
        ConsoleTab::Favorites => star(p, x, y, 10.0, color, true),
        ConsoleTab::Games => {
            for dx in [-10.0, -3.0] {
                stroke(p, Rect::from_min_size(pos2(x + dx, y - 10.0), vec2(4.0, 20.0)), 1.0, 2.0, color);
            }
            p.line_segment([pos2(x + 5.0, y - 9.0), pos2(x + 10.0, y + 9.0)], Stroke::new(3.5, color));
        }
        ConsoleTab::Pcs => {
            // Monitor + tower icon
            stroke(p, Rect::from_min_size(pos2(x - 11.0, y - 8.0), vec2(17.0, 12.0)), 2.0, 2.0, color);
            hline(p, x - 6.0, x + 1.0, y + 8.0, 2.2, color);
            stroke(p, Rect::from_min_size(pos2(x + 8.0, y - 8.0), vec2(5.0, 16.0)), 1.5, 1.8, color);
        }
        ConsoleTab::Search => {
            stroke(p, Rect::from_min_size(pos2(x - 10.0, y - 10.0), vec2(16.0, 16.0)), 8.0, w, color);
            p.line_segment([pos2(x + 4.0, y + 4.0), pos2(x + 11.0, y + 11.0)], Stroke::new(w, color));
        }
        ConsoleTab::Settings => {
            stroke(p, Rect::from_min_size(pos2(x - 8.0, y - 8.0), vec2(16.0, 16.0)), 8.0, w, color);
            p.circle_filled(pos2(x, y), 3.0, color);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                p.line_segment(
                    [pos2(x + 8.0 * a.cos(), y + 8.0 * a.sin()), pos2(x + 10.5 * a.cos(), y + 10.5 * a.sin())],
                    Stroke::new(3.2, color),
                );
            }
        }
    }
}
