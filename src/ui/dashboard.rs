//! The Dashboard page: a hero "LIVE TRACE" panel (the real trackpad contact,
//! or an idle placeholder trace) beside a stacked DEVICE / MODE / TEMPLATES
//! instrument column, plus an entry-gesture legend footer. Ported from the
//! approved `scene_dashboard` comp (since-retired `peripheral_mock.rs`) into the
//! reusable `paint` vocabulary, reading the same live `Shared`/`samples`
//! data the old four-`theme::card` layout did.

use super::paint;
use crate::capture::DeviceStatus;
use crate::geom::{letterbox, Point};
use crate::mode::State;
use crate::recognizer::store::TemplateSample;
use crate::runtime::{RuntimeMsg, Shared};
use crate::ui::record::to_screen;
use eframe::egui;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Trackpad aspect ratio for letterboxing the hero's live-contact trace.
/// Mirrors `ui/record.rs`'s `TRACKPAD_ASPECT_FALLBACK` (not `pub`, so kept
/// as its own copy here) -- update both together if a real device maximum
/// changes it.
const TRACKPAD_ASPECT: f32 = 1.6;

/// Borrowed inputs `show` needs. All shared/immutable: no field here is
/// ever mutated directly, so `ProductApp::update` can hand these out of its
/// `&mut self` alongside the other pages' borrows with no conflicts.
pub struct Params<'a> {
    pub shared: &'a Arc<Mutex<Shared>>,
    pub tx: &'a Sender<RuntimeMsg>,
    pub samples: &'a [TemplateSample],
    /// The hero's live-trace path: normalized (0..1) trackpad points of the
    /// current or most-recent finger stroke, accumulated across frames by
    /// `ProductApp` (this page is per-frame stateless). Empty until the user
    /// has drawn something.
    pub trace: &'a [(f32, f32)],
    /// Whether a finger is on the pad right now -- the trace's leading "you
    /// are here" dot is drawn only while actively drawing, not on the frozen
    /// last-stroke shown after a lift.
    pub drawing: bool,
    /// Recent recognitions `(label, top score)`, newest last, for the feed
    /// band below the main row.
    pub recent: &'a [(String, f32)],
}

/// One frame of the Dashboard page. Reads `shared` fresh under a single
/// short lock up front -- unlike `overlay::show`, there's no nested
/// viewport call here to protect against, so one copy-and-drop before any
/// drawing starts is enough to keep the lock scope tight while still
/// showing this frame's real state/contacts. Unlike `ProductApp` itself,
/// this page carries no state across frames: everything below is derived
/// fresh from this one snapshot plus `params.samples`.
pub fn show(ui: &mut egui::Ui, params: Params) {
    let (state, paused, device, contacts, pad) = params
        .shared
        .lock()
        .map(|s| (s.state, s.paused, s.device, s.contacts.clone(), s.pad))
        .unwrap_or((State::Passthrough, false, DeviceStatus::Missing, Vec::new(), None));

    // The connected pad's real aspect (max_x / max_y), so the live trace is
    // drawn at the device's honest proportions -- falls back to the nominal
    // Magic Trackpad aspect until a device reports its maxima.
    let pad_aspect = pad
        .map(|(mx, my)| mx as f32 / my.max(1) as f32)
        .filter(|a| a.is_finite() && *a > 0.1)
        .unwrap_or(TRACKPAD_ASPECT);

    let full = ui.max_rect();
    let painter = ui.painter().clone();

    // Margins mirror `scene_dashboard`'s content inset (`RAIL_W + 32` /
    // window-right - 32 / `TOPBAR_H + 40`) but computed off `full` --
    // the shell (`ui::product::draw_shell`) already positions `full` past
    // the rail and topbar, so only the extra 16px top breathing room and
    // the 32px right margin need adding here.
    const RIGHT_MARGIN: f32 = 32.0;
    const TOP_PAD: f32 = 16.0;
    let x0 = full.left();
    let x1 = full.right() - RIGHT_MARGIN;
    let y0 = full.top() + TOP_PAD;
    let content_w = (x1 - x0).max(320.0);

    // The mock's fixed 600px hero beside a 972px-wide content area, kept
    // as a fraction of whatever width this window actually has rather than
    // a hardcoded pixel count -- at the mock's own 1100x720 reference size
    // this reduces to exactly 600, so the screenshot comparison lines up
    // pixel-for-pixel; at any other window size it scales down gracefully.
    const HERO_COL_GAP: f32 = 32.0;
    let hero_w = (content_w * (600.0 / 972.0)).max(280.0);
    let col_x0 = x0 + hero_w + HERO_COL_GAP;
    let col_w = (x1 - col_x0).max(200.0);

    let card_h: f32 = 152.0;
    // DEVICE is taller than MODE/TEMPLATES: unlike the mock (which never
    // shows the gesture note at all), the real card must fit the status
    // dot/label row *and* a wrapped `GESTURE_NOTE` line -- on every
    // `DeviceStatus`, not just `Missing` -- underneath it. Functional
    // fidelity to the old page (which showed that note unconditionally)
    // wins over matching the comp's exact column balance here.
    let device_h: f32 = 190.0;
    let gap: f32 = 20.0;
    let col_h = device_h + 2.0 * card_h + 2.0 * gap;

    // The hero is the page's centerpiece, so it grows to the full height of
    // the instrument column beside it rather than sitting in a fixed 360px box
    // with dead space above and below -- a bigger ink canvas that uses the
    // window instead of stranding it.
    let hero_h = col_h;
    let hero_rect = egui::Rect::from_min_size(egui::pos2(x0, y0), egui::vec2(hero_w, hero_h));
    draw_hero(&painter, hero_rect, params.trace, params.drawing, &contacts, pad_aspect);

    let device_rect = egui::Rect::from_min_size(egui::pos2(col_x0, y0), egui::vec2(col_w, device_h));
    let mode_rect = egui::Rect::from_min_size(egui::pos2(col_x0, y0 + device_h + gap), egui::vec2(col_w, card_h));
    let templates_rect = egui::Rect::from_min_size(
        egui::pos2(col_x0, y0 + device_h + gap + card_h + gap),
        egui::vec2(col_w, card_h),
    );

    device_card(ui, &painter, device_rect, device);
    mode_card(ui, &painter, mode_rect, state, paused, params.tx);
    templates_card(&painter, templates_rect, params.samples);

    let block_y1 = hero_rect.bottom().max(templates_rect.bottom());
    let feed_y = block_y1 + 28.0;
    draw_recent_feed(&painter, x0, x1, feed_y, params.recent);
    footer(&painter, x0, x1, feed_y + 96.0);
}

