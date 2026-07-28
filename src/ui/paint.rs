//! The shared "instrument-grade peripheral" drawing vocabulary: palette,
//! chamfered-polygon chrome, stacked-stroke glow, ink/letterform renderers,
//! background textures, tracked (letter-spaced) text, the five nav icons,
//! and the interactive widget helpers every page composes. Ported from the
//! approved design comps (the since-retired `peripheral_mock.rs` example)
//! into reusable form.
//!
//! Pure egui, no Windows dependency (like `record`'s core), so it builds on
//! any host and is reachable from the `ui_probe` screenshot example.

use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};
use std::ops::RangeInclusive;

// ---------------------------------------------------------------------
// Palette (exact values from the design brief).
// ---------------------------------------------------------------------

pub const WINDOW_BG: Color32 = Color32::from_rgb(0x08, 0x09, 0x0B);
pub const RAIL_BG: Color32 = Color32::from_rgb(0x0C, 0x0E, 0x11);
pub const CARD_FILL: Color32 = Color32::from_rgb(0x11, 0x14, 0x19);
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x1E, 0x24, 0x2C);
pub const BEVEL: Color32 = Color32::from_rgb(0x25, 0x2C, 0x36);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xD8, 0xDE, 0xE6);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6C, 0x76, 0x81);
pub const MICRO_LABEL: Color32 = Color32::from_rgb(0x8A, 0x94, 0xA0);
pub const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB4, 0x3C);
pub const AMBER_DIM: Color32 = Color32::from_rgb(0xB8, 0x7A, 0x1F);
pub const HATCH: Color32 = Color32::from_rgb(0x11, 0x15, 0x1A);
pub const DOT_GRID: Color32 = Color32::from_rgb(0x1A, 0x20, 0x29);
pub const WARNING: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);
// Unlit button/key fill -- slightly lighter than card_fill so inactive
// controls read as physical recesses inside a card, not the card itself.
pub const WELL_FILL: Color32 = Color32::from_rgb(0x14, 0x18, 0x1E);

// ---------------------------------------------------------------------
// Fonts.
// ---------------------------------------------------------------------

pub const FAM_BAHN: &str = "bahnschrift";
pub const FAM_MONO: &str = "cascadia";

fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}
pub fn bahn() -> FontFamily {
    family(FAM_BAHN)
}
pub fn mono() -> FontFamily {
    family(FAM_MONO)
}
pub fn fid(size: f32, fam: FontFamily) -> FontId {
    FontId::new(size, fam)
}
pub fn fid_heading() -> FontId {
    FontId::new(20.0, bahn())
}

// ---------------------------------------------------------------------
// Small math/drawing utilities.
// ---------------------------------------------------------------------

