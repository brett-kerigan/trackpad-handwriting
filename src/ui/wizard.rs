//! The guided training wizard: a fluid, trackpad-driven recording sequence
//! walking the user through a-z then 0-9, one symbol at a time. It captures
//! the *user's own* hand — it names WHICH symbol to draw ("Draw: a") but never
//! prescribes HOW (no canonical ghost, no "draw this shape" target). Each
//! finished gesture is one captured sample; a short pause after a sample either
//! collects another (finger back down) or auto-advances (idle elapses). The
//! mouse is only for the exception buttons (Back / Skip / Quit). It is a
//! chromeless full-window takeover, shown in place of the normal rail/topbar
//! shell while `ProductApp::wizard` is `Some`.
//!
//! Two halves, deliberately split so the risky logic is testable without an
//! `egui::Context`:
//!
//!  * [`Wizard`] -- the pure, egui-free state machine (symbol order, per-symbol
//!    capture, auto-advance at `TARGET`, idle-accept, Back/Skip). Fully
//!    unit-tested below.
//!  * [`save_accepted`] -- the pure save-on-accept helper (preset->user
//!    replacement). Unit-tested below.
//!  * the view (`show`/`render_training`) -- reuses `RecordPane` exactly as
//!    `characters.rs` does (begin/poll/end + immediate `store::save` +
//!    `TemplatesChanged`), so the runtime capture path is the proven one; the
//!    layout is screenshot-verified via `ui_probe`, and the live idle/contact
//!    path is verified on real hardware.
//!
//! Windows-gated as a whole (like `characters`/`settings`), because the view
//! drives `RecordPane::begin`/`end` and the runtime channel, both of which are
//! `#[cfg(windows)]`. The state-machine + save-helper tests still run on this
//! (Windows) build target.

use super::record;
use super::paint;
use crate::action::Action;
use crate::model::Gesture;
use crate::recognizer::similarity;
use crate::recognizer::store::{self, SampleSource, TemplateSample};
use crate::runtime::{RuntimeMsg, Shared};
use eframe::egui::{pos2, vec2, Align, Align2, Key, Layout, Modifiers, Painter, Rect, Shape, Stroke, Ui};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------
// Tunable capture constants.
// ---------------------------------------------------------------------

/// Samples to collect per symbol before auto-advancing. Tunable.
const TARGET: usize = 3;
/// How long with NO trackpad contact -- after at least one sample has been
/// captured for the current symbol -- before auto-accepting what's captured
/// and advancing to the next symbol. Tunable.
const ADVANCE_IDLE: Duration = Duration::from_millis(1000);

// ---------------------------------------------------------------------
// State machine -- pure, egui-free, fully unit-tested.
// ---------------------------------------------------------------------

/// The scripted training sequence: a-z then 0-9 (36 symbols), an index into
/// it, and the gestures captured so far for the *current* symbol (up to
/// `TARGET`). Owns no egui/runtime state -- the view drives it.
pub struct Wizard {
    order: Vec<String>,
    idx: usize,
    captured: Vec<Gesture>,
}

impl Wizard {
    /// The a-z-then-0-9 order the wizard always walks, as owned `String`s so
    /// `current()` can hand one back without borrowing.
    fn default_order() -> Vec<String> {
        ('a'..='z').chain('0'..='9').map(|c| c.to_string()).collect()
    }

    /// A fresh wizard at the first symbol, nothing captured yet.
    pub fn new() -> Self {
        Self { order: Self::default_order(), idx: 0, captured: Vec::new() }
    }

    /// A fresh wizard that walks only `order` (in the given sequence) instead
    /// of the full a-z-0-9 set -- the "top up under-sampled" entry point, which
    /// hands in exactly the labels below the sample target. An empty `order`
    /// yields an already-`finished` wizard (the caller shouldn't launch one,
    /// but it must never panic or hang).
    pub fn with_order(order: Vec<String>) -> Self {
        Self { order, idx: 0, captured: Vec::new() }
    }

    /// The symbol currently being trained, or `None` once all 36 are done.
    pub fn current(&self) -> Option<String> {
        self.order.get(self.idx).cloned()
    }

    /// Whether every symbol has been walked past (captured, skipped, or a mix).
    pub fn finished(&self) -> bool {
        self.idx >= self.order.len()
    }

