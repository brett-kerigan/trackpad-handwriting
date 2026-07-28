//! The Characters page: the design's showpiece -- a header (title + the
//! trained-symbol count), a chamfered ink grid (one tile per trained label,
//! showing its *actual* recorded stroke glowing amber on a dot grid), an
//! "Add symbol" card (the single place to define a brand-new label), and
//! the on-trackpad recording modal the card's Record button opens. This is the only page that mutates `user_templates.ron` -- every
//! mutation below goes through `store::save` on the full in-memory
//! `samples` vec (never a partial write) followed by
//! `RuntimeMsg::TemplatesChanged` so the running recognizer picks it up.
//!
//! The grid/toolbar/add-symbol rendering was ported from the approved
//! `scene_characters` design comp (the since-retired `peripheral_mock.rs`
//! example) into the shared
//! `paint` vocabulary (Task 7 of the amber visual overhaul); the record
//! modal (`record_modal`/`RecordPane::paint`, plus the `preview` thumbnail
//! it still uses for the pending-sample readout) followed in Task 8, ported
//! into the same amber ink-on-dark chrome -- only the rendering changed,
//! every poll/save/discard/done control-flow decision is untouched.

use super::{paint, theme, widgets};
use crate::action::Action;
use crate::model::Gesture;
use crate::recognizer::similarity;
use crate::recognizer::store::{self, TemplateSample};
use crate::runtime::RuntimeMsg;
use crate::ui::record::{self, RecordPane};
use eframe::egui;
use std::collections::BTreeMap;
use std::sync::mpsc::Sender;

/// One in-progress recording: which label/action a finished sample will be
/// saved under, how many samples this session has already saved, the most
/// recently finished-but-not-yet-saved gesture (if any), and any similarity
/// advisory (design spec §D) computed for that pending gesture. Lives as
/// `ProductApp`'s `recording: Option<RecordingSession>` field; `None` means
/// the record modal is closed and `RecordPane`'s tap is not open.
pub struct RecordingSession {
    label: String,
    action: Action,
    captured: usize,
    pending: Option<Gesture>,
    /// Non-blocking advisory text for `pending` (a cross-symbol clash and/or
    /// a weak match against this label's own other samples) -- see
    /// `similarity::advisory_text`. Never gates Save; purely informational.
    advisory: Option<String>,
}

/// Borrowed/mutable inputs `show` needs. Unlike `dashboard::Params` (all
/// shared reads), Characters is the one page that mutates app state, so
/// most of these are `&mut`: `tx` is the exception, needed only to send
/// messages, never mutated itself.
pub struct Params<'a> {
    pub tx: &'a Sender<RuntimeMsg>,
    pub samples: &'a mut Vec<TemplateSample>,
    pub pane: &'a mut RecordPane,
    pub recording: &'a mut Option<RecordingSession>,
    /// Similarity thresholds (`config.recognition`), forwarded into the
    /// record modal's advisory check -- same values the wizard uses, so the
    /// two surfaces never disagree about what counts as a clash/outlier.
    pub clash_margin: f32,
    pub consistency_threshold: f32,
}

// Same red used by `settings::startup_card`'s autostart inline error --
// duplicated locally rather than shared, since settings.rs's copy is a
// private module const, not something this page could import. Used only by
// the page-level delete error below now -- `record_modal`'s save error uses
// `paint::WARNING` since Task 8's amber restyle.
const ERROR_RED: egui::Color32 = egui::Color32::from_rgb(220, 70, 70);

/// Page-level save error: set when the deferred delete's `store::save`
/// fails, shown right on the Characters page (not in a modal -- deletes
/// happen from the grid, not from `record_modal`). Cleared on the next
/// successful save.
fn delete_error_id() -> egui::Id {
    egui::Id::new("characters_delete_save_error")
}

/// Modal-level save error: set when "Save sample"'s `store::save` fails,
/// shown inside `record_modal` (scoped to the session that produced it --
/// cleared on the next successful save, and when the modal closes so a
/// stale error can't bleed into the next recording session).
fn modal_save_error_id() -> egui::Id {
    egui::Id::new("characters_modal_save_error")
}

/// Persisted key for the currently-selected grid tile (presentation only --
/// which tile gets the amber glow border). Lives in egui's per-`Id` temp
/// memory, same storage class as the add-symbol draft below, since it's
/// throwaway UI state rather than app data.
fn selected_tile_id() -> egui::Id {
    egui::Id::new("characters_selected_tile")
}

/// Right margin matching the approved design comp's content inset
/// (`content_x1 = DASH_W - 32` in the retired mock); `dashboard.rs`
/// applies the same trim off its own `full` rect.
const RIGHT_MARGIN: f32 = 32.0;

const TOOLBAR_H: f32 = 40.0;
/// Grown from the pre-Task-5 190px: the card now carries three one-line
/// plain-language explainers (Label / action editor / Record) alongside the
/// fields themselves, so it needs more vertical room than a controls-only
/// card did -- measured via the card's own `inner_ui.min_rect()` height
/// (used_h=199 against the old 138px content budget) plus the header/footer
/// padding `draw_add_symbol_card` reserves, with a little slack.
const ADD_CARD_H: f32 = 260.0;
const GRID_GAP: f32 = 14.0;
const ROW_GAP: f32 = 12.0;
/// Ink-tile height. Deliberately small (down from the original 170): the ink
/// renderer bbox-fits into whatever tile size it's given, so the letterforms
/// just scale down and stay legible, and a small tile lets many more symbols
/// fit per page. `draw_char_tile`'s compact caption block scales with this.
const TILE_CARD_H: f32 = 76.0;
/// Outer grid-cell height: the ink tile plus a compact ~72px caption block
/// (glyph/count row, the `TYPES "..."` micro-label, and short REC/DEL
/// buttons). Keep in sync with `draw_char_tile`'s caption layout.
const CELL_H: f32 = 150.0;
/// Minimum tile width a grid column is ever allowed to shrink to. Packed
/// tight now that tiles are small -- far more symbols visible per page (the
/// user's set runs to ~27 letters) -- but the column count is now derived
/// from the available width (see `grid_cols`) rather than hard-fixed, so a
/// narrow window never shears/clips a last half-painted column (Brett hit
/// this live 2026-07-21).
const TILE_MIN_W: f32 = 120.0;

