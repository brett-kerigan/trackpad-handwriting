//! The Gestures page: one editable card per two-finger gesture
//! (`config.gestures.*`), each bound to the shared `widgets::action_editor`
//! so a gesture's action is edited exactly the same way a Character's is.
//! Below those, a read-only card documents the fixed entry gestures
//! (5-finger tap/swipe, Esc) that aren't remappable in this version --
//! nothing here can edit them, so it's the whole page's own doc comment,
//! not a stray inconsistency.
//!
//! Rendering follows the same hybrid pattern `characters::draw_add_symbol_card`
//! established: `paint::card_title` paints the chamfered amber chrome onto a
//! pre-allocated rect, then a `child_ui_with_id_source` inset into that rect
//! (clipped to it) lays out the real egui built-ins -- `widgets::action_editor`'s
//! Text|Key|Chord radios/dropdowns/checkboxes -- on top. Those built-ins
//! already inherit the amber palette and Bahnschrift fonts from `theme::apply`,
//! so nothing here styles them individually.

use super::{paint, widgets};
use crate::action::Action;
use crate::config::Config;
use crate::runtime::RuntimeMsg;
use eframe::egui;
use std::sync::mpsc::Sender;

/// Borrowed inputs `show` needs: `config` is mutated in place by each
/// gesture's `action_editor`, then persisted through `super::save_and_notify`
/// -- the one config-mutation protocol every settings-editing page follows
/// (see that function's doc comment in `ui/mod.rs`).
pub struct Params<'a> {
    pub config: &'a mut Config,
    pub tx: &'a Sender<RuntimeMsg>,
}

/// Fixed footprint of one editable gesture card: enough headroom for the
/// title (painted by `paint::card_title`), the action's `describe()` line,
/// the Text|Key|Chord selector row, and the tallest variant body (Chord's
/// two rows: modifier checkboxes, then the key dropdown). Generous rather
/// than exact -- any slack just reads as a bit of extra bottom padding
/// inside the card, same trade `characters.rs`'s `MODAL_PANEL` makes.
const GESTURE_CARD_H: f32 = 172.0;
const ENTRY_CARD_H: f32 = 150.0;
const CARD_GAP: f32 = 16.0;

/// One frame of the Gestures page: three editable cards, then the
/// read-only entry-gestures card. All three edits share one `changed`
/// flag and one save+notify call at the end of the frame rather than each
/// calling `save_and_notify` separately -- harmless either way (RON is
/// tiny, and at most one of the three can actually change per frame since
/// each is its own widget), but one call site is simpler than three.
pub fn show(ui: &mut egui::Ui, params: Params) {
    let Params { config, tx } = params;

    // 2x2 grid of explicit rects rather than a single full-width column: the
    // old vertical stack left the right ~half of a wide window empty. Two
    // columns fill the width and halve the page's height.
    let full = ui.max_rect();
    let x0 = full.left();
    let x1 = full.right() - 32.0;
    let y0 = full.top() + 8.0;
    let col_gap = 20.0;
    let col_w = ((x1 - x0) - col_gap).max(240.0) / 2.0;
    let col_x = |c: usize| x0 + c as f32 * (col_w + col_gap);
    let row_y = |r: usize| y0 + r as f32 * (GESTURE_CARD_H + CARD_GAP);
    let cell = |c: usize, r: usize, h: f32| egui::Rect::from_min_size(egui::pos2(col_x(c), row_y(r)), egui::vec2(col_w, h));

    let mut changed = false;
    changed |= gesture_card(ui, cell(0, 0, GESTURE_CARD_H), "gestures_two_finger_tap", "2-finger tap", &mut config.gestures.two_finger_tap);
    changed |= gesture_card(ui, cell(1, 0, GESTURE_CARD_H), "gestures_two_finger_swipe_left", "2-finger swipe left", &mut config.gestures.two_finger_swipe_left);
    changed |= gesture_card(ui, cell(0, 1, GESTURE_CARD_H), "gestures_two_finger_swipe_up", "2-finger swipe up", &mut config.gestures.two_finger_swipe_up);
    if changed {
        super::save_and_notify(config, tx);
    }

    entry_gestures_card(ui, cell(1, 1, ENTRY_CARD_H));
}

/// One gesture's card: a chamfered amber panel titled with the gesture's
/// name (painted by `paint::card_title`), then -- inset inside it via a
/// clipped `child_ui` so the real egui built-ins sit on top of the painted
/// chrome -- the action's current human-readable description (so the
/// effect of a still-open dropdown/text-edit is visible without having to
/// finish editing first) and the editor itself. `id_salt` doubles as the
/// card's egui id-space and must be unique per card on the page -- the
/// three call sites above each pass a distinct one.
fn gesture_card(ui: &mut egui::Ui, rect: egui::Rect, id_salt: &str, name: &str, action: &mut Action) -> bool {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, name);

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), id_salt, None);
    inner_ui.set_clip_rect(rect);

    inner_ui.label(egui::RichText::new(action.describe()).color(paint::TEXT_MUTED));
    widgets::action_editor(&mut inner_ui, id_salt, action)
}

/// The four gestures that open/close the app's modal states. Fixed by
/// `mode::Controller` itself (see `runtime.rs`/`mode.rs`), not config --
/// there is nothing for this card to edit, only explain. A chamfered
/// panel titled "Entry gestures", with each fixed mapping drawn as an
/// uppercase tracked micro-label (`paint::micro_label`) straight onto the
/// card -- there's no interactive content here, so this card has no
/// `child_ui` inset, unlike `gesture_card` above.
fn entry_gestures_card(ui: &mut egui::Ui, rect: egui::Rect) {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Entry gestures");

    // "->" rather than U+2192: bahnschrift.ttf has no glyph for the Unicode
    // arrow (it renders as a tofu box); plain ASCII is guaranteed to exist.
    const LINES: [&str; 3] = ["5-finger tap -> Handwriting", "5-finger swipe up -> Game Mode", "Esc -> exit"];
    let mut y = rect.top() + 44.0;
    for line in LINES {
        paint::micro_label(&painter, egui::pos2(rect.left() + 16.0, y), line);
        y += 20.0;
    }
    paint::draw_tracked_lt(
        &painter,
        egui::pos2(rect.left() + 16.0, y + 8.0),
        "Entry gestures are fixed in this version.",
        paint::fid(12.0, paint::bahn()),
        paint::TEXT_MUTED,
        0.3,
    );
}