/// The recent-recognitions feed band below the main row: the last several
/// recognized symbols as chips (glyph + top score), newest first, so the
/// Dashboard's lower half earns its space and doubles as live tuning feedback
/// -- a rejected "?" reads in the warning color, a good score in amber.
fn draw_recent_feed(painter: &egui::Painter, x0: f32, x1: f32, y: f32, recent: &[(String, f32)]) {
    paint::micro_label(painter, egui::pos2(x0, y), "RECENT");
    let cy = y + 22.0;
    if recent.is_empty() {
        paint::draw_tracked_lt(
            painter,
            egui::pos2(x0, cy + 14.0),
            "No recognitions yet \u{2014} draw on the trackpad.",
            paint::fid(12.0, paint::bahn()),
            paint::TEXT_MUTED,
            0.3,
        );
        return;
    }
    let chip_w = 88.0;
    let chip_h = 54.0;
    let gap = 12.0;
    // Newest first (the accumulator pushes newest last), left to right, until
    // the row runs out of width.
    for (i, (glyph, score)) in recent.iter().rev().enumerate() {
        let cx = x0 + i as f32 * (chip_w + gap);
        if cx + chip_w > x1 {
            break;
        }
        let cr = egui::Rect::from_min_size(egui::pos2(cx, cy), egui::vec2(chip_w, chip_h));
        painter.add(egui::Shape::convex_polygon(paint::chamfer_uniform(cr, 6.0), paint::CARD_FILL, egui::Stroke::new(1.0, paint::CARD_BORDER)));
        let reject = glyph == "?";
        let gcol = if reject { paint::WARNING } else { paint::AMBER };
        painter.text(
            egui::pos2(cr.left() + 14.0, cr.center().y),
            egui::Align2::LEFT_CENTER,
            crate::ui::record::glyph_str(glyph),
            paint::fid(22.0, paint::bahn()),
            gcol,
        );
        painter.text(
            egui::pos2(cr.right() - 12.0, cr.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{score:.2}"),
            paint::fid(12.0, paint::mono()),
            paint::TEXT_MUTED,
        );
    }
}

/// The hero "LIVE TRACE" panel: the real finger path (`trace`, accumulated
/// across frames by `ProductApp`) rendered as glowing amber ink -- the actual
/// letter/gesture just drawn, kept on screen after the finger lifts. The lead
/// "you are here" dot shows only while `drawing`. Before anything has been
/// drawn the trace is empty and the panel shows an honest empty state (dot
/// grid + a faint prompt) rather than a synthetic placeholder that would read
/// as fake data next to `CONTACTS 0`.
fn draw_hero(painter: &egui::Painter, rect: egui::Rect, trace: &[(f32, f32)], drawing: bool, contacts: &[(u8, f32, f32)], pad_aspect: f32) {
    paint::draw_hero_card(painter, rect);
    paint::draw_tracked_lt(
        painter,
        egui::pos2(rect.left() + 22.0, rect.top() + 16.0),
        "LIVE TRACE",
        paint::fid(13.0, paint::bahn()),
        paint::TEXT_PRIMARY,
        1.0,
    );

    // The pad itself: the largest rect of the device's *real* aspect that fits
    // the panel, outlined with a rounded edge (echoing the Magic Trackpad's own
    // rounded corners) so the trace sits inside honest, visible bounds instead
    // of floating in the panel. The dot grid + trace live *inside* this rect,
    // mapped through the same `letterbox`/`to_screen` pair `record.rs` uses.
    let panel = rect.shrink2(egui::vec2(44.0, 56.0));
    let (bx, by, bw, bh) = letterbox(panel.width(), panel.height(), pad_aspect);
    let pad = egui::Rect::from_min_size(egui::pos2(panel.left() + bx, panel.top() + by), egui::vec2(bw, bh));
    paint::draw_dot_grid(painter, pad);
    painter.rect_stroke(pad, egui::Rounding::same(12.0), egui::Stroke::new(1.0, paint::AMBER_DIM));

    if trace.len() >= 2 {
        let pts: Vec<egui::Pos2> = trace.iter().map(|&(cx, cy)| to_screen(Point { x: cx, y: cy }, pad)).collect();
        paint::ink(painter, &pts, paint::AMBER, 2.4, drawing);
    } else {
        // Honest empty state: nothing drawn yet, so prompt rather than fake.
        paint::draw_tracked_center(
            painter,
            pad.center(),
            "DRAW ON THE TRACKPAD",
            paint::fid(11.0, paint::bahn()),
            paint::TEXT_MUTED,
            1.5,
        );
    }

    let ro_font = paint::fid(12.0, paint::mono());
    // Readout tracks the current finger when down, else the last trace point.
    let (x_txt, y_txt) = match (contacts.first(), trace.last()) {
        (Some(&(_, cx, cy)), _) => (format!("X {cx:.3}"), format!("Y {cy:.3}")),
        (None, Some(&(cx, cy))) => (format!("X {cx:.3}"), format!("Y {cy:.3}")),
        (None, None) => ("X --".to_owned(), "Y --".to_owned()),
    };
    painter.text(
        egui::pos2(rect.right() - 18.0, rect.top() + 18.0),
        egui::Align2::RIGHT_TOP,
        format!("CONTACTS {}", contacts.len()),
        ro_font.clone(),
        paint::MICRO_LABEL,
    );
    painter.text(egui::pos2(rect.left() + 18.0, rect.bottom() - 18.0), egui::Align2::LEFT_BOTTOM, x_txt, ro_font.clone(), paint::MICRO_LABEL);
    painter.text(egui::pos2(rect.right() - 18.0, rect.bottom() - 18.0), egui::Align2::RIGHT_BOTTOM, y_txt, ro_font, paint::MICRO_LABEL);
}

/// Shown on every `DeviceStatus`, not just `Missing`: a real Precision
/// Touchpad (Apple or not) is exactly the device Windows' own 3-/4-finger
/// gesture recognizer would otherwise fight with mid-handwriting -- the
/// `Missing` case is the one population that *can't* be interrupted by it
/// yet, so gating the note on that state alone would hide it from everyone
/// it's actually actionable for. (Only the driver hyperlink below is
/// `Missing`-only -- installing a driver is only ever actionable when
/// there's no Precision Touchpad to begin with.)
const GESTURE_NOTE: &str = "Set Windows 3-/4-finger gestures to \"Nothing\" (Settings > \
     Bluetooth & devices > Touchpad) so they don't interrupt handwriting.";

fn device_card(ui: &mut egui::Ui, painter: &egui::Painter, rect: egui::Rect, device: DeviceStatus) {
    paint::card_title(painter, rect, 12.0, "DEVICE");

    let (color, label, sub) = match device {
        DeviceStatus::AppleTrackpad => (paint::AMBER, "MAGIC TRACKPAD", "APPLE \u{00B7} MTP2"),
        DeviceStatus::OtherTouchpad => (paint::AMBER_DIM, "PRECISION TOUCHPAD", "UNTESTED"),
        DeviceStatus::Missing => (paint::WARNING, "NO TOUCHPAD", ""),
    };

    let y = rect.top() + 86.0;
    let dot_c = egui::pos2(rect.left() + 20.0, y);
    painter.circle_filled(dot_c, 4.0, color);
    painter.text(egui::pos2(dot_c.x + 12.0, y), egui::Align2::LEFT_CENTER, label, paint::fid(14.0, paint::bahn()), color);
    if !sub.is_empty() {
        painter.text(egui::pos2(rect.left() + 16.0, y + 27.0), egui::Align2::LEFT_CENTER, sub, paint::fid(12.0, paint::mono()), paint::TEXT_MUTED);
    }

    // Real egui widgets (hyperlink + wrapped label) placed inside the
    // painter-drawn card -- the "hybrid" pattern: chrome/typography via
    // `paint`'s painter helpers, genuine interaction/wrapping via a
    // `child_ui` clipped to the card so the note can't bleed past it.
    let note_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, y + 40.0),
        egui::pos2(rect.right() - 12.0, rect.bottom() - 10.0),
    );
    let mut note_ui = ui.child_ui_with_id_source(note_rect, egui::Layout::top_down(egui::Align::Min), "dash_device_note", None);
    note_ui.set_clip_rect(rect);
    note_ui.spacing_mut().item_spacing.y = 4.0;
    if matches!(device, DeviceStatus::Missing) {
        note_ui.hyperlink_to(
            egui::RichText::new("Install the mac-precision-touchpad driver").size(10.5),
            "https://github.com/imbushuo/mac-precision-touchpad",
        );
    }
    note_ui.add(egui::Label::new(egui::RichText::new(GESTURE_NOTE).size(9.0).color(paint::MICRO_LABEL)).wrap());
}

