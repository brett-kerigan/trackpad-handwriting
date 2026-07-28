//! The Game Mode page: which control style is active (with a live
//! painted preview of each), what keys it's bound to, how the analog-ish
//! trackpad-to-direction mapping is tuned, and which mouse-suppression
//! strategy Game mode uses while active. `shared.game_keys` -- the same
//! field the click-through overlay's "GAME" badge reads -- powers this
//! page's own live key strip, so a user can confirm a binding actually
//! works without alt-tabbing to the overlay or a game.
//!
//! Hybrid rendering, same technique `gestures.rs` established: chamfered
//! amber chrome (`paint::draw_card`/`card_title`) painted straight onto a
//! pre-allocated rect, with real egui built-ins (combos/checkbox/radios)
//! laid out on top via a clipped `child_ui_with_id_source` where a card
//! needs them. The style tiles and key strip have no built-ins at all --
//! diagram, fill, glow border and caption are all hand-painted, closer to
//! `characters.rs`'s char tiles than to a form -- so those two skip the
//! child_ui and paint straight onto this page's own `ui`.

use super::{paint, widgets};
use crate::action::vk_name;
use crate::config::{Config, ControlStyle, MouseFilterStrategy};
use crate::runtime::{RuntimeMsg, Shared};
use eframe::egui;
use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Borrowed inputs `show` needs. `shared` is read-only here (the live key
/// strip), unlike `config`, which every card in this page mutates in
/// place before routing through `super::save_and_notify`.
pub struct Params<'a> {
    pub config: &'a mut Config,
    pub tx: &'a Sender<RuntimeMsg>,
    pub shared: &'a Arc<Mutex<Shared>>,
}

/// One frame of the Game Mode page. `game_keys` is copied out of `shared`
/// under one short lock up front (same snapshot pattern `ProductApp::update`
/// uses for the overlay) so the rest of the frame -- including the style
/// tiles' click handling, which can itself send a `RuntimeMsg` -- never
/// holds the lock.
pub fn show(ui: &mut egui::Ui, params: Params) {
    let Params { config, tx, shared } = params;
    // One short lock: the held keys (live key strip + pad-viz direction
    // lights) and this frame's contacts (the pad-viz finger dots).
    let (game_keys, contacts) = shared
        .lock()
        .map(|s| (s.game_keys.clone(), s.contacts.clone()))
        .unwrap_or_default();

    // Two columns: the config cards (taller than the window) scroll down a
    // left column, and a big live trackpad visualization fills the right --
    // instant feedback for the exact sliders (dead zone, stickiness) sitting
    // to its left, and the empty right half stops reading as unfinished.
    let full = ui.max_rect();
    let painter = ui.painter().clone();
    let x0 = full.left();
    let x1 = full.right() - 32.0;
    let y0 = full.top() + 8.0;
    let gap = 24.0;
    let left_w = ((x1 - x0) - gap).max(320.0) * 0.44;
    let left_rect = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x0 + left_w, full.bottom()));
    let right_rect = egui::Rect::from_min_max(egui::pos2(x0 + left_w + gap, y0), egui::pos2(x1, full.bottom() - 12.0));

    let mut left_ui = ui.child_ui(left_rect, egui::Layout::top_down(egui::Align::Min), None);
    egui::ScrollArea::vertical().id_source("gamemode_cards").show(&mut left_ui, |ui| {
        style_card(ui, config, tx, &game_keys);
        bindings_card(ui, config, tx);
        tuning_card(ui, config, tx);
        mouse_card(ui, config, tx);
    });

    pad_viz(&painter, right_rect, config, &contacts, &game_keys);
}