/// Deterministic pseudo-random value in [-1, 1] from an integer seed (tiny
/// xorshift-style hash) -- wobbles ink strokes so they read as hand-drawn
/// rather than perfect vector shapes, without pulling in the `rand` crate.
pub fn jitter(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(0x9E37_79B9);
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Points along an ellipse arc, `start_deg` to `end_deg` (may exceed
/// 0..360 to sweep "the long way round").
pub fn arc_points(cx: f32, cy: f32, rx: f32, ry: f32, start_deg: f32, end_deg: f32, n: usize) -> Vec<Pos2> {
    (0..=n)
        .map(|i| {
            let t = start_deg + (end_deg - start_deg) * (i as f32 / n as f32);
            let r = t.to_radians();
            egui::pos2(cx + rx * r.cos(), cy + ry * r.sin())
        })
        .collect()
}

/// The 8 vertices of `rect` with each corner cut at 45 degrees by the given
/// per-corner amount -- the "chamfered polygon" chrome used for every card/
/// button/chip/tile. Clockwise from just after the top-left cut.
pub fn chamfer_pts(rect: Rect, tl: f32, tr: f32, br: f32, bl: f32) -> Vec<Pos2> {
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    vec![
        egui::pos2(l + tl, t),
        egui::pos2(r - tr, t),
        egui::pos2(r, t + tr),
        egui::pos2(r, b - br),
        egui::pos2(r - br, b),
        egui::pos2(l + bl, b),
        egui::pos2(l, b - bl),
        egui::pos2(l, t + tl),
    ]
}
pub fn chamfer_uniform(rect: Rect, cut: f32) -> Vec<Pos2> {
    chamfer_pts(rect, cut, cut, cut, cut)
}

/// Fills+strokes a standard 8px-chamfered card, with an optional 1px bevel
/// highlight along the top edge (light catching the panel's top edge).
pub fn draw_card(painter: &Painter, rect: Rect, cut: f32, bevel: bool) {
    let pts = chamfer_uniform(rect, cut);
    painter.add(Shape::convex_polygon(pts, CARD_FILL, Stroke::new(1.0, CARD_BORDER)));
    if bevel {
        painter.line_segment(
            [egui::pos2(rect.left() + cut + 1.0, rect.top() + 1.0), egui::pos2(rect.right() - cut - 1.0, rect.top() + 1.0)],
            Stroke::new(1.0, BEVEL),
        );
    }
}

/// The hero panel's asymmetric chamfer: a large "signature" cut on TL/BR,
/// a smaller one (matching the standard card cut) on TR/BL. Both feed the
/// bevel-highlight offsets below too, so the two can never drift apart.
pub fn draw_hero_card(painter: &Painter, rect: Rect) {
    let cut_major = 26.0;
    let cut_minor = 12.0;
    let pts = chamfer_pts(rect, cut_major, cut_minor, cut_major, cut_minor);
    painter.add(Shape::convex_polygon(pts, CARD_FILL, Stroke::new(1.0, CARD_BORDER)));
    painter.line_segment(
        [egui::pos2(rect.left() + cut_major + 1.0, rect.top() + 1.0), egui::pos2(rect.right() - cut_minor - 1.0, rect.top() + 1.0)],
        Stroke::new(1.0, BEVEL),
    );
}

// ---- Glow: egui has no blur, so fake it with layered translucent passes. ----

pub const GLOW_PASSES: [(f32, u8); 3] = [(7.0, 18), (5.0, 40), (3.0, 90)];

pub fn glow_color(base: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha)
}

pub fn draw_glow_polyline(painter: &Painter, points: &[Pos2], color: Color32, core_width: f32) {
    for &(w, a) in &GLOW_PASSES {
        painter.add(Shape::line(points.to_vec(), Stroke::new(w, glow_color(color, a))));
    }
    painter.add(Shape::line(points.to_vec(), Stroke::new(core_width, color)));
}

pub fn draw_glow_closed(painter: &Painter, points: &[Pos2], color: Color32, core_width: f32) {
    for &(w, a) in &GLOW_PASSES {
        painter.add(Shape::closed_line(points.to_vec(), Stroke::new(w, glow_color(color, a))));
    }
    painter.add(Shape::closed_line(points.to_vec(), Stroke::new(core_width, color)));
}

pub fn draw_glow_dot(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    for &(w, a) in &GLOW_PASSES {
        painter.circle_filled(center, radius + w, glow_color(color, a));
    }
    painter.circle_filled(center, radius, color);
}

// A tight, low-spread glow for small chrome -- the 26px nav-rail icons and
// the rail's status dot. `GLOW_PASSES`' 7px spread is tuned for the big hero
// trace; on a 26px icon it swamps the ~1.5px strokes into an unreadable amber
// blob (the "muddied, can't see anything" the active icon showed), so small
// elements get this thinner ramp instead. Readability outranks style
// (design spec §9).
pub const ICON_GLOW_PASSES: [(f32, u8); 2] = [(2.6, 26), (1.6, 64)];

pub fn draw_glow_closed_thin(painter: &Painter, points: &[Pos2], color: Color32, core_width: f32) {
    for &(w, a) in &ICON_GLOW_PASSES {
        painter.add(Shape::closed_line(points.to_vec(), Stroke::new(w, glow_color(color, a))));
    }
    painter.add(Shape::closed_line(points.to_vec(), Stroke::new(core_width, color)));
}

pub fn draw_glow_dot_thin(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    for &(w, a) in &ICON_GLOW_PASSES {
        painter.circle_filled(center, radius + w, glow_color(color, a));
    }
    painter.circle_filled(center, radius, color);
}

// A wider, softer ramp than GLOW_PASSES (which is tuned for thin lines) --
// used only for the trace's leading dot so it visibly out-glows the line
// it sits on.
pub const LEAD_GLOW_PASSES: [(f32, u8); 4] = [(16.0, 10), (11.0, 20), (7.0, 42), (4.0, 85)];

/// The live trace's leading dot -- larger, brighter, and with its own wider
/// glow than a normal glow dot, plus a hot near-white core, so it reads
/// unmistakably as "the finger is here right now" rather than just the last
/// vertex on the line.
pub fn draw_lead_dot(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    for &(w, a) in &LEAD_GLOW_PASSES {
        painter.circle_filled(center, radius + w, glow_color(color, a));
    }
    painter.circle_filled(center, radius, color);
    painter.circle_filled(center, radius * 0.42, Color32::from_rgb(0xFF, 0xEC, 0xCC));
}

/// Open polyline, glowing only when `glow` is set -- shared by icon strokes
/// which are amber+glowing when active, plain muted grey when not. Icons are
/// small (26px), so the glow uses the tight `ICON_GLOW_PASSES` ramp rather
/// than the hero-tuned `GLOW_PASSES`, which would smear a small icon.
pub fn stroke_path(painter: &Painter, pts: &[Pos2], color: Color32, width: f32, glow: bool) {
    if glow {
        for &(w, a) in &ICON_GLOW_PASSES {
            painter.add(Shape::line(pts.to_vec(), Stroke::new(w, glow_color(color, a))));
        }
        painter.add(Shape::line(pts.to_vec(), Stroke::new(width, color)));
    } else {
        painter.add(Shape::line(pts.to_vec(), Stroke::new(width, color)));
    }
}

// ---- Background textures. ----

/// Faint 45-degree hatch, ~7px true perpendicular spacing. Drawn once across
/// the full window *before* the rail/cards, so it only shows through in the
/// negative space between them (per the brief: "on the window background
/// only").
pub fn draw_hatch(painter: &Painter, rect: Rect) {
    draw_hatch_alpha(painter, rect, 255);
}
pub fn draw_hatch_alpha(painter: &Painter, rect: Rect, alpha: u8) {
    let step = 7.0 * std::f32::consts::SQRT_2;
    let color = glow_color(HATCH, alpha);
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x + rect.height(), rect.bottom())], Stroke::new(1.0, color));
        x += step;
    }
}