    /// `(done, total)` for the progress bar: `done` is how many symbols have
    /// been advanced past, `total` is always 36.
    pub fn progress(&self) -> (usize, usize) {
        (self.idx.min(self.order.len()), self.order.len())
    }

    /// How many samples have been captured for the current symbol so far.
    pub fn captured_count(&self) -> usize {
        self.captured.len()
    }

    /// Drain the current symbol's captured gestures and advance to the next.
    /// Returned so the caller can persist them (the save-on-accept path).
    fn drain_and_advance(&mut self) -> Vec<Gesture> {
        let g = std::mem::take(&mut self.captured);
        self.idx += 1;
        g
    }

    /// Record one finished gesture as a captured sample of the current symbol.
    /// When this reaches `TARGET`, the symbol auto-accepts: the captured
    /// gestures are drained and the wizard advances, returning them for the
    /// caller to persist. Otherwise returns `None` (keep collecting). No-op
    /// (returns `None`) once finished.
    pub fn on_gesture(&mut self, gesture: Gesture) -> Option<Vec<Gesture>> {
        if self.finished() {
            return None;
        }
        self.captured.push(gesture);
        if self.captured.len() >= TARGET {
            Some(self.drain_and_advance())
        } else {
            None
        }
    }

    /// The idle timer elapsed. If at least one sample is captured for the
    /// current symbol, auto-accept them and advance (returning them to
    /// persist); otherwise a no-op returning `None` -- an undrawn symbol is
    /// never auto-skipped.
    pub fn on_idle_elapsed(&mut self) -> Option<Vec<Gesture>> {
        if self.finished() || self.captured.is_empty() {
            return None;
        }
        Some(self.drain_and_advance())
    }

    /// Go back to the previous symbol, discarding any just-captured (unsaved)
    /// samples for the current one so it is re-collected from scratch. At the
    /// first symbol it only clears the captured buffer (no underflow).
    pub fn on_back(&mut self) {
        self.captured.clear();
        if self.idx > 0 {
            self.idx -= 1;
        }
    }