/// The live trackpad visualization filling the Game tab's right column: a
/// to-scale pad rectangle with the finger contact(s), the dead-zone circle
/// (the same `config.game.dead_zone` the slider on the left sets), and the
/// four direction indicators lighting amber as their bound keys fire. Turns
/// the tab's dead space into tune-and-see feedback -- move a finger, watch the
/// dot leave the dead zone and the matching direction light up.
fn pad_viz(
    painter: &egui::Painter,
    rect: egui::Rect,
    config: &Config,
    contacts: &[(u8, f32, f32)],
    game_keys: &HashSet<u16>,
) {
    paint::draw_hero_card(painter, rect);
    paint::draw_tracked_lt(
        painter,
        egui::pos2(rect.left() + 22.0, rect.top() + 16.0),
        "LIVE PAD",
        paint::fid(13.0, paint::bahn()),
        paint::TEXT_PRIMARY,
        1.0,
    );

    // Pad area, letterboxed to the trackpad's real aspect so the geometry is
    // to-scale (a square dead zone reads as a circle, directions aren't skewed).
    let area = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 28.0, rect.top() + 52.0),
        egui::pos2(rect.right() - 28.0, rect.bottom() - 28.0),
    );
    let (bx, by, bw, bh) = crate::geom::letterbox(area.width(), area.height(), TRACKPAD_ASPECT);
    let pad = egui::Rect::from_min_size(egui::pos2(area.left() + bx, area.top() + by), egui::vec2(bw, bh));
    paint::draw_dot_grid(painter, pad);
    painter.rect_stroke(pad, 0.0, egui::Stroke::new(1.0, paint::CARD_BORDER));
    let center = pad.center();

    // Dead-zone circle (radius as a fraction of the pad's half-height, matching
    // how `game::*` treats dead_zone as a normalized radius from neutral).
    let dz_r = (config.game.dead_zone * pad.height() * 0.5).max(2.0);
    painter.circle_stroke(center, dz_r, egui::Stroke::new(1.0, paint::AMBER_DIM));

    // Four direction indicators at the pad edges, lit amber while their bound
    // key is held. Uses the real bindings, so a rebind on the left is reflected
    // here immediately.
    let b = config.game.bindings;
    let dirs: [(egui::Vec2, u16); 4] = [
        (egui::vec2(0.0, -1.0), b.up),
        (egui::vec2(0.0, 1.0), b.down),
        (egui::vec2(-1.0, 0.0), b.left),
        (egui::vec2(1.0, 0.0), b.right),
    ];
    for (dir, vk) in dirs {
        let lit = game_keys.contains(&vk);
        let color = if lit { paint::AMBER } else { paint::TEXT_MUTED };
        let reach = 0.5 * pad.height().min(pad.width());
        let tip = center + dir * (reach * 0.86);
        // A small chevron pointing outward.
        let perp = egui::vec2(-dir.y, dir.x);
        let base = tip - dir * 10.0;
        let a = base + perp * 7.0;
        let c = base - perp * 7.0;
        let chevron = vec![a, tip, c];
        if lit {
            paint::draw_glow_polyline(painter, &chevron, color, 2.2);
        } else {
            painter.add(egui::Shape::line(chevron, egui::Stroke::new(1.6, color)));
        }
    }

    // Live finger contact(s): a "stick vector" line from neutral, plus a hot
    // dot at the finger. Nothing drawn when no finger is down.
    for &(_, cx, cy) in contacts {
        let p = crate::ui::record::to_screen(crate::geom::Point { x: cx, y: cy }, pad);
        painter.line_segment([center, p], egui::Stroke::new(1.5, paint::AMBER_DIM));
        paint::draw_glow_dot_thin(painter, p, 4.5, paint::AMBER);
    }

    // Corner caption: contacts + dead-zone value, mono, matching the Dashboard
    // hero's readouts.
    let ro = paint::fid(12.0, paint::mono());
    painter.text(
        egui::pos2(rect.right() - 18.0, rect.top() + 18.0),
        egui::Align2::RIGHT_TOP,
        format!("CONTACTS {}", contacts.len()),
        ro.clone(),
        paint::MICRO_LABEL,
    );
    painter.text(
        egui::pos2(rect.left() + 18.0, rect.bottom() - 18.0),
        egui::Align2::LEFT_BOTTOM,
        format!("DEAD ZONE {:.2}", config.game.dead_zone),
        ro,
        paint::MICRO_LABEL,
    );
}

const CARD_GAP: f32 = 16.0;
/// Trackpad aspect for the live-pad viz letterbox (mirrors `dashboard.rs`).
const TRACKPAD_ASPECT: f32 = 1.6;
const TILE_SIZE: egui::Vec2 = egui::vec2(140.0, 92.0);
const STYLE_CARD_H: f32 = 270.0;
const BINDINGS_CARD_H: f32 = 188.0;
const TUNING_CARD_H: f32 = 300.0;
const MOUSE_CARD_H: f32 = 220.0;