/// 14px dot grid inside trace/preview panels.
pub fn draw_dot_grid(painter: &Painter, rect: Rect) {
    let spacing = 14.0;
    let mut y = rect.top() + spacing * 0.5;
    while y < rect.bottom() {
        let mut x = rect.left() + spacing * 0.5;
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), 1.0, DOT_GRID);
            x += spacing;
        }
        y += spacing;
    }
}

// ---- Tracked (letter-spaced) text: egui has no tracking API, so simulate
// it by drawing each character separately with extra advance. ----

pub fn tracked_width(painter: &Painter, text: &str, font: &FontId, tracking: f32) -> f32 {
    let n = text.chars().count();
    let mut total = 0.0;
    for (i, ch) in text.chars().enumerate() {
        let g = painter.layout_no_wrap(ch.to_string(), font.clone(), Color32::WHITE);
        total += g.size().x;
        if i + 1 < n {
            total += tracking;
        }
    }
    total
}

/// Font ascent+descent probe, used to convert a vertical-center request into
/// a top-left draw origin for the per-character draw loop below.
pub fn line_height(painter: &Painter, font: &FontId) -> f32 {
    painter.layout_no_wrap("Hg".to_owned(), font.clone(), Color32::WHITE).size().y
}

pub fn draw_tracked_lt(painter: &Painter, top_left: Pos2, text: &str, font: FontId, color: Color32, tracking: f32) -> f32 {
    let mut x = top_left.x;
    for ch in text.chars() {
        let r = painter.text(egui::pos2(x, top_left.y), Align2::LEFT_TOP, ch.to_string(), font.clone(), color);
        x += r.width() + tracking;
    }
    x - tracking
}
pub fn draw_tracked_lc(painter: &Painter, left_x: f32, cy: f32, text: &str, font: FontId, color: Color32, tracking: f32) -> f32 {
    let h = line_height(painter, &font);
    draw_tracked_lt(painter, egui::pos2(left_x, cy - h / 2.0), text, font, color, tracking)
}
pub fn draw_tracked_right_center(painter: &Painter, right_x: f32, cy: f32, text: &str, font: FontId, color: Color32, tracking: f32) {
    let w = tracked_width(painter, text, &font, tracking);
    let h = line_height(painter, &font);
    draw_tracked_lt(painter, egui::pos2(right_x - w, cy - h / 2.0), text, font, color, tracking);
}
pub fn draw_tracked_center(painter: &Painter, center: Pos2, text: &str, font: FontId, color: Color32, tracking: f32) {
    let w = tracked_width(painter, text, &font, tracking);
    let h = line_height(painter, &font);
    draw_tracked_lt(painter, egui::pos2(center.x - w / 2.0, center.y - h / 2.0), text, font, color, tracking);
}