/// Height and font size shared by the tile's own two action buttons
/// (`ADD`/`DEL`-`SURE?`) -- named constants rather than the inline `22.0`/
/// `9.5` literals the pre-fix code used, so `tile_confirm_slot_width`'s width
/// math below can't silently drift from what `draw_char_tile` actually
/// draws.
const TILE_BTN_H: f32 = 22.0;
const TILE_BTN_FONT: f32 = 9.5;

/// Largest column count that fits `avail_w` without any column dropping
/// below `min_tile_w`: `floor((avail_w + gap) / (min_tile_w + gap))`, i.e.
/// the number of `min_tile_w`-wide tiles plus one inter-tile `gap` each that
/// pack into `avail_w` plus one extra `gap` (there's one fewer gap than
/// tiles). Always at least 1 -- a single column is drawn wider than
/// `min_tile_w` rather than vanishing when the window is very narrow. Pure
/// and unit-tested (below) since it's the load-bearing guarantee against a
/// partially-painted tile: `show` derives every tile's actual width from
/// this count, so there's never a column the row math didn't budget for.
fn grid_cols(avail_w: f32, min_tile_w: f32, gap: f32) -> usize {
    (((avail_w + gap) / (min_tile_w + gap)).floor() as usize).max(1)
}

#[cfg(test)]
mod grid_cols_tests {
    use super::{grid_cols, GRID_GAP, TILE_MIN_W};

    #[test]
    fn grid_cols_never_clips() {
        assert_eq!(grid_cols(700.0, 90.0, 12.0), 6); // fits 6, not a 7th half-tile
        assert!(grid_cols(200.0, 90.0, 12.0) >= 1); // never zero
    }

    #[test]
    fn grid_cols_wide_window_matches_prior_fixed_seven() {
        // At the width the page's own `content_w` typically resolves to with
        // the real TILE_MIN_W/GRID_GAP, the old hard-fixed `GRID_COLS = 7`
        // should still be what a wide window produces -- no regression for
        // the common case, just a floor for the narrow one.
        assert_eq!(grid_cols(958.0, TILE_MIN_W, GRID_GAP), 7);
    }

    #[test]
    fn grid_cols_zero_width_is_still_one() {
        assert_eq!(grid_cols(0.0, 90.0, 12.0), 1);
    }
}

/// A request the Characters page hands back to `ProductApp` for it to carry
/// out once the panel closure's borrows are released -- mirroring
/// `SettingsAction`. Currently just the "top up under-sampled" button, which
/// asks to launch the fluid wizard over the given labels.
pub enum CharactersAction {
    /// Launch the training wizard scoped to exactly these labels (the symbols
    /// currently below the sample target). Always non-empty -- the button that
    /// raises it is only shown when at least one label is under-sampled.
    TopUpUnderSampled(Vec<String>),
}

/// One frame of the Characters page: toolbar, add-symbol card, the tile
/// grid, then the record modal on top of all of it if a session is active.
/// Returns a [`CharactersAction`] when the user asks to top up under-sampled
/// symbols (handled by `ProductApp` after the panel closes), else `None`.
pub fn show(ui: &mut egui::Ui, params: Params) -> Option<CharactersAction> {
    let Params { tx, samples, pane, recording, clash_margin, consistency_threshold } = params;

    let mut by_label: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, s) in samples.iter().enumerate() {
        by_label.entry(s.label.clone()).or_default().push(i);
    }
    // Resolve each tile's display data into owned values up front, so the
    // render pass below never needs to borrow `samples` -- it stays free
    // for the deferred delete applied after, and for the modal's Save.
    let cards: Vec<(String, usize, Action, Gesture)> = by_label
        .into_iter()
        .map(|(label, idxs)| {
            let first = &samples[idxs[0]];
            (label, idxs.len(), first.action.clone(), first.gesture.clone())
        })
        .collect();

    let mut delete_label: Option<String> = None;
    let recording_active = recording.is_some();

    let draft_id = egui::Id::new("characters_add_symbol_draft");
    let mut draft: AddSymbolDraft =
        ui.data_mut(|d| d.get_temp_mut_or_default::<AddSymbolDraft>(draft_id).clone());

    // Revalidate against this frame's real labels (a deleted tile's stale
    // selection would otherwise linger, matching nothing), then default to
    // the first trained symbol so the signature amber-glow selection state
    // is always visible rather than only after a click.
    let mut selected: Option<String> =
        ui.data_mut(|d| d.get_temp::<Option<String>>(selected_tile_id())).flatten();
    if let Some(sel) = &selected {
        if !cards.iter().any(|(label, ..)| label == sel) {
            selected = None;
        }
    }
    if selected.is_none() {
        selected = cards.first().map(|(label, ..)| label.clone());
    }

    let content_w = (ui.available_width() - RIGHT_MARGIN).max(200.0);

    let (toolbar_rect, _) = ui.allocate_exact_size(egui::vec2(content_w, TOOLBAR_H), egui::Sense::hover());
    draw_toolbar(ui, toolbar_rect, cards.len());
    ui.add_space(16.0);

    // The Add-symbol form uses only a narrow left column; the freed right half
    // becomes a training-health panel (coverage + under-sampled warning) so the
    // header band earns its space instead of stranding it.
    let (card_rect, _) = ui.allocate_exact_size(egui::vec2(content_w, ADD_CARD_H), egui::Sense::hover());
    let split_gap = 20.0;
    let form_w = ((content_w - split_gap) * 0.46).max(240.0);
    let form_rect = egui::Rect::from_min_size(card_rect.min, egui::vec2(form_w, ADD_CARD_H));
    let health_rect = egui::Rect::from_min_max(egui::pos2(card_rect.left() + form_w + split_gap, card_rect.top()), card_rect.max);
    draw_add_symbol_card(ui, form_rect, &mut draft, recording_active, tx, pane, recording);
    // The panel's "top up under-sampled" button is suppressed while a per-tile
    // record modal is open (`!recording_active`), so its click can't race the
    // modal or double-open the record tap.
    let top_up = draw_training_health(ui, health_rect, &cards, !recording_active);
    ui.data_mut(|d| d.insert_temp(draft_id, draft));
    ui.add_space(20.0);

    // `ui.scope` so the amber scroll-handle theming (see
    // `theme::style_scrollbar`) is local to this one `ScrollArea` -- its
    // content below is entirely custom-painted tiles (no standard egui
    // widgets), so nothing inside inherits the override either.
    ui.scope(|ui| {
        theme::style_scrollbar(ui);
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            // Column count derives from the actual available width so a narrow
            // window never packs more columns than fit -- the old hard-fixed
            // `GRID_COLS = 7` sheared/clipped the last column when the window
            // was narrower than 7 tiles wide. `tile_w` is then computed from
            // that same `cols`, so every tile in a row is guaranteed to be a
            // full tile -- there's never a column the row math didn't budget
            // space for.
            let cols = grid_cols(content_w, TILE_MIN_W, GRID_GAP);
            let tile_w = ((content_w - (cols as f32 - 1.0) * GRID_GAP) / cols as f32).max(1.0);

            for row in cards.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GRID_GAP;
                    for (label, count, action, gesture) in row {
                        let (cell_rect, _) = ui.allocate_exact_size(egui::vec2(tile_w, CELL_H), egui::Sense::hover());
                        let is_selected = selected.as_deref() == Some(label.as_str());
                        let clicked = draw_char_tile(
                            ui,
                            cell_rect,
                            label,
                            *count,
                            action,
                            gesture,
                            is_selected,
                            recording_active,
                            tx,
                            pane,
                            recording,
                            &mut delete_label,
                        );
                        if clicked {
                            selected = Some(label.clone());
                        }
                    }
                });
                ui.add_space(ROW_GAP);
            }
        });
    });

    ui.data_mut(|d| d.insert_temp(selected_tile_id(), selected));

    // Deferred so a mid-loop delete can never shift another tile's
    // already-captured index out from under it (see the `cards` comment
    // above).
    if let Some(label) = delete_label {
        samples.retain(|s| s.label != label);
        match store::save(crate::paths::templates_file(), samples) {
            Ok(()) => ui.data_mut(|d| d.remove::<String>(delete_error_id())),
            Err(e) => ui.data_mut(|d| d.insert_temp(delete_error_id(), e.to_string())),
        }
        let _ = tx.send(RuntimeMsg::TemplatesChanged);
    }
    let delete_error: Option<String> = ui.data_mut(|d| d.get_temp(delete_error_id()));
    if let Some(e) = delete_error {
        ui.colored_label(ERROR_RED, format!("Couldn't save after deleting: {e}"));
    }

    if recording.is_some() {
        record_modal(ui.ctx(), pane, recording, samples, tx, clash_margin, consistency_threshold);
    }

    top_up.map(CharactersAction::TopUpUnderSampled)
}