// Mini-diagram strokes: the tile's "body" (circle/square outline) in a
// muted grey-blue, the direction spokes/diagonals picked out in the dim
// amber that reads as "this device has direction hints" without competing
// with the bright glow border a *selected* tile gets.
const DIAGRAM_BODY: egui::Stroke = egui::Stroke { width: 1.5, color: paint::TEXT_MUTED };
const DIAGRAM_ACCENT: egui::Stroke = egui::Stroke { width: 1.5, color: paint::AMBER_DIM };

/// Style card: two clickable preview tiles (selecting `config.game.style`)
/// plus the live key-cap strip -- deliberately in the same card as the
/// tiles rather than its own, since "which style is picked" and "is it
/// actually driving keys right now" are the same question a user glancing
/// at this card is asking.
fn style_card(
    ui: &mut egui::Ui,
    config: &mut Config,
    tx: &Sender<RuntimeMsg>,
    game_keys: &HashSet<u16>,
) {
    let painter = ui.painter().clone();
    let content_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(content_w, STYLE_CARD_H), egui::Sense::hover());
    paint::card_title(&painter, rect, 8.0, "Control style");

    let tile1 = egui::Rect::from_min_size(egui::pos2(rect.left() + 16.0, rect.top() + 40.0), TILE_SIZE);
    let tile2 = egui::Rect::from_min_size(egui::pos2(tile1.right() + 16.0, tile1.top()), TILE_SIZE);

    let joystick_selected = config.game.style == ControlStyle::Joystick;
    if style_tile(ui, &painter, tile1, "Joystick", joystick_selected, paint_joystick_preview)
        && !joystick_selected
    {
        config.game.style = ControlStyle::Joystick;
        super::save_and_notify(config, tx);
    }
    let dpad_selected = config.game.style == ControlStyle::Dpad;
    if style_tile(ui, &painter, tile2, "D-pad", dpad_selected, paint_dpad_preview) && !dpad_selected {
        config.game.style = ControlStyle::Dpad;
        super::save_and_notify(config, tx);
    }

    // 44px below the tiles clears the caption `style_tile` paints at
    // `tile.bottom() + 16`.
    let strip_top = tile1.bottom() + 44.0;
    paint::micro_label(&painter, egui::pos2(rect.left() + 16.0, strip_top), "Held now");
    key_strip(&painter, egui::pos2(rect.left() + 16.0, strip_top + 22.0), config, game_keys);

    ui.add_space(CARD_GAP);
}

/// One selectable preview tile: a `WELL_FILL` chamfered panel, `paint_preview`'s
/// mini-diagram inset within it, an amber glow border (`paint::draw_glow_closed`)
/// when `selected` (a plain hairline otherwise, matching every other card's
/// border), and a tracked caption below. Returns whether the tile was
/// clicked this frame -- callers still have to check it against the *other*
/// tile's style before treating that as a real change, since clicking the
/// already-selected tile also "clicks" it.
fn style_tile(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    label: &str,
    selected: bool,
    paint_preview: impl FnOnce(&egui::Painter, egui::Rect),
) -> bool {
    let pts = paint::chamfer_uniform(rect, 8.0);
    painter.add(egui::Shape::convex_polygon(pts.clone(), paint::WELL_FILL, egui::Stroke::new(1.0, paint::CARD_BORDER)));
    paint_preview(painter, rect.shrink(18.0));
    if selected {
        paint::draw_glow_closed(painter, &pts, paint::AMBER, 1.6);
    }
    paint::draw_tracked_center(
        painter,
        egui::pos2(rect.center().x, rect.bottom() + 16.0),
        &label.to_uppercase(),
        paint::fid(12.0, paint::bahn()),
        if selected { paint::TEXT_PRIMARY } else { paint::TEXT_MUTED },
        0.8,
    );
    ui.interact(rect, ui.id().with(("gamemode_style_tile", label)), egui::Sense::click()).clicked()
}

/// Joystick preview: a circle with 8 sector spokes, evoking an analog
/// stick's full range of directions (matching `game::joystick`'s
/// continuous angle mapping, as opposed to D-pad's 4/8 discrete zones).
fn paint_joystick_preview(painter: &egui::Painter, rect: egui::Rect) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) / 2.0;
    painter.circle_stroke(center, radius, DIAGRAM_BODY);
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::TAU / 8.0;
        let dir = egui::vec2(angle.cos(), angle.sin());
        painter.line_segment([center, center + dir * radius], DIAGRAM_ACCENT);
    }
}