/// Faux-bold tracked-center text: draws the string several times at
/// sub-pixel offsets so a regular-weight glyph reads as a heavier stroke.
/// No bold weight is loaded for either font family, but a dark label on a
/// bright saturated fill (e.g. a lit key cap) needs one -- at small sizes a
/// bright surround optically eats into thin dark strokes (irradiation),
/// so the plain-weight glyph all but disappears; thickening it here is
/// cheaper and more reliable than trying to out-run that with color alone.
pub fn draw_tracked_center_bold(painter: &Painter, center: Pos2, text: &str, font: FontId, color: Color32, tracking: f32) {
    const OFFSETS: [(f32, f32); 5] = [(0.0, 0.0), (-0.6, 0.0), (0.6, 0.0), (0.0, -0.6), (0.0, 0.6)];
    for (dx, dy) in OFFSETS {
        draw_tracked_center(painter, center + egui::vec2(dx, dy), text, font.clone(), color, tracking);
    }
}

// ---------------------------------------------------------------------
// Rail geometry -- shared by `nav_rail` and every page that lays content
// out beside it (same values the approved design comp used).
// ---------------------------------------------------------------------

pub const RAIL_W: f32 = 64.0;
pub const TOPBAR_H: f32 = 64.0;
pub const RAIL_ICON_TOP: f32 = 96.0;
pub const RAIL_SLOT_H: f32 = 64.0;

// ---------------------------------------------------------------------
// Ink: the shared stroke renderer for the live trace, char tiles, the
// record modal, and the overlay glyph.
// ---------------------------------------------------------------------

/// The shared stroke renderer: a glowing amber polyline, plus a hot leading
/// dot at the last point when `lead` (the live finger's "you are here").
pub fn ink(painter: &Painter, pts: &[Pos2], color: Color32, width: f32, lead: bool) {
    if pts.len() >= 2 {
        draw_glow_polyline(painter, pts, color, width);
    }
    if lead {
        if let Some(&last) = pts.last() {
            draw_lead_dot(painter, last, width * 2.2, color);
        }
    }
}

// ---------------------------------------------------------------------
// Hand-drawn ink letterforms (a..h), unit square (0..1, y-down). a/b/c/d
// share one bowl+stem vocabulary (closed ellipse bowl, stem crossing its
// edge so it reads as one connected shape); e/f/g/h reuse the same bowl/
// stem primitives so the whole set stays visually consistent. Ported from
// the retired design comp.
// ---------------------------------------------------------------------

pub fn letter_paths(ch: char) -> Vec<Vec<Pos2>> {
    let bowl_rx = 0.20;
    let bowl_ry = 0.18;
    let bowl_cy = 0.64;
    let u = |pts: &[(f32, f32)]| pts.iter().map(|&(x, y)| egui::pos2(x, y)).collect::<Vec<_>>();
    match ch {
        'a' => {
            let stem_x = 0.68;
            let bowl_cx = stem_x - bowl_rx * 0.95;
            vec![arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 0.0, 360.0, 14), u(&[(stem_x, 0.40), (stem_x, 0.82)])]
        }
        'b' => {
            let stem_x = 0.30;
            let bowl_cx = stem_x + bowl_rx * 0.95;
            vec![u(&[(stem_x, 0.16), (stem_x, 0.82)]), arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 0.0, 360.0, 14)]
        }
        'c' => {
            let bowl_cx = 0.48;
            vec![arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 34.0, 326.0, 12)]
        }
        'd' => {
            let stem_x = 0.70;
            let bowl_cx = stem_x - bowl_rx * 0.95;
            vec![u(&[(stem_x, 0.16), (stem_x, 0.82)]), arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 0.0, 360.0, 14)]
        }
        'e' => {
            // One continuous stroke, the way a hand actually draws an "e":
            // a horizontal crossbar, then from the bar's right end (which
            // coincides with the bowl's 0-degree/east point) sweep counter-
            // clockwise -- up over the top, around the left side, down
            // through the bottom -- ending at an open tail in the lower
            // right.
            let bowl_cx = 0.46;
            let bar_l = egui::pos2(bowl_cx - bowl_rx * 0.90, bowl_cy);
            let bar_r = egui::pos2(bowl_cx + bowl_rx, bowl_cy);
            let mut pts = vec![bar_l, bar_r];
            // Skip the arc's first sample: it's numerically identical to
            // bar_r (both are the bowl's 0-degree point).
            pts.extend(arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 360.0, 45.0, 18).into_iter().skip(1));
            vec![pts]
        }
        'f' => {
            let stem_x = 0.42;
            vec![
                arc_points(stem_x + 0.11, 0.24, 0.11, 0.09, 160.0, 280.0, 10),
                u(&[(stem_x, 0.20), (stem_x, 0.82)]),
                u(&[(0.28, 0.50), (0.58, 0.50)]),
            ]
        }
        'g' => {
            let stem_x = 0.66;
            let bowl_cx = stem_x - bowl_rx * 0.95;
            vec![
                arc_points(bowl_cx, bowl_cy, bowl_rx, bowl_ry, 0.0, 360.0, 14),
                u(&[(stem_x, 0.40), (stem_x, 0.92), (stem_x - 0.16, 1.00)]),
            ]
        }
        'h' => vec![u(&[(0.28, 0.16), (0.28, 0.82)]), arc_points(0.46, 0.52, 0.18, 0.14, 180.0, 360.0, 10), u(&[(0.64, 0.52), (0.64, 0.82)])],
        _ => vec![],
    }
}