fn mode_card(ui: &mut egui::Ui, painter: &egui::Painter, rect: egui::Rect, state: State, paused: bool, tx: &Sender<RuntimeMsg>) {
    paint::card_title(painter, rect, 12.0, "MODE");

    let btn_top = rect.top() + 64.0;
    let btn_rect = egui::Rect::from_min_size(egui::pos2(rect.left() + 16.0, btn_top), egui::vec2(rect.width() - 32.0, 34.0));
    let mut btn_ui = ui.child_ui_with_id_source(btn_rect, egui::Layout::left_to_right(egui::Align::Min), "dash_mode_buttons", None);
    btn_ui.spacing_mut().item_spacing.x = 8.0;
    if paint::chamfer_button(&mut btn_ui, "dash_mode_hw", "HANDWRITING", state == State::Handwriting).clicked() {
        let _ = tx.send(RuntimeMsg::ToggleHandwriting);
    }
    if paint::chamfer_button(&mut btn_ui, "dash_mode_game", "GAME MODE", state == State::Game).clicked() {
        let _ = tx.send(RuntimeMsg::ToggleGame);
    }

    // Capture state, worded so it can't be misread as "this mode is active"
    // (the topbar pill already names the live mode): RUNNING vs PAUSED.
    let (status_color, status_text) = if paused { (paint::WARNING, "PAUSED") } else { (paint::AMBER, "RUNNING") };
    paint::draw_tracked_lt(
        painter,
        egui::pos2(rect.left() + 16.0, btn_top + 34.0 + 18.0),
        status_text,
        paint::fid(11.0, paint::bahn()),
        status_color,
        1.3,
    );
}