/// D-pad preview: a square with both diagonals, evoking the 4-way
/// (occasionally 8-way) discrete zones `game::dpad` maps a contact into.
fn paint_dpad_preview(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_stroke(rect, 4.0, DIAGRAM_BODY);
    painter.line_segment([rect.left_top(), rect.right_bottom()], DIAGRAM_ACCENT);
    painter.line_segment([rect.right_top(), rect.left_bottom()], DIAGRAM_ACCENT);
}

/// The live "is it working" strip: one key cap per bound direction plus
/// the sprint key (shown regardless of whether sprint is currently
/// enabled -- it's still useful to see what it's bound to), lit amber
/// (`paint::key_cap`'s `held`) while `game_keys` holds that code.
fn key_strip(painter: &egui::Painter, top_left: egui::Pos2, config: &Config, game_keys: &HashSet<u16>) {
    let b = config.game.bindings;
    let caps: [(&str, u16); 5] =
        [("Up", b.up), ("Down", b.down), ("Left", b.left), ("Right", b.right), ("Sprint", config.game.sprint.key)];
    let mut x = top_left.x;
    for (caption, vk) in caps {
        let width = key_cap_col(painter, egui::pos2(x, top_left.y), caption, vk, game_keys);
        x += width + 12.0;
    }
}

/// One key cap + its caption: `paint::key_cap`, sized to fit `vk`'s label
/// (rather than a fixed width) since bindings range from a single letter up
/// to "Backspace". Returns the cap's width so `key_strip` can lay the next
/// one out beside it.
fn key_cap_col(painter: &egui::Painter, top_left: egui::Pos2, caption: &str, vk: u16, game_keys: &HashSet<u16>) -> f32 {
    let label = vk_name(vk);
    let font = paint::fid(13.0, paint::mono());
    let width = (paint::tracked_width(painter, label, &font, 0.5) + 18.0).max(36.0);
    let rect = egui::Rect::from_min_size(top_left, egui::vec2(width, 28.0));
    paint::key_cap(painter, rect, label, game_keys.contains(&vk));
    paint::draw_tracked_center(
        painter,
        egui::pos2(rect.center().x, rect.bottom() + 12.0),
        &caption.to_uppercase(),
        paint::fid(10.0, paint::bahn()),
        paint::TEXT_MUTED,
        0.6,
    );
    width
}

/// The 4 direction bindings, each a labeled `widgets::vk_combo` -- a
/// chamfered card holding restyled built-ins, same pattern `gestures.rs`'s
/// `gesture_card` uses for its action editors.
fn bindings_card(ui: &mut egui::Ui, config: &mut Config, tx: &Sender<RuntimeMsg>) {
    let painter = ui.painter().clone();
    let content_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(content_w, BINDINGS_CARD_H), egui::Sense::hover());
    paint::card_title(&painter, rect, 8.0, "Bindings");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "gamemode_bindings_inner", None);
    inner_ui.set_clip_rect(rect);

    let mut changed = false;
    inner_ui.horizontal(|ui| {
        ui.label("Up:");
        changed |= widgets::vk_combo(ui, "gamemode_bind_up", &mut config.game.bindings.up);
    });
    inner_ui.horizontal(|ui| {
        ui.label("Down:");
        changed |= widgets::vk_combo(ui, "gamemode_bind_down", &mut config.game.bindings.down);
    });
    inner_ui.horizontal(|ui| {
        ui.label("Left:");
        changed |= widgets::vk_combo(ui, "gamemode_bind_left", &mut config.game.bindings.left);
    });
    inner_ui.horizontal(|ui| {
        ui.label("Right:");
        changed |= widgets::vk_combo(ui, "gamemode_bind_right", &mut config.game.bindings.right);
    });
    if changed {
        super::save_and_notify(config, tx);
    }

    ui.add_space(CARD_GAP);
}