/// Paints a wobbled, glowing amber letterform into `rect`. The letterform
/// coordinates are defined in a 0..1 *square*, so the drawing area here is
/// forced square too (centered in `rect`, sized off the shorter side) --
/// otherwise a wide/short `rect` (e.g. a grid tile) stretches round bowls
/// into flattened lens/eye shapes and the letters stop being legible.
pub fn draw_letter_glow(painter: &Painter, rect: Rect, ch: char, color: Color32, width: f32, seed_base: u32) {
    let side = rect.width().min(rect.height()) * 0.64;
    let inner = Rect::from_center_size(rect.center(), egui::vec2(side, side));
    for (si, path) in letter_paths(ch).iter().enumerate() {
        let mut pts = Vec::with_capacity(path.len());
        for (pi, p) in path.iter().enumerate() {
            let seed = seed_base.wrapping_add(si as u32 * 1000 + pi as u32);
            let jx = jitter(seed * 2 + 1) * 0.014;
            let jy = jitter(seed * 2 + 2) * 0.014;
            let x = inner.left() + (p.x + jx) * inner.width();
            let y = inner.top() + (p.y + jy) * inner.height();
            pts.push(egui::pos2(x, y));
        }
        if pts.len() >= 2 {
            draw_glow_polyline(painter, &pts, color, width);
        }
        for &p in &pts {
            painter.circle_filled(p, width * 0.5, color);
        }
    }
}

/// The hero panel's live-trace: a genuinely 2D pen path (a "2:3" Lissajous
/// skeleton plus secondary wobble terms, an uneven size envelope, and
/// per-point jitter) so it reverses direction in both axes, crosses its own
/// line several times, and covers the panel in x *and* y -- what makes it
/// read as "a finger moved here" rather than "a value over time". Ported
/// from the retired design comp.
pub fn ink_trace_points(rect: Rect, n: usize, seed: u32) -> Vec<Pos2> {
    let m = rect.shrink2(egui::vec2(rect.width() * 0.09, rect.height() * 0.12));
    let cx = m.center().x - m.width() * 0.04;
    let cy = m.center().y;
    let rx = m.width() * 0.44;
    let ry = m.height() * 0.44;

    (0..n)
        .map(|i| {
            let t = i as f32 / (n - 1) as f32;
            let a = t * std::f32::consts::TAU;

            let envelope = 0.68 + 0.20 * (t * 4.3 + 0.6).sin() + 0.12 * (t * 7.1 + 2.2).sin();
            let settle = (1.0 - 0.42 * ((t - 0.80).max(0.0) / 0.20).min(1.0)).max(0.0);
            let amp = envelope * settle;

            let x_sig = (a * 2.0 + 0.4).sin() * 0.78 + (a * 5.0 + 2.1).sin() * 0.22;
            let y_sig = (a * 3.0 + 1.3).sin() * 0.74 + (a * 4.0 + 0.2).sin() * 0.26;
            let drift = (t - 0.5) * 0.20;

            let jx = jitter(seed + i as u32 * 7) * 2.6;
            let jy = jitter(seed + i as u32 * 13 + 500) * 2.6;

            let x = cx + rx * (x_sig * amp + drift) + jx;
            let y = cy + ry * y_sig * amp + jy;
            egui::pos2(x, y)
        })
        .collect()
}

// ---------------------------------------------------------------------
// Icon rail -- 5 hand-drawn vector icons (Painter lines/arcs/circles only,
// no icon font/assets). Ported from the retired design comp.
// ---------------------------------------------------------------------