    /// Leave the current symbol untrained and advance immediately, discarding
    /// any captured samples. No-op once finished.
    pub fn on_skip(&mut self) {
        if self.finished() {
            return;
        }
        self.captured.clear();
        self.idx += 1;
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------
// Save-on-accept helper -- pure, unit-tested.
// ---------------------------------------------------------------------

/// Apply an accepted sample to the working set. If `label` currently has ONLY
/// canonical `Preset` samples (i.e. no `User` sample yet), those are removed
/// first so the user's first personal recording cleanly *replaces* the seeded
/// preset form; if a `User` sample already exists, the new one just appends.
/// Other labels are never touched.
pub fn save_accepted(samples: &mut Vec<TemplateSample>, label: &str, action: Action, gesture: Gesture) {
    let has_user = samples.iter().any(|s| s.label == label && s.source == SampleSource::User);
    let has_any = samples.iter().any(|s| s.label == label);
    if has_any && !has_user {
        // Preset-only label: drop the canonical seed(s) before the first User sample.
        samples.retain(|s| s.label != label);
    }
    samples.push(TemplateSample { label: label.to_string(), action, gesture, source: SampleSource::User });
}

// ---------------------------------------------------------------------
// View state (cross-frame), owned by `ProductApp`.
// ---------------------------------------------------------------------

/// Cross-frame state for the wizard flow, owned by `ProductApp` and borrowed
/// for one frame's `show`. The record tap is opened by `ProductApp` the moment
/// the wizard is launched (there is no longer a depth pre-prompt), so the
/// wizard is always "training" while active.
pub struct WizardState {
    /// The pure state machine.
    wizard: Wizard,
    /// Advisory from the last clash check on a captured sample.
    advisory: Option<String>,
    /// The most recent frame a trackpad contact was seen. Any frame with no
    /// contact for `ADVANCE_IDLE` (and at least one sample captured)
    /// auto-advances. Reset whenever a contact is present, on Back/Skip, and at
    /// construction so a fresh symbol never advances before it's drawn.
    last_contact_at: Instant,
    /// Whether this run came from onboarding's first-run path (the caller uses
    /// this to decide the landing behavior on finish).
    pub from_onboarding: bool,
}

impl WizardState {
    /// A fresh wizard at the first symbol.
    pub fn new(from_onboarding: bool) -> Self {
        Self { wizard: Wizard::new(), advisory: None, last_contact_at: Instant::now(), from_onboarding }
    }

    /// A fresh wizard scoped to just `labels` (the Characters "top up
    /// under-sampled" entry point). Never an onboarding run, so finishing
    /// returns to the shell without touching the `onboarded` flag.
    pub fn for_labels(labels: Vec<String>) -> Self {
        Self { wizard: Wizard::with_order(labels), advisory: None, last_contact_at: Instant::now(), from_onboarding: false }
    }

    /// A fresh state for the `ui_probe` screenshot harness to render the
    /// training screen directly. Not used by the running app.
    pub fn preview_training() -> Self {
        Self { wizard: Wizard::new(), advisory: None, last_contact_at: Instant::now(), from_onboarding: false }
    }

    /// Whether the wizard is active and thus holding the record tap open.
    /// Always `true` while a `WizardState` exists: `ProductApp` opens the tap
    /// (`record_pane.begin`) at launch, so there is no tap-less pre-prompt
    /// state anymore. `ui/mod.rs` keys the park/unpark tap-teardown on this,
    /// the way Characters keys it on `recording`.
    pub fn is_training(&self) -> bool {
        true
    }
}

/// What the wizard committed to this frame, handed back to `ui/mod.rs`.
pub enum WizardOutcome {
    /// Every symbol walked -- return to the normal shell.
    Finish,
    /// The user quit mid-session -- return to the normal shell (captured work
    /// is already saved, immediate-save style).
    Quit,
}

/// Borrowed inputs one frame of the wizard needs.
pub struct Params<'a> {
    pub tx: &'a Sender<RuntimeMsg>,
    pub samples: &'a mut Vec<TemplateSample>,
    pub pane: &'a mut record::RecordPane,
    pub state: &'a mut WizardState,
    /// Live runtime state -- read (like the Dashboard) for `contacts`, which
    /// drives the finger-down/idle detection that auto-advances.
    pub shared: &'a Arc<Mutex<Shared>>,
    pub clash_margin: f32,
}

// ---------------------------------------------------------------------
// View.
// ---------------------------------------------------------------------

const CANVAS_W: f32 = 440.0;
const CANVAS_H: f32 = 300.0;

/// What a training-screen button click asks for this frame.
#[derive(Clone, Copy, PartialEq)]
enum WizardButton {
    None,
    Back,
    Skip,
    Quit,
}

/// One frame of the wizard: read live contacts for idle detection, poll the
/// pane for a finished gesture (one captured sample), auto-advance on `TARGET`
/// or on idle, render the screen, and apply any exception button. Returns
/// `Some` on the frame the wizard finishes or the user quits.
pub fn show(ui: &mut Ui, params: Params) -> Option<WizardOutcome> {
    let Params { tx, samples, pane, state, shared, clash_margin } = params;

    // Already walked every symbol (e.g. the last advance ran off the end)?
    if state.wizard.current().is_none() {
        return Some(WizardOutcome::Finish);
    }

    // Live contact + device read -- the same short lock the Dashboard uses.
    // Any contact resets the idle baseline (finger back down => keep
    // collecting). Device status feeds the missing-driver warning below: a
    // first run goes STRAIGHT into this wizard, so if the driver isn't
    // installed this screen is where a new user silently strands.
    let (has_contact, device_missing) = shared
        .lock()
        .map(|s| (!s.contacts.is_empty(), s.device == crate::capture::DeviceStatus::Missing))
        .unwrap_or((false, false));
    if has_contact {
        state.last_contact_at = Instant::now();
    }

    // Focus gate: if the window loses focus mid-session, a stray tap that
    // lands (or the tap that refocuses us) must not become a sample.
    // `unwrap_or(true)` so a briefly-unknown focus never drops a legit draw.
    pane.set_armed(ui.input(|i| i.viewport().focused).unwrap_or(true));

    // A finished gesture from the pane = one captured sample for this symbol.
    if let Some(gesture) = pane.poll() {
        let label = state.wizard.current().unwrap();
        // Quiet advisory: cross-symbol clash only ("looks like your 'o'"). The
        // self-match/"low confidence" hedge is dropped -- it fired on sample 1
        // with nothing to compare against. `None` when clash is quiet.
        state.advisory = similarity::advisory_text(
            &label,
            similarity::clash(&gesture, &label, samples, clash_margin),
            None,
        );
        if let Some(committed) = state.wizard.on_gesture(gesture) {
            // Hit TARGET: persist and advance. Clear the advisory for the new symbol.
            commit(committed, &label, samples, tx);
            state.advisory = None;
        }
    }

    // Idle auto-advance: at least one sample captured and no contact for
    // `ADVANCE_IDLE`. An undrawn symbol (nothing captured) never advances --
    // `on_idle_elapsed` returns `None`.
    // `current()` guard (not `unwrap`): the `on_gesture` above can hit TARGET on
    // the final symbol and advance to finished in this same frame, so a frame
    // stall long enough to also satisfy the idle threshold would otherwise
    // unwrap `None` here and panic at the finish line.
    if !has_contact && state.last_contact_at.elapsed() >= ADVANCE_IDLE {
        if let Some(label) = state.wizard.current() {
            if let Some(committed) = state.wizard.on_idle_elapsed() {
                commit(committed, &label, samples, tx);
                state.advisory = None;
            }
        }
    }

    // An advance above may have run off the last symbol.
    let Some(label) = state.wizard.current() else {
        return Some(WizardOutcome::Finish);
    };

    let (done, total) = state.wizard.progress();
    let captured = state.wizard.captured_count();
    render_training(ui, &label, captured, state.advisory.as_deref(), done, total, pane, device_missing);

    // Navigation is KEYBOARD-only, never on-trackpad buttons: a button here
    // would capture the tap that clicks it as a bogus stroke (the exact bug
    // this replaced). Esc reaches egui only because `RecordPane::begin`'s
    // `SetTap` force_exits the controller -> FilterMode::Off, so
    // `suppress::key_hook` (which swallows Esc only while filter != Off) passes
    // it; the arrow/Backspace/Space keys the hook never touches. Keep those
    // coupled if the recording filter mode ever changes.
    let action = ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            WizardButton::Quit
        } else if i.consume_key(Modifiers::NONE, Key::Backspace) || i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            WizardButton::Back
        } else if i.consume_key(Modifiers::NONE, Key::ArrowRight) || i.consume_key(Modifiers::NONE, Key::Space) {
            WizardButton::Skip
        } else {
            WizardButton::None
        }
    });

    match action {
        WizardButton::Back => {
            // Flush any just-drawn-but-unsaved stroke so the redo doesn't
            // inherit it (and it can't resurface on the previous symbol).
            pane.discard();
            state.wizard.on_back();
            state.advisory = None;
            state.last_contact_at = Instant::now();
        }
        WizardButton::Skip => {
            pane.discard();
            state.wizard.on_skip();
            state.advisory = None;
            state.last_contact_at = Instant::now();
        }
        WizardButton::Quit => return Some(WizardOutcome::Quit),
        WizardButton::None => {}
    }

    if state.wizard.finished() {
        return Some(WizardOutcome::Finish);
    }
    None
}