impl RecordingSession {
    /// A session pre-loaded with a captured pending gesture and its
    /// similarity advisory, for the `ui_probe` screenshot harness to render
    /// the record modal's advisory note directly (Task 10) without a live
    /// trackpad draw-pause cycle. Not used by the running app -- real
    /// sessions only ever come from `start_recording`, with `pending`/
    /// `advisory` filled in by `record_modal`'s poll.
    pub fn preview_with_advisory(label: impl Into<String>, action: Action, gesture: Gesture, advisory: impl Into<String>) -> Self {
        Self { label: label.into(), action, captured: 0, pending: Some(gesture), advisory: Some(advisory.into()) }
    }
}

/// Kick off a recording session for `label`/`action`: opens the
/// `RecordPane` tap (so the runtime starts forwarding contact events here
/// instead of the live controller) and installs the session that makes
/// `show` render the modal starting next frame.
fn start_recording(
    recording: &mut Option<RecordingSession>,
    pane: &mut RecordPane,
    tx: &Sender<RuntimeMsg>,
    label: String,
    action: Action,
) {
    pane.begin(tx);
    *recording = Some(RecordingSession { label, action, captured: 0, pending: None, advisory: None });
}

/// The toolbar row: a plain page title on the left and a right-aligned
/// `N SYMBOLS` count -- no control here anymore. This used to also carry a
/// second `+ Add Symbol` entry point (a button plus its own label field)
/// into the same flow the "Add symbol" card below drives; Brett found the
/// two side by side read as redundant/confusing ("weird + add symbol
/// button... that's not a button, apparently"), so this consolidates to the
/// card as the ONE place to add a symbol (see `draw_add_symbol_card`) and
/// leaves the toolbar purely informational.
fn draw_toolbar(ui: &mut egui::Ui, rect: egui::Rect, symbol_count: usize) {
    let painter = ui.painter().clone();
    paint::draw_tracked_lc(
        &painter,
        rect.left(),
        rect.center().y,
        "CHARACTERS",
        paint::fid(15.0, paint::bahn()),
        paint::TEXT_PRIMARY,
        1.6,
    );
    paint::draw_tracked_right_center(
        &painter,
        rect.right(),
        rect.center().y,
        &format!("{symbol_count} SYMBOLS"),
        paint::fid(12.0, paint::mono()),
        paint::MICRO_LABEL,
        1.0,
    );
}

/// Applies `draft` as a new recording session if it's ready to (a non-blank
/// label, and no session already open), resetting the draft on success.
/// Called by the add-symbol card's `Record` button -- the ONE entry point
/// into this flow now that the toolbar's duplicate `+ Add Symbol` button/
/// label field is gone (see `draw_toolbar`). Kept as its own function rather
/// than inlined into the button's `clicked()` arm so the empty-Text-falls-
/// back-to-the-label rule stays in one place. Returns whether a session was
/// actually started.
fn try_add_symbol(
    draft: &mut AddSymbolDraft,
    recording_active: bool,
    tx: &Sender<RuntimeMsg>,
    pane: &mut RecordPane,
    recording: &mut Option<RecordingSession>,
) -> bool {
    if recording_active || draft.label.trim().is_empty() {
        return false;
    }
    // An untouched Text action (still the `Action::Text("")` default
    // `action_editor` seeds) falls back to typing the label itself -- most
    // symbols' action IS their label, so this saves re-typing it a second
    // time into the editor.
    let action = match &draft.action {
        Action::Text(s) if s.is_empty() => Action::Text(draft.label.clone()),
        other => other.clone(),
    };
    start_recording(recording, pane, tx, draft.label.clone(), action);
    *draft = AddSymbolDraft::default();
    true
}

