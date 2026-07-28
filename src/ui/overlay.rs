//! The click-through HUD: a small always-on-top, mouse-passthrough viewport
//! showing the current mode badge plus (mode-dependent) the last recognized
//! glyph or the game keys currently held. Purely a read-only mirror of
//! `runtime::Shared` -- nothing here ever sends a `RuntimeMsg`.
//!
//! `show` takes a pre-extracted [`Snapshot`] rather than `&runtime::Shared`
//! directly: `show_viewport_immediate` (below) pumps a nested platform
//! event loop while its content closure runs, so holding the `Shared` mutex
//! anywhere near that call would risk blocking the runtime thread (which
//! writes `Shared` on every capture-event tick) for however long that
//! nested loop takes. The caller (`ProductApp::update`) copies the three
//! fields out under one short lock instead; this module never touches the
//! mutex at all.
//!
//! `paint` (the badge content) and `preview` (the `ui_probe` screenshot
//! harness's stand-in for it) share one set of drawing helpers below --
//! `draw_badge_shell`/`handwriting_badge_content`/`game_badge_content`/
//! `draw_key_row`/`draw_glyph`/`draw_glyph_text_glow` -- so the real overlay
//! and its screenshot can never drift apart.

use super::paint;
use crate::action::vk_name;
use crate::config::{Corner, OverlayConfig};
use crate::mode::State;
use eframe::egui::{self, Color32};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How long the overlay lingers, fading to nothing, after `state` drops
/// back to `Passthrough` -- long enough that the last glyph or key release
/// actually registers, short enough to be gone well before the next
/// gesture starts.
const FADE_OUT: Duration = Duration::from_millis(600);
/// How long a single recognized glyph stays fully visible before fading.
const GLYPH_FADE: Duration = Duration::from_secs(1);

const MARGIN: f32 = 24.0;

/// Single-badge reference size at `cfg.scale == 1.0` -- matches one badge
/// of the approved `scene_overlay` two-up design comp (the since-retired
/// `peripheral_mock.rs` example), which is what the design was approved
/// against. Big enough for the large glowing glyph/key-cap row the badge
/// look needs (the old 200x84 plain-text window was too small for it), but
/// still a small HUD element meant to float over a game, not a window.
const BADGE_W: f32 = 240.0;
const BADGE_H: f32 = 200.0;
/// Badge shell chamfer cut at `scale == 1.0` (matches the retired comp's
/// `draw_badge_shell`).
const BADGE_CUT: f32 = 14.0;
/// Fixed jitter seed for the hand-drawn glyph letterform -- deliberately
/// constant (not time- or glyph-derived) so the wobble doesn't visibly
/// "swim" from frame to frame while a single recognized glyph is showing.
/// Same seed the retired comp's badge demo used.
const GLYPH_SEED: u32 = 909;

/// Just what `show` draws, copied out of `runtime::Shared` under one short
/// lock by the caller. Plain data, same spirit as `Shared` itself.
pub struct Snapshot {
    pub state: State,
    pub last_glyph: Option<(String, Instant)>,
    pub game_keys: HashSet<u16>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self { state: State::Passthrough, last_glyph: None, game_keys: HashSet::new() }
    }
}

/// The caller's persistent "what was last showing, and since when" --
/// `None` until `state` has been non-`Passthrough` at least once. Lives as
/// a field on `ProductApp` (named `overlay_held` there) so it survives
/// across frames; `show` both reads and updates it. Bundling the state
/// alongside its instant (rather than tracking a bare "last active time")
/// is what lets the fade-out window keep rendering the *right* badge --
/// once `state` itself is back to `Passthrough` there's nothing in
/// `Snapshot` left to say whether it had been Handwriting or Game.
pub type Held = Option<(State, Instant)>;