pub fn icon_dashboard(painter: &Painter, rect: Rect, color: Color32, glow: bool) {
    let cx = rect.center().x;
    let cy = rect.center().y + rect.height() * 0.10;
    let r = rect.width() * 0.42;
    let arc = arc_points(cx, cy, r, r, 135.0, 405.0, 20);
    stroke_path(painter, &arc, color, 2.0, glow);
    let needle_deg: f32 = 300.0;
    let nr = needle_deg.to_radians();
    let needle = vec![egui::pos2(cx, cy), egui::pos2(cx + r * 0.72 * nr.cos(), cy + r * 0.72 * nr.sin())];
    stroke_path(painter, &needle, color, 2.0, glow);
    painter.circle_filled(egui::pos2(cx, cy), 1.8, color);
}

pub fn icon_characters(painter: &Painter, rect: Rect, color: Color32, glow: bool) {
    let m = |ux: f32, uy: f32| egui::pos2(rect.left() + ux * rect.width(), rect.top() + uy * rect.height());
    let pts = vec![m(0.5, 0.06), m(0.74, 0.52), m(0.62, 0.96), m(0.38, 0.96), m(0.26, 0.52)];
    if glow {
        draw_glow_closed_thin(painter, &pts, color, 1.6);
    } else {
        painter.add(Shape::closed_line(pts, Stroke::new(1.5, color)));
    }
    let slit = vec![m(0.5, 0.16), m(0.5, 0.62)];
    stroke_path(painter, &slit, color, 1.3, glow);
}

pub fn icon_gestures(painter: &Painter, rect: Rect, color: Color32, glow: bool) {
    let p1 = egui::pos2(rect.left() + 0.30 * rect.width(), rect.top() + 0.26 * rect.height());
    let p2 = egui::pos2(rect.left() + 0.72 * rect.width(), rect.top() + 0.74 * rect.height());
    for &p in &[p1, p2] {
        let trail = arc_points(p.x - 0.16 * rect.width(), p.y - 0.04 * rect.height(), 0.20 * rect.width(), 0.16 * rect.height(), 195.0, 330.0, 10);
        stroke_path(painter, &trail, color, 1.6, glow);
        if glow {
            draw_glow_dot_thin(painter, p, 3.0, color);
        } else {
            painter.circle_filled(p, 2.8, color);
        }
    }
}

pub fn icon_gamemode(painter: &Painter, rect: Rect, color: Color32, glow: bool) {
    let cx = rect.center().x;
    let cy = rect.center().y;
    let arm = rect.width() * 0.15;
    let len = rect.width() * 0.44;
    let d = [
        (-arm, -len), (arm, -len), (arm, -arm), (len, -arm), (len, arm), (arm, arm),
        (arm, len), (-arm, len), (-arm, arm), (-len, arm), (-len, -arm), (-arm, -arm),
    ];
    let pts: Vec<Pos2> = d.iter().map(|&(dx, dy)| egui::pos2(cx + dx, cy + dy)).collect();
    if glow {
        draw_glow_closed_thin(painter, &pts, color, 1.5);
    } else {
        painter.add(Shape::closed_line(pts, Stroke::new(1.4, color)));
    }
}

pub fn icon_settings(painter: &Painter, rect: Rect, color: Color32, glow: bool) {
    let x0 = rect.left() + 0.20 * rect.width();
    let x1 = rect.right() - 0.20 * rect.width();
    let rows: [(f32, f32); 3] = [(0.28, 0.28), (0.52, 0.70), (0.76, 0.46)];
    for (ty, kt) in rows {
        let y = rect.top() + ty * rect.height();
        painter.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], Stroke::new(1.3, color));
        let kx = x0 + (x1 - x0) * kt;
        if glow {
            draw_glow_dot_thin(painter, egui::pos2(kx, y), 2.2, color);
        } else {
            painter.circle_filled(egui::pos2(kx, y), 2.0, color);
        }
    }
}

/// Dispatches to one of the five nav icons by rail slot index.
pub fn nav_icon(painter: &Painter, idx: usize, rect: Rect, color: Color32, glow: bool) {
    match idx {
        0 => icon_dashboard(painter, rect, color, glow),
        1 => icon_characters(painter, rect, color, glow),
        2 => icon_gestures(painter, rect, color, glow),
        3 => icon_gamemode(painter, rect, color, glow),
        4 => icon_settings(painter, rect, color, glow),
        _ => {}
    }
}

// ---------------------------------------------------------------------
// Interactive widget helpers -- the pieces every page composes.
// ---------------------------------------------------------------------