/// Draft state for the "Add symbol" card: label text plus the shared
/// `widgets::action_editor`'s state, which lives directly in `action`
/// (the editor mutates it in place -- see `widgets.rs`). Kept in egui's
/// per-`Id` widget memory (via `Ui::data_mut`) rather than a `ProductApp`
/// field -- it's throwaway UI state, not app data.
#[derive(Clone)]
struct AddSymbolDraft {
    label: String,
    action: Action,
}

impl Default for AddSymbolDraft {
    fn default() -> Self {
        Self { label: String::new(), action: Action::Text(String::new()) }
    }
}

/// The "Add symbol" card -- the ONE place a symbol gets added now that the
/// toolbar's duplicate `+ Add Symbol` button/label field is gone (see
/// `draw_toolbar`): the label field, the full `Action` editor (Text/Key/
/// Chord), and a `Record` button gated on a non-empty label, each followed
/// by a one-line plain-language explainer so the fields don't need outside
/// context to make sense (Brett: "these fields still confuse me"). Sits
/// below the toolbar so setting a non-default action (a symbol whose action
/// isn't just typing itself) doesn't require any UI beyond this page.
#[allow(clippy::too_many_arguments)]
fn draw_add_symbol_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    draft: &mut AddSymbolDraft,
    recording_active: bool,
    tx: &Sender<RuntimeMsg>,
    pane: &mut RecordPane,
    recording: &mut Option<RecordingSession>,
) {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 12.0, "Add symbol");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui =
        ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "characters_add_symbol_inner", None);
    inner_ui.set_clip_rect(rect);

    inner_ui.horizontal(|ui| {
        ui.label("Label:");
        ui.add(
            egui::TextEdit::singleline(&mut draft.label)
                .id_source("characters_add_symbol_label")
                .hint_text("e.g. i")
                .desired_width(120.0),
        );
    });
    inner_ui.label(
        egui::RichText::new("The letter/symbol this is (e.g. \"a\") — and what it types, unless you set a custom action below.")
            .small()
            .weak(),
    );
    inner_ui.add_space(4.0);

    widgets::action_editor(&mut inner_ui, "characters_add_symbol_action", &mut draft.action);
    inner_ui.label(
        egui::RichText::new("What it types: literal text, a single key (Enter, Tab…), or a modifier combo (Ctrl+Z).")
            .small()
            .weak(),
    );
    inner_ui.add_space(4.0);

    let needs_label = draft.label.trim().is_empty();
    let can_record = !recording_active && !needs_label;
    inner_ui.horizontal(|ui| {
        // Record is gated on the label, so say so: a bare dimmed button
        // reads as "broken", not as "fill in the field above".
        if needs_label {
            ui.label(
                egui::RichText::new("Enter a label first — it names the symbol on its card.")
                    .small()
                    .weak(),
            );
        }
        if paint::chamfer_button(ui, "characters_add_symbol_record_btn", "Record", can_record).clicked()
            && can_record
        {
            try_add_symbol(draft, recording_active, tx, pane, recording);
        }
        // Once there's a label, explain what clicking Record actually does
        // instead of leaving the button to speak for itself.
        if !needs_label {
            ui.label(egui::RichText::new("Draw the symbol on the trackpad to capture it.").small().weak());
        }
    });
}

/// The recorded strokes, scaled to fit `rect` and drawn as real glowing
/// amber ink (`paint::ink`) rather than the synthetic letterform the mock
/// used as a placeholder. Fits the gesture's own bounding box rather than
/// mapping raw 0..1 trackpad space, so a letter drawn in one corner of the
/// pad still fills the tile and stays legible -- same fit `preview` (below,
/// kept for the record modal) computes.
fn tile_ink(painter: &egui::Painter, rect: egui::Rect, gesture: &Gesture) {
    let pts: Vec<crate::geom::Point> =
        gesture.strokes.iter().flat_map(|s| s.points.iter().copied()).collect();
    if pts.len() < 2 {
        return;
    }
    let (minx, miny, maxx, maxy) = crate::geom::bounding_box(&pts);
    let (w, h) = ((maxx - minx).max(1e-3), (maxy - miny).max(1e-3));
    let pad = 8.0;
    let scale = ((rect.width() - 2.0 * pad) / w).min((rect.height() - 2.0 * pad) / h);
    let (cx, cy) = ((minx + maxx) * 0.5, (miny + maxy) * 0.5);
    let map = |p: crate::geom::Point| {
        egui::pos2(rect.center().x + (p.x - cx) * scale, rect.center().y + (p.y - cy) * scale)
    };
    for stroke in &gesture.strokes {
        let mapped: Vec<egui::Pos2> = stroke.points.iter().map(|&p| map(p)).collect();
        paint::ink(painter, &mapped, paint::AMBER, 2.6, false);
    }
}