/// Draw the overlay for this frame, or nothing at all. Call every frame
/// from `ProductApp::update` -- the "nothing to show" case returns before
/// ever calling `show_viewport_immediate`, so no overlay OS window exists
/// while idle (not just an invisible one sitting around).
pub fn show(ctx: &egui::Context, cfg: &OverlayConfig, snap: &Snapshot, held: &mut Held) {
    if !cfg.enabled {
        return;
    }

    if snap.state != State::Passthrough {
        *held = Some((snap.state, Instant::now()));
    }
    let Some((active_state, since)) = *held else {
        return; // never been active this session
    };
    let fade = 1.0 - since.elapsed().as_secs_f32() / FADE_OUT.as_secs_f32();
    if fade <= 0.0 {
        return; // fully faded -- skip the viewport entirely
    }
    let fade = fade.clamp(0.0, 1.0);

    let size = egui::vec2(BADGE_W * cfg.scale, BADGE_H * cfg.scale);
    let pos = corner_pos(cfg, ctx, size);

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("hw_overlay"),
        egui::ViewportBuilder::default()
            .with_always_on_top()
            .with_decorations(false)
            .with_transparent(true)
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            // LOAD-BEARING, do not drop: egui-winit applies
            // `with_active(active.unwrap_or(true))`, so leaving this unset
            // makes Windows *activate* the overlay the moment it is created
            // -- i.e. the instant a mode is entered. Foreground then leaves
            // the user's text box, and since `SendInput` types into the
            // foreground window, every recognized letter lands in the
            // overlay instead. `examples/overlay_focus_probe.rs` reproduces
            // both branches.
            .with_active(false)
            .with_inner_size(size)
            .with_position(pos),
        |ctx, _class| {
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                paint(ui, cfg, snap, active_state, fade);
            });
        },
    );
}

/// Top-left corner for the overlay window: `cfg.corner`, inset `MARGIN`
/// from the monitor edges. Queries the OUTER (main window) viewport's
/// monitor size -- the overlay viewport doesn't exist yet at this point, so
/// there's nothing else to ask -- falling back to a 1920x1080 guess if the
/// backend hasn't reported one yet (e.g. the very first frame).
fn corner_pos(cfg: &OverlayConfig, ctx: &egui::Context, size: egui::Vec2) -> egui::Pos2 {
    let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(egui::vec2(1920.0, 1080.0));
    let (x, y) = match cfg.corner {
        Corner::TopLeft => (MARGIN, MARGIN),
        Corner::TopRight => (monitor.x - size.x - MARGIN, MARGIN),
        Corner::BottomLeft => (MARGIN, monitor.y - size.y - MARGIN),
        Corner::BottomRight => (monitor.x - size.x - MARGIN, monitor.y - size.y - MARGIN),
    };
    egui::pos2(x, y)
}

/// The overlay's actual content: a chamfered near-black badge shell with a
/// thin amber edge (`draw_badge_shell`), then mode-dependent detail --
/// large glowing glyph for Handwriting, mono readout + lit key-cap row for
/// Game. `fade` is the viewport-level fade-out (`show`'s `FADE_OUT` math);
/// it's folded into the shell's alpha and into every color drawn on top of
/// it (except `paint::key_cap`'s own fixed-opacity rendering, which isn't
/// fade-aware) so the whole badge dims together rather than the shell
/// vanishing while its content stays fully bright.
fn paint(ui: &mut egui::Ui, cfg: &OverlayConfig, snap: &Snapshot, active_state: State, fade: f32) {
    // Guard against a degenerate/zero user scale setting collapsing every
    // chamfer/offset/font size below to nothing.
    let scale = cfg.scale.max(0.05);
    let alpha = (cfg.opacity.clamp(0.0, 1.0) * fade * 255.0).round() as u8;
    let rect = ui.max_rect();
    let painter = ui.painter();
    draw_badge_shell(painter, rect, scale, alpha);

    match active_state {
        State::Handwriting => {
            let glyph = snap.last_glyph.as_ref().map(|(glyph, at)| {
                let t = at.elapsed().as_secs_f32() / GLYPH_FADE.as_secs_f32();
                let glyph_alpha = (1.0 - t).clamp(0.0, 1.0) * fade;
                // Orange/red is a failure marker (rejected/Unsure -> "?"),
                // not the default glyph color -- a successfully recognized
                // letter should not look like a warning.
                let base = if glyph == "?" { paint::WARNING } else { paint::AMBER };
                (glyph.as_str(), base.gamma_multiply(glyph_alpha))
            });
            handwriting_badge_content(painter, rect, scale, fade, glyph);
        }
        State::Game => {
            let mut vks: Vec<u16> = snap.game_keys.iter().copied().collect();
            vks.sort_unstable(); // stable/deterministic order across frames
            let labels: Vec<String> = vks.iter().map(|&vk| vk_name(vk).to_uppercase()).collect();
            let readout = if labels.is_empty() { "(no keys held)".to_string() } else { labels.join(" + ") };
            // Every label here came straight out of `snap.game_keys`, so
            // every cap in the row is, by construction, currently held.
            let keys: Vec<(&str, bool)> = labels.iter().map(|l| (l.as_str(), true)).collect();
            game_badge_content(painter, rect, scale, fade, &readout, &keys);
        }
        State::Passthrough => {}
    }
}