/// 11px uppercase tracked micro-label (small caption over a value/control).
pub fn micro_label(painter: &Painter, top_left: Pos2, text: &str) {
    draw_tracked_lt(painter, top_left, &text.to_uppercase(), fid(11.0, bahn()), MICRO_LABEL, 1.3);
}

/// Draws a standard `cut`-chamfered card plus its 13px tracked uppercase
/// title -- generalized from the retired comp's `card_title_at`
/// to take the cut so 8px cards and 12px char tiles can share it.
pub fn card_title(painter: &Painter, rect: Rect, cut: f32, title: &str) {
    draw_card(painter, rect, cut, true);
    draw_tracked_lt(painter, egui::pos2(rect.left() + 16.0, rect.top() + 12.0), &title.to_uppercase(), fid(13.0, bahn()), TEXT_PRIMARY, 1.0);
}

/// A chamfered button sized to its label: amber fill + glow + dark label
/// when `active`, else `WELL_FILL` + muted label with a border that
/// brightens on hover. `id_salt` gives the widget a stable id independent
/// of allocation order (so it behaves correctly inside loops/conditionals).
pub fn chamfer_button(ui: &mut Ui, id_salt: &str, label: &str, active: bool) -> Response {
    chamfer_button_sized(ui, id_salt, label, active, 34.0, 11.5)
}

/// `chamfer_button` with an explicit height and label font size, for compact
/// buttons in dense layouts (e.g. the Characters tiles' REC/DEL). The chamfer
/// cut and horizontal padding scale down with the height so a short button
/// doesn't look like a full-size one that was merely squashed.
pub fn chamfer_button_sized(ui: &mut Ui, id_salt: &str, label: &str, active: bool, height: f32, font_size: f32) -> Response {
    let font = fid(font_size, bahn());
    let pad_x = (height * 0.9).max(12.0);
    let cut = (height * 0.18).clamp(3.0, 6.0);
    let text_w = tracked_width(ui.painter(), &label.to_uppercase(), &font, 1.0);
    let size = egui::vec2(text_w + pad_x, height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, ui.id().with(id_salt), Sense::click());
    let pts = chamfer_uniform(rect, cut);
    let p = ui.painter();
    if active {
        p.add(Shape::convex_polygon(pts.clone(), AMBER, Stroke::new(1.0, AMBER)));
        for &(w, a) in &GLOW_PASSES {
            p.add(Shape::closed_line(pts.clone(), Stroke::new(w, glow_color(AMBER, a))));
        }
        draw_tracked_center(p, rect.center(), &label.to_uppercase(), font, WINDOW_BG, 1.0);
    } else {
        let border = if resp.hovered() { AMBER_DIM } else { CARD_BORDER };
        p.add(Shape::convex_polygon(pts, WELL_FILL, Stroke::new(1.0, border)));
        draw_tracked_center(p, rect.center(), &label.to_uppercase(), font, TEXT_MUTED, 1.0);
    }
    resp
}

/// The topbar mode badge (ported from the retired comp's `draw_topbar`
/// chip body): a glowing amber outline + label when
/// `live`, else a plain muted outline.
pub fn chip(painter: &Painter, rect: Rect, label: &str, live: bool) {
    let pts = chamfer_uniform(rect, 6.0);
    if live {
        draw_glow_closed(painter, &pts, AMBER, 1.2);
    } else {
        painter.add(Shape::closed_line(pts, Stroke::new(1.0, CARD_BORDER)));
    }
    let color = if live { AMBER } else { TEXT_MUTED };
    draw_tracked_center(painter, rect.center(), &label.to_uppercase(), fid(11.0, bahn()), color, 1.5);
}

/// A chamfered 4px key cap (ported from the retired comp's
/// `draw_overlay_key`): amber + glow + bold dark label when
/// `held`, else `WELL_FILL` + `AMBER_DIM` label.
pub fn key_cap(painter: &Painter, rect: Rect, label: &str, held: bool) {
    let pts = chamfer_uniform(rect, 4.0);
    let font = fid(13.0, mono());
    if held {
        painter.add(Shape::convex_polygon(pts.clone(), AMBER, Stroke::new(1.0, AMBER)));
        for &(w, a) in &GLOW_PASSES {
            painter.add(Shape::closed_line(pts.clone(), Stroke::new(w * 0.6, glow_color(AMBER, a))));
        }
        draw_tracked_center_bold(painter, rect.center(), label, font, WINDOW_BG, 0.5);
    } else {
        painter.add(Shape::convex_polygon(pts, WELL_FILL, Stroke::new(1.0, CARD_BORDER)));
        draw_tracked_center(painter, rect.center(), label, font, AMBER_DIM, 0.5);
    }
}