/// Dead zone / hysteresis sliders (`paint::chamfer_slider`, the one custom
/// control this page uses), then sprint: enabled + key + whichever one of
/// `ring_radius`/`double_tap_ms` the active style actually uses
/// (`game::joystick` and `game::dpad` implement sprint differently -- a
/// hold-radius for the analog style, a double-tap window for the discrete
/// one -- so showing both unconditionally would offer a slider that does
/// nothing for the style currently active). `double_tap_ms` is an integer
/// slider, which `chamfer_slider` (f32-only) can't render, so it stays a
/// restyled built-in `egui::Slider` -- the hybrid page's one deliberate
/// exception rather than a second custom control.
fn tuning_card(ui: &mut egui::Ui, config: &mut Config, tx: &Sender<RuntimeMsg>) {
    let painter = ui.painter().clone();
    let content_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(content_w, TUNING_CARD_H), egui::Sense::hover());
    paint::card_title(&painter, rect, 8.0, "Tuning");

    // 52px, not the usual 40px: `chamfer_slider` paints its micro-label
    // above its own allocated rect, so the first slider needs extra
    // clearance from the title above it.
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 52.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "gamemode_tuning_inner", None);
    inner_ui.set_clip_rect(rect);

    let mut changed = false;
    changed |= paint::chamfer_slider(&mut inner_ui, "gamemode_dead_zone", &mut config.game.dead_zone, 0.02..=0.20, "Dead zone");
    inner_ui.add_space(14.0);
    changed |= paint::chamfer_slider(
        &mut inner_ui,
        "gamemode_hysteresis",
        &mut config.game.hysteresis_deg,
        0.0..=25.0,
        "Direction stickiness",
    );
    inner_ui.add_space(2.0);
    inner_ui.label(
        egui::RichText::new("Higher = harder to flick to a new direction")
            .size(10.0)
            .color(paint::TEXT_MUTED),
    );

    inner_ui.add_space(10.0);
    inner_ui.separator();
    changed |= inner_ui.checkbox(&mut config.game.sprint.enabled, "Sprint").changed();
    if config.game.sprint.enabled {
        inner_ui.horizontal(|ui| {
            ui.label("Sprint key:");
            changed |= widgets::vk_combo(ui, "gamemode_sprint_key", &mut config.game.sprint.key);
        });
        inner_ui.add_space(14.0);
        match config.game.style {
            ControlStyle::Joystick => {
                changed |= paint::chamfer_slider(
                    &mut inner_ui,
                    "gamemode_sprint_ring_radius",
                    &mut config.game.sprint.ring_radius,
                    0.20..=0.60,
                    "Sprint ring radius",
                );
            }
            ControlStyle::Dpad => {
                changed |= inner_ui
                    .add(egui::Slider::new(&mut config.game.sprint.double_tap_ms, 150..=600).text("Double-tap window (ms)"))
                    .changed();
            }
        }
    }
    if changed {
        super::save_and_notify(config, tx);
    }

    ui.add_space(CARD_GAP);
}

/// Mouse-suppression strategy while Game mode is active -- a real
/// trade-off (see each radio's explanatory line), not a "pick the better
/// one" default, so both stay one click away rather than one being
/// buried in an "advanced" section.
fn mouse_card(ui: &mut egui::Ui, config: &mut Config, tx: &Sender<RuntimeMsg>) {
    let painter = ui.painter().clone();
    let content_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(content_w, MOUSE_CARD_H), egui::Sense::hover());
    paint::card_title(&painter, rect, 8.0, "Mouse handling");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "gamemode_mouse_inner", None);
    inner_ui.set_clip_rect(rect);

    let mut changed = false;

    changed |= inner_ui
        .radio_value(&mut config.game.mouse_filter, MouseFilterStrategy::MotionGated, "Mute the pad only while it moves")
        .changed();
    inner_ui.label("Your mouse is never touched, but it is muted while your finger travels — so aiming cuts out during a direction change.");
    inner_ui.add_space(8.0);

    changed |= inner_ui
        .radio_value(&mut config.game.mouse_filter, MouseFilterStrategy::ContactGated, "Block all mice while a finger is on the pad")
        .changed();
    inner_ui.label("Simpler, but every mouse goes dead the instant a finger touches the pad — including while holding a direction.");
    inner_ui.add_space(8.0);

    changed |= inner_ui
        .radio_value(&mut config.game.mouse_filter, MouseFilterStrategy::BlockReinject, "Real mouse stays live (recommended)")
        .changed();
    inner_ui.label("The pad's cursor is killed outright and your real mouse is re-injected from Raw Input, so aiming keeps working even mid-swipe.");

    if changed {
        super::save_and_notify(config, tx);
    }
}