/// Persist a batch of just-accepted gestures for `label` via the shared
/// save-on-accept path (preset->user replacement), then flush to disk and tell
/// the runtime to reload.
fn commit(gestures: Vec<Gesture>, label: &str, samples: &mut Vec<TemplateSample>, tx: &Sender<RuntimeMsg>) {
    for gesture in gestures {
        save_accepted(samples, label, Action::Text(label.to_string()), gesture);
    }
    store::save(crate::paths::templates_file(), samples).ok();
    let _ = tx.send(RuntimeMsg::TemplatesChanged);
}

/// Draw the training screen. Navigation is keyboard-driven (read in `show`),
/// so this paints a non-interactive key legend where clickable buttons used to
/// be -- nothing here can capture a trackpad tap.
#[allow(clippy::too_many_arguments)]
fn render_training(
    ui: &mut Ui,
    label: &str,
    captured: usize,
    advisory: Option<&str>,
    done: usize,
    total: usize,
    pane: &mut record::RecordPane,
    device_missing: bool,
) {
    let full = ui.max_rect();
    let painter = ui.painter().clone();
    paint::draw_hatch_alpha(&painter, full, 60);
    let cx = full.center().x;

    paint::draw_tracked_center(&painter, pos2(cx, full.top() + 42.0), "GUIDED TRAINING", paint::fid(12.0, paint::bahn()), paint::AMBER_DIM, 3.0);

    // Progress bar + count.
    let bar = Rect::from_min_size(pos2(cx - CANVAS_W / 2.0, full.top() + 74.0), vec2(CANVAS_W, 10.0));
    progress_bar(&painter, bar, done, total);
    painter.text(pos2(bar.right(), bar.top() - 8.0), Align2::RIGHT_BOTTOM, format!("{done} / {total}"), paint::fid(11.0, paint::mono()), paint::TEXT_MUTED);

    // Header: names WHICH symbol to draw, not HOW.
    paint::draw_tracked_center(
        &painter,
        pos2(cx, full.top() + 120.0),
        &format!("Draw:  {}", record::glyph_str(label)),
        paint::fid(34.0, paint::bahn()),
        paint::TEXT_PRIMARY,
        0.5,
    );

    // Canvas: the live record pane, clean -- no ghost, no canonical target.
    let canvas_top = full.top() + 160.0;
    let canvas = Rect::from_min_size(pos2(cx - CANVAS_W / 2.0, canvas_top), vec2(CANVAS_W, CANVAS_H));
    let mut child = ui.child_ui(canvas, Layout::top_down(Align::Min), None);
    pane.paint(&mut child, canvas.size());

    // "captured N / 3".
    paint::draw_tracked_center(
        &painter,
        pos2(cx, canvas.bottom() + 20.0),
        &format!("captured {captured} / {TARGET}"),
        paint::fid(13.0, paint::bahn()),
        paint::AMBER,
        1.5,
    );

    // The note slot: missing-device warning first (drawing instructions are
    // meaningless without a trackpad -- and a FIRST run lands here directly,
    // so this is where a driver-less new user would otherwise strand
    // silently), then any advisory caution, else the plain instruction line.
    let note_y = canvas.bottom() + 44.0;
    if device_missing {
        painter.text(
            pos2(cx, note_y),
            Align2::CENTER_TOP,
            "No trackpad detected \u{2014} install the mac-precision-touchpad driver first",
            paint::fid(12.5, paint::bahn()),
            paint::WARNING,
        );
    } else if let Some(adv) = advisory {
        painter.text(pos2(cx, note_y), Align2::CENTER_TOP, adv, paint::fid(13.0, paint::bahn()), paint::WARNING);
    } else {
        paint::draw_tracked_center(&painter, pos2(cx, note_y + 4.0), "Draw on the trackpad \u{2014} pause to move on", paint::fid(11.0, paint::bahn()), paint::MICRO_LABEL, 1.3);
    }

    // Navigation legend (keyboard-only). PAINTED, not a widget -- no
    // `ui.interact`, so a trackpad tap here yields no click and is only ever a
    // stroke, never navigation. That is the whole fix: the exception verbs
    // moved off the capture surface onto keys (read in `show`).
    draw_key_legend(&painter, cx, canvas.bottom() + 90.0);
}