/// A chamfered slider: click/drag along the track sets `value`. Returns
/// whether `value` changed this frame. The custom form control the config
/// pages use in place of egui's rounded `Slider` (design spec §8). `id_salt`
/// gives the widget a stable id so drag state survives across frames
/// regardless of allocation order.
pub fn chamfer_slider(ui: &mut Ui, id_salt: &str, value: &mut f32, range: RangeInclusive<f32>, label: &str) -> bool {
    let full = egui::vec2(ui.available_width().min(320.0), 40.0);
    let (rect, _) = ui.allocate_exact_size(full, Sense::hover());
    let resp = ui.interact(rect, ui.id().with(id_salt), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let track = Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 4.0), egui::vec2(rect.width() - 64.0, 8.0));
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let next = lo + t * (hi - lo);
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            changed = true;
        }
    }
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let knob_x = track.left() + t * track.width();
    let p = ui.painter();
    p.add(Shape::convex_polygon(chamfer_uniform(track, 3.0), WELL_FILL, Stroke::new(1.0, CARD_BORDER)));
    let fill = Rect::from_min_max(track.min, egui::pos2(knob_x, track.max.y));
    p.add(Shape::convex_polygon(chamfer_uniform(fill, 3.0), AMBER_DIM, Stroke::NONE));
    draw_glow_dot(p, egui::pos2(knob_x, track.center().y), 5.0, AMBER);
    p.text(egui::pos2(rect.right(), rect.center().y), Align2::RIGHT_CENTER, format!("{value:.2}"), fid(12.0, mono()), TEXT_PRIMARY);
    micro_label(p, egui::pos2(rect.left(), rect.top() - 2.0), label);
    changed
}

/// Draws the 64px nav rail (ported from the retired comp's
/// `draw_icon_rail`: background, right border, five icons with
/// the active one amber+glow plus its amber active-bar, and the foot dot)
/// and returns the slot index clicked this frame, if any.
/// Hover labels for the five rail icons -- the glyphs are only guessable after
/// visiting each tab, so a tooltip names them. Order matches `nav_icon`.
pub const NAV_LABELS: [&str; 5] = ["Dashboard", "Characters", "Gestures", "Game Mode", "Settings"];

pub fn nav_rail(ui: &mut Ui, win_h: f32, active: usize) -> Option<usize> {
    let painter = ui.painter().clone();

    let rail_rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(RAIL_W, win_h));
    painter.rect_filled(rail_rect, 0.0, RAIL_BG);
    painter.line_segment([egui::pos2(RAIL_W, 0.0), egui::pos2(RAIL_W, win_h)], Stroke::new(1.0, CARD_BORDER));

    let mut clicked = None;
    for i in 0..5 {
        let slot_top = RAIL_ICON_TOP + i as f32 * RAIL_SLOT_H;
        let slot = Rect::from_min_size(egui::pos2(0.0, slot_top), egui::vec2(RAIL_W, RAIL_SLOT_H));
        let is_active = i == active;
        if is_active {
            painter.rect_filled(Rect::from_min_size(slot.min, egui::vec2(3.0, slot.height())), 0.0, AMBER);
        }
        let icon_rect = Rect::from_center_size(slot.center(), egui::vec2(26.0, 26.0));
        let color = if is_active { AMBER } else { TEXT_MUTED };
        nav_icon(&painter, i, icon_rect, color, is_active);

        let resp = ui
            .interact(slot, ui.id().with(("nav_rail", i)), Sense::click())
            .on_hover_text(NAV_LABELS[i]);
        if resp.clicked() {
            clicked = Some(i);
        }
    }

    draw_glow_dot_thin(&painter, egui::pos2(RAIL_W / 2.0, win_h - 32.0), 3.0, AMBER);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn chamfer_pts_cuts_each_corner() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(100.0, 60.0));
        let pts = chamfer_pts(rect, 8.0, 8.0, 8.0, 8.0);
        // Eight vertices, two per corner, clockwise from just after the TL cut.
        assert_eq!(pts.len(), 8);
        assert_eq!(pts[0], pos2(8.0, 0.0)); // top edge starts one cut in from the left
        assert_eq!(pts[1], pos2(92.0, 0.0)); // ...and ends one cut short of the right
        assert_eq!(pts[7], pos2(0.0, 8.0)); // left edge ends one cut down from the top
        // No vertex sits exactly on a corner (every corner is cut).
        for c in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()] {
            assert!(pts.iter().all(|p| *p != c), "corner {c:?} was not chamfered");
        }
    }
}