/// One grid tile: the chamfered ink card (dot grid + the label's real
/// recorded stroke, amber-glow-bordered when `selected`), then its caption
/// (glyph, sample count, `TYPES "..."` action micro-label) and REC/DEL
/// buttons below. `cell_rect` is pre-allocated by the caller at a known
/// size *before* this draws into it -- `egui::Frame`'s width isn't known
/// until its closure has run, so a row layout can't tell in advance that
/// the next cell won't fit if sizing happened only during the draw itself.
/// Training-health panel beside the Add-symbol form: $P/$1 accuracy climbs
/// sharply from 1-2 to 3-5 samples per symbol, so this surfaces how many
/// symbols are under-sampled and a coverage grid of a-z / 0-9 at a glance --
/// turning "27 symbols trained" from a bare count into an actionable read.
///
/// When `enabled` (no record modal is open) and at least one symbol is under
/// the 3-sample target, it draws a "Top up under-sampled" button and returns
/// `Some(labels)` -- exactly the under-sampled labels -- on the frame it is
/// clicked, for the caller to launch a wizard scoped to them. Otherwise `None`.
fn draw_training_health(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    cards: &[(String, usize, Action, Gesture)],
    enabled: bool,
) -> Option<Vec<String>> {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Training health");

    let trained: std::collections::HashMap<&str, usize> = cards.iter().map(|(l, c, ..)| (l.as_str(), *c)).collect();
    // Under-sampled = every canonical a-z / 0-9 symbol with fewer than 3
    // samples, counting a never-recorded symbol (absent from `cards`) as 0 -- so
    // both the count and the "top up" set match the coverage grid below, where a
    // missing symbol shows muted. a-z-then-0-9 order is also the order the
    // wizard will walk them.
    let under_labels: Vec<String> = ('a'..='z')
        .chain('0'..='9')
        .map(|c| c.to_string())
        .filter(|l| trained.get(l.as_str()).copied().unwrap_or(0) < 3)
        .collect();
    let under = under_labels.len();

    let x = rect.left() + 16.0;
    let mut y = rect.top() + 44.0;
    // Split the two under-sampled populations: "4 trained · 36 under 3
    // samples" read as a contradiction (36 > 4 looks like a bug) because the
    // under-count includes every never-recorded symbol. Untrained and
    // needs-more are different states (the coverage grid below already colors
    // them differently), so name them separately; drop whichever is zero.
    let untrained = under_labels.iter().filter(|l| !trained.contains_key(l.as_str())).count();
    let need_more = under - untrained;
    let mut stat = format!("{} trained", cards.len());
    if untrained > 0 {
        stat.push_str(&format!("  \u{b7}  {untrained} untrained"));
    }
    if need_more > 0 {
        stat.push_str(&format!("  \u{b7}  {need_more} need more samples"));
    }
    let stat_color = if under > 0 { paint::WARNING } else { paint::AMBER_DIM };
    paint::draw_tracked_lt(&painter, egui::pos2(x, y), &stat.to_uppercase(), paint::fid(11.0, paint::bahn()), stat_color, 1.0);
    y += 26.0;

    // Coverage grid: a cell per symbol, amber when trained (dim-amber if
    // under-sampled), muted when missing. `to_string()` keys match the labels.
    let cell = 20.0;
    let cgap = 3.0;
    let draw_run = |chars: &[char], y0: f32, per_row: usize| {
        for (i, &ch) in chars.iter().enumerate() {
            let cx = x + (i % per_row) as f32 * (cell + cgap);
            let cy = y0 + (i / per_row) as f32 * (cell + cgap);
            let cr = egui::Rect::from_min_size(egui::pos2(cx, cy), egui::vec2(cell, cell));
            let text_color = match trained.get(ch.to_string().as_str()).copied() {
                Some(c) if c >= 3 => paint::AMBER,
                Some(_) => paint::AMBER_DIM,
                None => paint::TEXT_MUTED,
            };
            painter.add(egui::Shape::convex_polygon(paint::chamfer_uniform(cr, 3.0), paint::WELL_FILL, egui::Stroke::new(1.0, paint::CARD_BORDER)));
            painter.text(cr.center(), egui::Align2::CENTER_CENTER, ch.to_string(), paint::fid(11.0, paint::bahn()), text_color);
        }
    };
    let az: Vec<char> = ('a'..='z').collect();
    draw_run(&az, y, 13);
    y += 2.0 * (cell + cgap) + 6.0;
    let digits: Vec<char> = ('0'..='9').collect();
    draw_run(&digits, y, 13);

    // "Top up under-sampled" button, anchored to the panel bottom (clear of the
    // coverage grid above). Only offered when there's something to fix AND no
    // record modal is open. Clicking it hands the under-sampled labels up so
    // `ProductApp` can launch the wizard over just them -- the one-click
    // completion of the warning this panel already shows.
    if !enabled || under == 0 {
        return None;
    }
    let btn_h = 30.0;
    // No lower floor: a thin panel (below the app's min window size) shrinks the
    // button with it rather than overflowing the panel into the gutter.
    let btn_w = (rect.width() - 32.0).clamp(0.0, 300.0);
    let btn_rect = egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - btn_h - 14.0), egui::vec2(btn_w, btn_h));
    let resp = ui.interact(btn_rect, ui.id().with("characters_topup"), egui::Sense::click());
    let hovered = resp.hovered();
    let pts = paint::chamfer_uniform(btn_rect, 5.0);
    let border = if hovered { paint::AMBER } else { paint::AMBER_DIM };
    painter.add(egui::Shape::convex_polygon(pts.clone(), paint::WELL_FILL, egui::Stroke::new(1.0, border)));
    if hovered {
        for &(w, a) in &paint::GLOW_PASSES {
            painter.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(w, paint::glow_color(paint::AMBER, a))));
        }
    }
    // "Train N symbols" covers both populations (untrained + needs-more)
    // without re-litigating the count split in a button label.
    let label = format!("Train {under} symbols");
    paint::draw_tracked_center(&painter, btn_rect.center(), &label.to_uppercase(), paint::fid(11.0, paint::bahn()), border, 1.0);

    if resp.clicked() {
        Some(under_labels)
    } else {
        None
    }
}

/// The DEL/confirm button's reserved width: the wider of its two possible
/// labels -- unarmed `"DEL"` and armed `"SURE?"` -- at `TILE_BTN_H`/
/// `TILE_BTN_FONT`. Both states are drawn at this ONE fixed width (via
/// `chamfer_button_fixed_w` below) instead of each auto-sizing to its own
/// label the way `paint::chamfer_button_sized` does, so arming the confirm
/// can never grow the button. Before this fix, "SURE?" (wider than "DEL")
/// pushed the button's right edge past the tile's own right edge and into
/// the next column -- Brett hit this live 2026-07-22 (screenshots on the
/// Task 5 brief). At the real 7-column tile width the two-button row was
/// already tight even unarmed (`ADD SAMPLE` + a naturally-sized `DEL` used
/// ~137px of a ~127px tile, just narrowly absorbed by the inter-tile gap);
/// arming pushed the total to ~150px, which the gap could no longer hide.
/// Shortening the record button's label to `ADD` (see `draw_char_tile`)
/// frees the room this fix needed without touching `paint.rs` or growing
/// the tile.
fn tile_confirm_slot_width(painter: &egui::Painter) -> f32 {
    let font = paint::fid(TILE_BTN_FONT, paint::bahn());
    let pad_x = (TILE_BTN_H * 0.9).max(12.0);
    let del_w = paint::tracked_width(painter, "DEL", &font, 1.0);
    let sure_w = paint::tracked_width(painter, "SURE?", &font, 1.0);
    del_w.max(sure_w) + pad_x
}