/// The keyboard-hint row that replaced the Back/Skip/Quit buttons. Two-tone so
/// it reads as hints (bright key token, muted verb) rather than as buttons,
/// nudging the user toward the key instead of habit-tapping a dead area.
/// ASCII tokens only (`ESC`/`BKSP`/`SPACE`), because the app's font stack has
/// no glyph for `⌫`/arrows (they tofu -- same finding as `record::glyph_str`);
/// the arrow keys still work as unadvertised aliases (see `show`).
fn draw_key_legend(painter: &Painter, cx: f32, cy: f32) {
    let font = paint::fid(11.0, paint::bahn());
    let tr = 1.0;
    let pairs = [("ESC", "QUIT"), ("BKSP", "BACK"), ("SPACE", "SKIP")];
    let pair_gap = 6.0; // key token -> its verb
    let group_gap = 24.0; // group -> group
    let mut total = 0.0;
    for (i, (k, v)) in pairs.iter().enumerate() {
        total += paint::tracked_width(painter, k, &font, tr) + pair_gap + paint::tracked_width(painter, v, &font, tr);
        if i + 1 < pairs.len() {
            total += group_gap;
        }
    }
    let mut x = cx - total / 2.0;
    for (i, (k, v)) in pairs.iter().enumerate() {
        x = paint::draw_tracked_lc(painter, x, cy, k, font.clone(), paint::AMBER_DIM, tr) + pair_gap;
        x = paint::draw_tracked_lc(painter, x, cy, v, font.clone(), paint::TEXT_MUTED, tr);
        if i + 1 < pairs.len() {
            x += group_gap;
        }
    }
}