fn templates_card(painter: &egui::Painter, rect: egui::Rect, samples: &[TemplateSample]) {
    // "SYMBOLS", not "TEMPLATES": every other surface (Characters toolbar,
    // training health, the micro-label right below) says symbols -- one
    // vocabulary for the same concept.
    paint::card_title(painter, rect, 12.0, "SYMBOLS");
    let symbols: std::collections::HashSet<&str> = samples.iter().map(|s| s.label.as_str()).collect();
    painter.text(
        egui::pos2(rect.left() + 16.0, rect.top() + 50.0),
        egui::Align2::LEFT_TOP,
        symbols.len().to_string(),
        paint::fid(40.0, paint::mono()),
        paint::AMBER,
    );
    paint::micro_label(painter, egui::pos2(rect.left() + 16.0, rect.bottom() - 26.0), "TRAINED");
}

fn footer(painter: &egui::Painter, x0: f32, x1: f32, rule_y: f32) {
    painter.line_segment([egui::pos2(x0, rule_y), egui::pos2(x1, rule_y)], egui::Stroke::new(1.0, paint::CARD_BORDER));
    // "->" rather than U+2192: bahnschrift.ttf has no glyph for the Unicode
    // arrow (it renders as a tofu box); plain ASCII is guaranteed to exist.
    let text = "5-FINGER TAP -> HANDWRITING  \u{00B7}  5-FINGER SWIPE UP -> GAME  \u{00B7}  ESC EXITS";
    paint::draw_tracked_center(painter, egui::pos2((x0 + x1) / 2.0, rule_y + 20.0), text, paint::fid(10.5, paint::bahn()), paint::MICRO_LABEL, 1.3);
}