/// Draws the badge content (both badges, sample data) into `ui`'s current
/// rect, WITHOUT the viewport plumbing `show` wraps `paint` in -- lets
/// `examples/ui_probe.rs`'s `overlay` scene render this module's real
/// drawing code to a static PNG for review, laid out like
/// the approved `scene_overlay` two-badge design comp (a sample
/// Handwriting badge showing glyph `'d'`, and a sample Game badge showing a
/// mixed held/unheld WASD+Shift row). Full opacity/no fade (`alpha =
/// 255`, `fade = 1.0`) since a static preview has nothing to fade from.
pub fn preview(ui: &mut egui::Ui) {
    let win_rect = ui.max_rect();
    let painter = ui.painter();
    paint::draw_hatch_alpha(painter, win_rect, 115);

    let gap = 24.0;
    let total_w = BADGE_W * 2.0 + gap;
    let x0 = win_rect.left() + (win_rect.width() - total_w) / 2.0;
    let y0 = win_rect.top() + (win_rect.height() - BADGE_H) / 2.0;
    let left = egui::Rect::from_min_size(egui::pos2(x0, y0), egui::vec2(BADGE_W, BADGE_H));
    let right = egui::Rect::from_min_size(egui::pos2(x0 + BADGE_W + gap, y0), egui::vec2(BADGE_W, BADGE_H));

    draw_badge_shell(painter, left, 1.0, 255);
    handwriting_badge_content(painter, left, 1.0, 1.0, Some(("d", paint::AMBER)));

    draw_badge_shell(painter, right, 1.0, 255);
    let keys: [(&str, bool); 5] = [("W", true), ("A", false), ("S", false), ("D", false), ("SHIFT", true)];
    game_badge_content(painter, right, 1.0, 1.0, "W + SHIFT", &keys);
}

// ---------------------------------------------------------------------
// Shared badge-drawing helpers -- consumed by both `paint` (real overlay,
// live snapshot data, fade-aware) and `preview` (screenshot harness, fixed
// sample data, always full opacity).
// ---------------------------------------------------------------------

/// Chamfered near-black badge shell with a thin amber edge, ported from
/// the retired design comp's `draw_badge_shell`.
/// `alpha` (0-255) drives both the fill and the edge together, so `paint`
/// can fade the whole shell with the overlay (`cfg.opacity * fade * 255`)
/// while `preview` just passes 255.
fn draw_badge_shell(painter: &egui::Painter, rect: egui::Rect, scale: f32, alpha: u8) {
    let pts = paint::chamfer_uniform(rect, BADGE_CUT * scale);
    let scaled = |full: u8| ((full as u16 * alpha as u16) / 255) as u8;
    let fill = Color32::from_rgba_unmultiplied(paint::CARD_FILL.r(), paint::CARD_FILL.g(), paint::CARD_FILL.b(), scaled(224));
    let edge = Color32::from_rgba_unmultiplied(paint::AMBER.r(), paint::AMBER.g(), paint::AMBER.b(), alpha);
    painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::new(1.2 * scale, edge)));
}

/// Handwriting badge content: the "HANDWRITING" micro-label plus, when
/// there's a glyph to show, the large glowing glyph below it
/// (`draw_glyph`). `glyph` is `None` right after entering Handwriting mode
/// before anything has been recognized yet.
fn handwriting_badge_content(painter: &egui::Painter, rect: egui::Rect, scale: f32, fade: f32, glyph: Option<(&str, Color32)>) {
    paint::draw_tracked_center(
        painter,
        egui::pos2(rect.center().x, rect.top() + 24.0 * scale),
        "HANDWRITING",
        paint::fid(11.0 * scale, paint::bahn()),
        paint::MICRO_LABEL.gamma_multiply(fade),
        2.0 * scale,
    );
    if let Some((glyph, color)) = glyph {
        let side = 140.0 * scale;
        let glyph_box =
            egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.center().y + 16.0 * scale), egui::vec2(side, side));
        draw_glyph(painter, glyph_box, glyph, color, scale);
    }
}