/// A chamfered progress track with an amber-dim fill proportional to `done`.
fn progress_bar(painter: &Painter, rect: Rect, done: usize, total: usize) {
    painter.add(Shape::convex_polygon(paint::chamfer_uniform(rect, 3.0), paint::WELL_FILL, Stroke::new(1.0, paint::CARD_BORDER)));
    let frac = if total == 0 { 0.0 } else { (done as f32 / total as f32).clamp(0.0, 1.0) };
    if frac > 0.0 {
        let fill = Rect::from_min_size(rect.min, vec2(rect.width() * frac, rect.height()));
        painter.rect_filled(fill.shrink(1.0), 0.0, paint::AMBER_DIM);
    }
}

// ---------------------------------------------------------------------
// Tests -- the state machine and the save helper (the view is screenshot-
// verified via `ui_probe`, and the live idle/contact path on real hardware).
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;
    use crate::model::Stroke;

    fn g(seed: f32) -> Gesture {
        Gesture { strokes: vec![Stroke { points: vec![Point { x: seed, y: 0.0 }, Point { x: seed, y: 1.0 }] }] }
    }
    fn sample(label: &str, src: SampleSource) -> TemplateSample {
        TemplateSample { label: label.into(), action: Action::Text(label.into()), gesture: g(0.5), source: src }
    }

    // ----- state machine -----

    #[test]
    fn order_is_a_to_z_then_0_to_9() {
        let w = Wizard::new();
        let (_, total) = w.progress();
        assert_eq!(total, 36);
        assert_eq!(w.order[0], "a");
        assert_eq!(w.order[25], "z");
        assert_eq!(w.order[26], "0");
        assert_eq!(w.order[35], "9");
    }

    #[test]
    fn with_order_walks_only_the_given_labels() {
        let mut w = Wizard::with_order(vec!["n".into(), "0".into()]);
        assert_eq!(w.progress(), (0, 2)); // total is the subset, not 36
        assert_eq!(w.current(), Some("n".to_string()));
        w.on_skip();
        assert_eq!(w.current(), Some("0".to_string()));
        w.on_skip();
        assert!(w.finished()); // and nothing after the subset
        assert_eq!(w.current(), None);
    }

    #[test]
    fn with_order_empty_is_immediately_finished() {
        let w = Wizard::with_order(Vec::new());
        assert!(w.finished());
        assert_eq!(w.current(), None);
        assert_eq!(w.progress(), (0, 0));
    }

    #[test]
    fn on_gesture_appends_without_advancing_below_target() {
        let mut w = Wizard::new();
        assert_eq!(w.current(), Some("a".to_string()));
        assert!(w.on_gesture(g(0.1)).is_none());
        assert_eq!(w.captured_count(), 1);
        assert!(w.on_gesture(g(0.2)).is_none());
        assert_eq!(w.captured_count(), 2);
        // Still on "a" -- under TARGET.
        assert_eq!(w.current(), Some("a".to_string()));
    }

    #[test]
    fn on_gesture_auto_advances_and_returns_samples_at_target() {
        let mut w = Wizard::new();
        assert!(w.on_gesture(g(0.1)).is_none());
        assert!(w.on_gesture(g(0.2)).is_none());
        // The TARGET-th gesture drains all three and advances.
        let committed = w.on_gesture(g(0.3)).expect("hitting TARGET returns the captured samples");
        assert_eq!(committed.len(), TARGET);
        assert_eq!(w.current(), Some("b".to_string()));
        assert_eq!(w.captured_count(), 0); // reset on the new symbol
    }

    #[test]
    fn on_idle_elapsed_accepts_and_advances_with_at_least_one_sample() {
        let mut w = Wizard::new();
        w.on_gesture(g(0.1)); // 1 captured, under TARGET
        let committed = w.on_idle_elapsed().expect("idle with >=1 captured commits + advances");
        assert_eq!(committed.len(), 1);
        assert_eq!(w.current(), Some("b".to_string()));
        assert_eq!(w.captured_count(), 0);
    }

    #[test]
    fn on_idle_elapsed_is_a_noop_with_nothing_captured() {
        let mut w = Wizard::new();
        assert!(w.on_idle_elapsed().is_none());
        // Never auto-skips an undrawn symbol.
        assert_eq!(w.current(), Some("a".to_string()));
        assert_eq!(w.progress(), (0, 36));
    }

    #[test]
    fn on_skip_advances_with_no_samples_and_clears_captured() {
        let mut w = Wizard::new();
        w.on_gesture(g(0.1)); // a: 1 captured
        w.on_skip();
        assert_eq!(w.current(), Some("b".to_string()));
        assert_eq!(w.captured_count(), 0);
    }

    #[test]
    fn on_back_returns_to_previous_symbol_clearing_captured() {
        let mut w = Wizard::new();
        w.on_skip(); // -> b
        w.on_gesture(g(0.1)); // b: 1 captured
        w.on_back(); // -> a, captured cleared
        assert_eq!(w.current(), Some("a".to_string()));
        assert_eq!(w.captured_count(), 0);
    }

    #[test]
    fn on_back_at_first_symbol_only_clears_no_underflow() {
        let mut w = Wizard::new();
        w.on_gesture(g(0.1)); // a: 1 captured
        w.on_back(); // still a, captured cleared
        assert_eq!(w.current(), Some("a".to_string()));
        assert_eq!(w.captured_count(), 0);
        assert_eq!(w.progress(), (0, 36));
    }

    #[test]
    fn wizard_finishes_after_last_symbol() {
        let mut w = Wizard::new();
        for _ in 0..36 {
            w.on_skip();
        }
        assert!(w.current().is_none());
        assert!(w.finished());
        assert_eq!(w.progress(), (36, 36));
        // Further actions are no-ops.
        assert!(w.on_gesture(g(0.1)).is_none());
        assert!(w.on_idle_elapsed().is_none());
        w.on_skip();
        assert_eq!(w.progress(), (36, 36));
        assert!(w.finished());
    }

    #[test]
    fn progress_tracks_advances() {
        let mut w = Wizard::new();
        assert_eq!(w.progress(), (0, 36));
        w.on_gesture(g(0.1));
        w.on_idle_elapsed(); // accept the one -> advance
        assert_eq!(w.progress(), (1, 36));
        w.on_skip();
        assert_eq!(w.progress(), (2, 36));
    }

    // ----- save-on-accept helper -----

    #[test]
    fn save_accepted_replaces_a_preset_only_label() {
        let mut samples = vec![sample("a", SampleSource::Preset)];
        save_accepted(&mut samples, "a", Action::Text("a".into()), g(0.9));
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].source, SampleSource::User);
        assert_eq!(samples[0].gesture.strokes[0].points[0].x, 0.9);
    }

    #[test]
    fn save_accepted_appends_when_user_samples_exist() {
        let mut samples = vec![sample("a", SampleSource::User)];
        save_accepted(&mut samples, "a", Action::Text("a".into()), g(0.9));
        assert_eq!(samples.len(), 2);
        assert!(samples.iter().all(|s| s.source == SampleSource::User));
    }

    #[test]
    fn save_accepted_keeps_preset_when_a_user_sample_already_exists() {
        let mut samples = vec![sample("a", SampleSource::Preset), sample("a", SampleSource::User)];
        save_accepted(&mut samples, "a", Action::Text("a".into()), g(0.9));
        assert_eq!(samples.len(), 3);
    }

    #[test]
    fn save_accepted_leaves_other_labels_untouched() {
        let mut samples = vec![sample("a", SampleSource::Preset), sample("b", SampleSource::Preset)];
        save_accepted(&mut samples, "a", Action::Text("a".into()), g(0.9));
        assert_eq!(samples.len(), 2);
        assert!(samples.iter().any(|s| s.label == "b" && s.source == SampleSource::Preset));
        assert!(samples.iter().any(|s| s.label == "a" && s.source == SampleSource::User));
    }

    #[test]
    fn save_accepted_on_new_label_just_pushes() {
        let mut samples: Vec<TemplateSample> = Vec::new();
        save_accepted(&mut samples, "a", Action::Text("a".into()), g(0.9));
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].source, SampleSource::User);
    }
}