/// `paint::chamfer_button_sized` with an explicit `width` instead of one
/// derived from `label`'s own text extent -- needed only for the DEL/confirm
/// slot (see `tile_confirm_slot_width`); every other button in the app still
/// sizes to its own label via the shared helper. Visuals (chamfer cut, glow,
/// fill, hover border) are identical to `chamfer_button_sized`; this just
/// reuses `paint`'s public primitives directly rather than adding a width
/// parameter to the shared widget (which every OTHER caller doesn't need).
#[allow(clippy::too_many_arguments)]
fn chamfer_button_fixed_w(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    active: bool,
    width: f32,
    height: f32,
    font_size: f32,
) -> egui::Response {
    let font = paint::fid(font_size, paint::bahn());
    let cut = (height * 0.18).clamp(3.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let resp = ui.interact(rect, ui.id().with(id_salt), egui::Sense::click());
    let pts = paint::chamfer_uniform(rect, cut);
    let p = ui.painter();
    if active {
        p.add(egui::Shape::convex_polygon(pts.clone(), paint::AMBER, egui::Stroke::new(1.0, paint::AMBER)));
        for &(w, a) in &paint::GLOW_PASSES {
            p.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(w, paint::glow_color(paint::AMBER, a))));
        }
        paint::draw_tracked_center(p, rect.center(), &label.to_uppercase(), font, paint::WINDOW_BG, 1.0);
    } else {
        let border = if resp.hovered() { paint::AMBER_DIM } else { paint::CARD_BORDER };
        p.add(egui::Shape::convex_polygon(pts, paint::WELL_FILL, egui::Stroke::new(1.0, border)));
        paint::draw_tracked_center(p, rect.center(), &label.to_uppercase(), font, paint::TEXT_MUTED, 1.0);
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn draw_char_tile(
    ui: &mut egui::Ui,
    cell_rect: egui::Rect,
    label: &str,
    count: usize,
    action: &Action,
    gesture: &Gesture,
    selected: bool,
    recording_active: bool,
    tx: &Sender<RuntimeMsg>,
    pane: &mut RecordPane,
    recording: &mut Option<RecordingSession>,
    delete_label: &mut Option<String>,
) -> bool {
    let painter = ui.painter().clone();
    let tile_rect = egui::Rect::from_min_size(cell_rect.min, egui::vec2(cell_rect.width(), TILE_CARD_H));

    let pts = paint::chamfer_uniform(tile_rect, 12.0);
    painter.add(egui::Shape::convex_polygon(pts.clone(), paint::CARD_FILL, egui::Stroke::new(1.0, paint::CARD_BORDER)));
    if selected {
        paint::draw_glow_closed(&painter, &pts, paint::AMBER, 1.6);
    }
    paint::draw_dot_grid(&painter, tile_rect.shrink(6.0));
    tile_ink(&painter, tile_rect.shrink(8.0), gesture);

    let tile_resp = ui.interact(tile_rect, ui.id().with(("characters_tile", label)), egui::Sense::click());

    // Compact caption block (scales with the small tile): glyph + sample
    // count on one row, the TYPES micro-label under it, then short REC/DEL.
    let cap_x = tile_rect.left();
    let cap_y = tile_rect.bottom() + 6.0;
    let glyph_rect = painter.text(
        egui::pos2(cap_x, cap_y),
        egui::Align2::LEFT_TOP,
        record::glyph_str(label),
        paint::fid(14.0, paint::bahn()),
        paint::TEXT_PRIMARY,
    );
    // Under-sampled symbols ($P wants 3-5) get an amber "needs more" tint on
    // the count instead of the neutral muted grey.
    let count_color = if count < 3 { paint::AMBER_DIM } else { paint::TEXT_MUTED };
    painter.text(
        egui::pos2(glyph_rect.right() + 7.0, cap_y + glyph_rect.height() * 0.5),
        egui::Align2::LEFT_CENTER,
        format!("{count} SAMPLE{}", if count == 1 { "" } else { "S" }),
        paint::fid(9.5, paint::mono()),
        count_color,
    );

    // Casing-truthful action label: uppercase the descriptor verb but keep the
    // typed payload literal, so a lowercase 'a' card reads TYPES "a" (what it
    // actually injects), not TYPES "A". `micro_label` upcases the whole string,
    // so the Text arm is drawn directly instead.
    let micro_y = cap_y + glyph_rect.height() + 4.0;
    let action_label = match action {
        // Invisible payloads in words, same rule as `Action::describe`.
        Action::Text(s) if s == " " => "TYPES SPACE".to_string(),
        Action::Text(s) if s.is_empty() => "NOT SET".to_string(),
        Action::Text(s) => format!("TYPES {s:?}"),
        other => other.describe().to_uppercase(),
    };
    paint::draw_tracked_lt(&painter, egui::pos2(cap_x, micro_y), &action_label, paint::fid(11.0, paint::bahn()), paint::MICRO_LABEL, 1.3);

    // DEL is a two-click confirm -- one mis-tap must not destroy a trained
    // symbol: the first click arms this label (button -> amber "SURE?"), a
    // second confirms. Clicking another tile's DEL re-arms to that label.
    let pending_del_id = egui::Id::new("characters_pending_del");
    let armed = ui.data(|d| d.get_temp::<String>(pending_del_id)).as_deref() == Some(label);

    let btn_rect = egui::Rect::from_min_size(egui::pos2(cap_x, micro_y + 18.0), egui::vec2(cell_rect.width(), TILE_BTN_H));
    let mut btn_ui =
        ui.child_ui_with_id_source(btn_rect, egui::Layout::left_to_right(egui::Align::Min), ("characters_tile_buttons", label), None);
    btn_ui.spacing_mut().item_spacing.x = 6.0;
    // Both buttons disabled while any session is open, on this tile or any
    // other, for the same one-session-consistency rule: `RecordPane` has
    // only one tap, so a second Record would orphan the first session's
    // unsaved pending gesture (see `record_modal`'s poll comment), and an
    // un-gated Delete could remove or resurrect-under-a-new-index the very
    // label a session in progress is about to save samples under. Simplest
    // consistent rule: the whole grid is read-only while the modal is open.
    // Label shortened from "ADD SAMPLE" -- at the real 7-column tile width
    // there isn't room for both a full-length ADD SAMPLE and the DEL/SURE?
    // slot on one row (see `tile_confirm_slot_width`). "ADD" (not "REC")
    // keeps the disambiguation the original REC -> ADD SAMPLE rename was
    // for -- it still reads as a different action than the Add-symbol
    // card's "Record" button, just shorter.
    if paint::chamfer_button_sized(&mut btn_ui, &format!("characters_rec_{label}"), "ADD", false, TILE_BTN_H, TILE_BTN_FONT).clicked()
        && !recording_active
    {
        start_recording(recording, pane, tx, label.to_string(), action.clone());
    }
    let del_text = if armed { "SURE?" } else { "DEL" };
    let del_slot_w = tile_confirm_slot_width(&painter);
    if chamfer_button_fixed_w(&mut btn_ui, &format!("characters_del_{label}"), del_text, armed, del_slot_w, TILE_BTN_H, TILE_BTN_FONT).clicked()
        && !recording_active
    {
        if armed {
            *delete_label = Some(label.to_string());
            ui.data_mut(|d| d.remove::<String>(pending_del_id));
        } else {
            ui.data_mut(|d| d.insert_temp(pending_del_id, label.to_string()));
        }
    }

    tile_resp.clicked()
}

/// The just-finished pending gesture, scaled to fit the modal's canvas and
/// drawn as static amber ink (no lead dot -- unlike the live pane, there's
/// no finger moving right now, this is a captured, at-rest sample). Fits
/// the gesture's own bounding box rather than mapping raw 0..1 trackpad
/// space, so a letter drawn in one corner of the pad still fills the
/// preview and stays legible. Chamfered dark panel + dot grid to match
/// `RecordPane::paint`'s live canvas, so the modal doesn't visibly swap
/// chrome underneath the user when a pause lands and `pending` fills in.
fn preview(ui: &mut egui::Ui, gesture: &Gesture, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    paint::draw_card(&painter, rect, 10.0, true);
    paint::draw_dot_grid(&painter, rect);

    let pts: Vec<crate::geom::Point> =
        gesture.strokes.iter().flat_map(|s| s.points.iter().copied()).collect();
    if pts.len() < 2 {
        return;
    }
    let (minx, miny, maxx, maxy) = crate::geom::bounding_box(&pts);
    let (w, h) = ((maxx - minx).max(1e-3), (maxy - miny).max(1e-3));
    let pad = 8.0;
    let scale = ((rect.width() - 2.0 * pad) / w).min((rect.height() - 2.0 * pad) / h);
    let (cx, cy) = ((minx + maxx) * 0.5, (miny + maxy) * 0.5);
    let map = |p: crate::geom::Point| {
        egui::pos2(rect.center().x + (p.x - cx) * scale, rect.center().y + (p.y - cy) * scale)
    };
    for stroke in &gesture.strokes {
        let mapped: Vec<egui::Pos2> = stroke.points.iter().map(|&p| map(p)).collect();
        paint::ink(&painter, &mapped, paint::AMBER, 2.6, false);
    }
}

/// Fixed footprint of the modal's chamfered panel -- the canvas plus enough
/// headroom for the header, micro-label, session counter, button row, and a
/// reserved line for the save error, so the background (drawn once, up
/// front) never has to guess its own size from content that hasn't laid out
/// yet. Generous rather than exact: any slack just reads as a bit of extra
/// bottom padding inside the card.
const MODAL_CANVAS: egui::Vec2 = egui::vec2(380.0, 240.0);
const MODAL_PAD: f32 = 20.0;
const MODAL_PANEL: egui::Vec2 = egui::vec2(
    MODAL_CANVAS.x + MODAL_PAD * 2.0,
    460.0,
);

/// The on-trackpad recording modal: only ever called while `recording` is
/// `Some`. Polls `pane` every frame regardless of which button (if any) is
/// pressed this frame -- pause segmentation depends on the *absence* of
/// events, so it has to keep being checked even while the user's finger
/// sits still (see `RecordPane::poll`), which is also why this forces
/// continuous repaints for as long as the modal is open.
///
/// Restyled in Task 8 into the amber ink-on-dark chamfered-panel look; every
/// poll/save/discard/done decision below is byte-for-byte the same control
/// flow the pre-overhaul modal ran, only the drawing changed.
#[allow(clippy::too_many_arguments)]
fn record_modal(
    ctx: &egui::Context,
    pane: &mut RecordPane,
    recording: &mut Option<RecordingSession>,
    samples: &mut Vec<TemplateSample>,
    tx: &Sender<RuntimeMsg>,
    clash_margin: f32,
    consistency_threshold: f32,
) {
    ctx.request_repaint();

    // Keyboard-only controls (Save/Discard/Done), for the same reason the
    // wizard is: a trackpad tap on an on-screen button here would be captured
    // as the next `pending` gesture and a following Save could bank it. Read
    // the keys once, up front (consume_key removes them from the queue).
    pane.set_armed(ctx.input(|i| i.viewport().focused).unwrap_or(true));
    let (save_key, discard_key, done_key) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
        )
    });
    // Surrender any lingering keyboard focus (e.g. the Add-symbol label field
    // beneath this modal) so it can't intercept those keys. The modal has no
    // text fields of its own, so this is harmless.
    if let Some(id) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }

    if let Some(gesture) = pane.poll() {
        if let Some(session) = recording.as_mut() {
            // Non-blocking similarity advisory (design spec §D), computed
            // against the full current sample set the same way the wizard
            // does -- purely informational, never gates the Save button
            // below.
            session.advisory = similarity::advisory_text(
                &session.label,
                similarity::clash(&gesture, &session.label, samples, clash_margin),
                similarity::self_match(&gesture, &session.label, samples, consistency_threshold),
            );
            // Overwrites any not-yet-saved previous gesture: this v1 flow
            // expects one draw-pause-Save cycle at a time. Drawing a second
            // character before saving the first just replaces the pending
            // one rather than queuing it -- acceptable for a training UI
            // where the user is watching the count and clicking Save after
            // each character.
            session.pending = Some(gesture);
        }
    }

    let mut close = false;
    // `egui::Window` draws its own frame by default; disarm both that and
    // its title bar so the only chrome on screen is the chamfered panel we
    // paint ourselves below (the label glyph + action line stands in for
    // the title).
    egui::Window::new("Recording")
        .collapsible(false)
        .resizable(false)
        .title_bar(false)
        .frame(egui::Frame::none())
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            let Some(session) = recording.as_mut() else { return };

            let (panel_rect, _) = ui.allocate_exact_size(MODAL_PANEL, egui::Sense::hover());
            paint::draw_card(ui.painter(), panel_rect, 12.0, true);

            let inner = panel_rect.shrink2(egui::vec2(MODAL_PAD, MODAL_PAD));
            let mut col = ui.child_ui_with_id_source(
                inner,
                egui::Layout::top_down(egui::Align::Min),
                "record_modal_inner",
                None,
            );
            col.set_clip_rect(panel_rect);

            col.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(record::glyph_str(&session.label))
                        .font(paint::fid(26.0, paint::bahn()))
                        .color(paint::TEXT_PRIMARY),
                );
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(session.action.describe())
                        .font(paint::fid(12.5, paint::mono()))
                        .color(paint::TEXT_MUTED),
                );
            });
            col.add_space(14.0);

            // `RecordPane::poll` hands the finished strokes over when the
            // pause lands, which empties the pane -- so painting the pane
            // alone would blank the canvas at the exact moment a sample was
            // captured, reading as "nothing happened". Show the captured
            // gesture until it is saved or discarded; show the live pane
            // only while there is nothing pending.
            match &session.pending {
                Some(gesture) => preview(&mut col, gesture, MODAL_CANVAS),
                None => pane.paint(&mut col, MODAL_CANVAS),
            }
            col.add_space(12.0);

            // Non-blocking similarity advisory (design spec §D) for the
            // pending gesture, shown as a wrapped amber note -- same wording
            // the wizard uses (`similarity::advisory_text`), never gating
            // Save below. A real egui `Label` (not raw `Painter::text`, which
            // the wizard's centered single-line version uses) so a combined
            // clash+self-match message wraps inside the narrow modal column
            // instead of overrunning the panel.
            if let Some(adv) = session.advisory.as_deref() {
                col.add(egui::Label::new(
                    egui::RichText::new(adv).font(paint::fid(12.5, paint::bahn())).color(paint::WARNING),
                ).wrap());
                col.add_space(8.0);
            }

            let micro_pos = col.cursor().min;
            if session.pending.is_some() {
                // Short enough to fit the modal's inner width unclipped --
                // the longer "press ENTER to save (drawing again replaces
                // it)" wording overran the clip rect mid-word.
                paint::micro_label(col.painter(), micro_pos, "Sample ready — ENTER saves · redraw replaces");
            } else {
                paint::micro_label(col.painter(), micro_pos, "Draw on the trackpad — pause finishes a sample");
            }
            col.add_space(18.0);

            let counter_pos = col.cursor().min;
            paint::draw_tracked_lt(
                col.painter(),
                counter_pos,
                &format!("Saved this session: {}", session.captured),
                paint::fid(12.0, paint::mono()),
                paint::TEXT_MUTED,
                0.5,
            );
            col.add_space(22.0);

            let has_pending = session.pending.is_some();
            // Keyboard-driven Save / Discard (Done/Escape handled after the
            // closure). Same effect the buttons had, minus the tap that used to
            // pollute capture.
            if save_key && has_pending {
                if let Some(gesture) = session.pending.take() {
                    samples.push(TemplateSample {
                        label: session.label.clone(),
                        action: session.action.clone(),
                        gesture,
                        source: store::SampleSource::User,
                    });
                    match store::save(crate::paths::templates_file(), samples) {
                        Ok(()) => ui.data_mut(|d| d.remove::<String>(modal_save_error_id())),
                        Err(e) => ui.data_mut(|d| d.insert_temp(modal_save_error_id(), e.to_string())),
                    }
                    let _ = tx.send(RuntimeMsg::TemplatesChanged);
                    session.captured += 1;
                    session.advisory = None;
                }
            }
            if discard_key && has_pending {
                session.pending = None;
                session.advisory = None;
                // Flush any just-drawn-but-unfinalized stroke so it can't
                // reappear as the next pending gesture.
                pane.discard();
            }
            let legend_pos = col.cursor().min;
            draw_modal_key_legend(col.painter(), legend_pos, has_pending);

            let save_error: Option<String> = col.data_mut(|d| d.get_temp(modal_save_error_id()));
            if let Some(e) = save_error {
                col.add_space(8.0);
                col.colored_label(paint::WARNING, format!("Couldn't save: {e}"));
            }
        });

    if done_key {
        close = true;
    }
    if close {
        pane.end(tx);
        *recording = None;
        ctx.data_mut(|d| d.remove::<String>(modal_save_error_id()));
    }
}