/// Game badge content: the "GAME" micro-label, the mono "W + SHIFT"-style
/// readout, then a centered row of key caps (`draw_key_row`).
fn game_badge_content(painter: &egui::Painter, rect: egui::Rect, scale: f32, fade: f32, readout: &str, keys: &[(&str, bool)]) {
    paint::draw_tracked_center(
        painter,
        egui::pos2(rect.center().x, rect.top() + 24.0 * scale),
        "GAME",
        paint::fid(11.0 * scale, paint::bahn()),
        paint::MICRO_LABEL.gamma_multiply(fade),
        2.0 * scale,
    );
    paint::draw_tracked_center(
        painter,
        egui::pos2(rect.center().x, rect.top() + 101.0 * scale),
        readout,
        paint::fid(16.0 * scale, paint::mono()),
        paint::AMBER.gamma_multiply(fade),
        1.0 * scale,
    );
    draw_key_row(painter, rect.center().x, rect.top() + 121.0 * scale, 28.0 * scale, keys, scale);
}

/// A centered row of `paint::key_cap`s, each sized to fit its own label
/// (`paint::tracked_width`) rather than a fixed width -- `paint`'s labels
/// come straight from `vk_name` and can be as long as `"BACKSPACE"`, not
/// just the single letters `preview`'s fixed WASD+Shift sample uses.
fn draw_key_row(painter: &egui::Painter, center_x: f32, y: f32, height: f32, keys: &[(&str, bool)], scale: f32) {
    if keys.is_empty() {
        return;
    }
    let font = paint::fid(13.0 * scale, paint::mono());
    let widths: Vec<f32> = keys
        .iter()
        .map(|(label, _)| (paint::tracked_width(painter, label, &font, 0.5 * scale) + 20.0 * scale).max(28.0 * scale))
        .collect();
    let gap = 6.0 * scale;
    let total_w: f32 = widths.iter().sum::<f32>() + gap * (keys.len() - 1) as f32;
    let mut x = center_x - total_w / 2.0;
    for ((label, held), &w) in keys.iter().zip(widths.iter()) {
        let kr = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, height));
        paint::key_cap(painter, kr, label, *held);
        x += w + gap;
    }
}

/// Draws `glyph` large into `rect`: `paint::draw_letter_glow`'s hand-drawn
/// ink for the single letters its paths cover (`a..h`), a glowing rendered
/// glyph string otherwise -- multi-char labels (`"BKSP"`/`"SPACE"` via
/// `glyph_str`), digits, punctuation, or the reject marker `"?"`. `color`
/// already has any fade folded in (see callers).
fn draw_glyph(painter: &egui::Painter, rect: egui::Rect, glyph: &str, color: Color32, scale: f32) {
    let mut chars = glyph.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ('a'..='h').contains(&ch) {
            paint::draw_letter_glow(painter, rect, ch, color, 4.4 * scale, GLYPH_SEED);
            return;
        }
    }
    draw_glyph_text_glow(painter, rect, glyph_str(glyph), color, scale);
}

/// Large glowing text for the glyphs `draw_letter_glow`'s hand-drawn paths
/// don't cover. There's no stroke path to glow for a rendered font glyph
/// (unlike `paint::draw_glow_polyline`'s line strokes), so instead each
/// pass redraws the text one step larger -- a fatter, more transparent
/// silhouette bleeding out from the core -- before the crisp full-size text
/// on top, same layered-translucent-pass philosophy as the rest of
/// `paint`'s glow helpers. Multi-char labels get a smaller size than single
/// characters so `"BKSP"`/`"SPACE"` don't overrun the badge.
fn draw_glyph_text_glow(painter: &egui::Painter, rect: egui::Rect, text: &str, color: Color32, scale: f32) {
    let base_size = (if text.chars().count() <= 1 { 90.0 } else { 34.0 }) * scale;
    for &(dw, a) in &paint::GLOW_PASSES {
        let font = paint::fid(base_size + dw * 2.0, paint::bahn());
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, paint::glow_color(color, a));
    }
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, paint::fid(base_size, paint::bahn()), color);
}

/// Display form for the two recorded labels that aren't printable on their
/// own. `ui/record.rs`'s private `glyph_str` handles the same two labels by
/// drawing "⌫"/"␣" -- deliberately not reused here: an on-device probe
/// render showed egui's default font stack has no glyph for either symbol
/// (Miscellaneous Technical / Control Pictures blocks, outside Ubuntu-Light
/// and its emoji fallbacks), so both drew as tofu boxes. ASCII words avoid
/// that font-coverage gap entirely.
fn glyph_str(label: &str) -> &str {
    match label {
        "\u{8}" => "BKSP",
        " " => "SPACE",
        other => other,
    }
}