/// The modal's keyboard-hint row (replaces the Save/Discard/Done buttons).
/// Left-aligned, two-tone: key tokens bright, verbs muted -- SAVE/DISCARD dim
/// further to `TEXT_MUTED` when nothing is pending (nothing to act on), the way
/// the old buttons greyed out. ASCII tokens only (font has no `⌫`/arrow glyph).
fn draw_modal_key_legend(painter: &egui::Painter, top_left: egui::Pos2, has_pending: bool) {
    let font = paint::fid(11.0, paint::bahn());
    let tr = 1.0;
    let (gap_pair, gap_group) = (6.0, 20.0);
    let cy = top_left.y + 8.0;
    let verb = |on: bool| if on { paint::AMBER_DIM } else { paint::TEXT_MUTED };
    let mut x = top_left.x;
    x = paint::draw_tracked_lc(painter, x, cy, "ENTER", font.clone(), paint::AMBER_DIM, tr) + gap_pair;
    x = paint::draw_tracked_lc(painter, x, cy, "SAVE", font.clone(), verb(has_pending), tr) + gap_group;
    x = paint::draw_tracked_lc(painter, x, cy, "DEL", font.clone(), paint::AMBER_DIM, tr) + gap_pair;
    x = paint::draw_tracked_lc(painter, x, cy, "DISCARD", font.clone(), verb(has_pending), tr) + gap_group;
    x = paint::draw_tracked_lc(painter, x, cy, "ESC", font.clone(), paint::AMBER_DIM, tr) + gap_pair;
    let _ = paint::draw_tracked_lc(painter, x, cy, "DONE", font.clone(), paint::TEXT_MUTED, tr);
}
