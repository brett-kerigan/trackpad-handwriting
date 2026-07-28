//! `RecordPane`: the reusable capture-draw-finalize recording flow, carved
//! out of the old standalone record/write app (Task 14 moved it here
//! verbatim as `App`/`run()`; git history has that original if it's ever
//! needed again) for Task 16's Characters page. `RecordPane` owns no
//! opinion about *what* a captured gesture means -- no label, no `Action`,
//! no template store -- it only turns raw `ContactEvent`s arriving on `rx`
//! into finished multi-stroke `Gesture`s, the same capture-assemble-pause
//! rhythm `runtime.rs` itself runs for Handwriting mode, but fed from a
//! tapped side channel instead of the live controller (`RuntimeMsg::SetTap`).
//!
//! `begin`/`end` are the only members that touch the runtime channel, so
//! they are the only `#[cfg(windows)]` items here (`RuntimeMsg` is a
//! Windows-only type, see `runtime.rs`'s own top-of-file gate) -- the
//! `RecordPane` struct itself, `poll`, `paint`, and the two geometry/glyph
//! helpers below have no Windows dependency and stay buildable on any host,
//! same as this file always has been (see `ui/mod.rs`'s module doc comment).

use super::paint;
use crate::assembler::StrokeAssembler;
use crate::geom::{letterbox, Point};
use crate::model::{ContactEvent, Gesture, Stroke};
use eframe::egui;
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// Map a normalized point (0..1) into a draw rect (preserving the rect).
pub(crate) fn to_screen(norm: Point, draw: egui::Rect) -> egui::Pos2 {
    egui::pos2(
        draw.left() + norm.x * draw.width(),
        draw.top() + norm.y * draw.height(),
    )
}

const TRACKPAD_ASPECT_FALLBACK: f32 = 1.6; // updated once real maxima are known

/// Idle-after-last-contact gap that segments one written character.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// A reusable on-trackpad recording surface. While `rx` is set (between
/// `begin` and `end`), incoming `ContactEvent`s are fed through a
/// `StrokeAssembler`; `poll` groups the resulting strokes into one
/// `Gesture` per pause, and `paint` draws the live/accumulated strokes so
/// far. `characters.rs` owns everything about labels/actions/persistence;
/// this type is just the capture surface.
pub struct RecordPane {
    assembler: StrokeAssembler,
    /// Completed strokes of the character currently being drawn.
    char_strokes: Vec<Stroke>,
    /// Time of the most recent contact activity (for pause segmentation).
    last_activity: Option<Instant>,
    rx: Option<Receiver<ContactEvent>>,
    /// Focus gate. While `false` (the app window is not focused), `poll`
    /// captures nothing and drains the channel: a tap on another app -- or the
    /// tap that refocuses this one -- must never become a training sample.
    armed: bool,
}

impl RecordPane {
    pub fn new() -> Self {
        Self {
            assembler: StrokeAssembler::new(),
            char_strokes: Vec::new(),
            last_activity: None,
            rx: None,
            armed: true,
        }
    }

    /// Discard any in-progress/buffered stroke state. Called from `begin`
    /// (so a fresh session never inherits a stale half-drawn character left
    /// over from the last time this pane was open) and from `end` (so nothing
    /// stale lingers if `paint` is ever called again before the caller drops
    /// this pane). Does NOT touch `armed` (a focus state, orthogonal to the
    /// captured-stroke state this clears).
    fn reset(&mut self) {
        self.assembler = StrokeAssembler::new();
        self.char_strokes.clear();
        self.last_activity = None;
    }

    /// Drop the current character's in-flight/buffered stroke(s) without
    /// emitting anything -- the wizard's Back/Skip and the record modal's
    /// Discard call this so a just-drawn-but-unsaved stroke can't resurface,
    /// ~PAUSE later, as a bogus sample of whatever symbol is current by then.
    /// (An alias of `reset`; a distinct public name documents the intent at
    /// the call sites.)
    pub fn discard(&mut self) {
        self.reset();
    }

    /// Arm/disarm capture from the caller's window-focus state. A transition
    /// in either direction flushes both the queued channel events and the
    /// in-flight stroke state, so nothing captured (or queued) while the state
    /// was ambiguous survives the change -- e.g. taps that land while the app
    /// is in the background, then get processed the instant it refocuses.
    pub fn set_armed(&mut self, armed: bool) {
        if armed != self.armed {
            self.armed = armed;
            self.drain_channel();
            self.reset();
        }
    }

    /// Discard every event currently queued on the tap without acting on it.
    fn drain_channel(&mut self) {
        while self.rx.as_ref().and_then(|rx| rx.try_recv().ok()).is_some() {}
    }

    /// Open the tap: creates a fresh channel, hands the sender to the
    /// runtime via `SetTap`, and keeps the receiver for `poll`. The runtime
    /// force_exits its controller the moment it sees this message, so
    /// mouse passthrough resumes immediately -- recording is modal (see
    /// `runtime::handle_event`).
    #[cfg(windows)]
    pub fn begin(&mut self, tx_runtime: &std::sync::mpsc::Sender<crate::runtime::RuntimeMsg>) {
        self.reset();
        let (tx, rx) = std::sync::mpsc::channel::<ContactEvent>();
        self.rx = Some(rx);
        let _ = tx_runtime.send(crate::runtime::RuntimeMsg::SetTap(Some(tx)));
    }

    /// Close the tap: tells the runtime to stop forwarding events here
    /// (`SetTap(None)`) and drops the receiver. Idempotent -- safe to call
    /// even if `begin` was never called, or `end` already was.
    #[cfg(windows)]
    pub fn end(&mut self, tx_runtime: &std::sync::mpsc::Sender<crate::runtime::RuntimeMsg>) {
        let _ = tx_runtime.send(crate::runtime::RuntimeMsg::SetTap(None));
        self.rx = None;
        self.reset();
    }

    /// Drain whatever events have arrived since the last poll, and return a
    /// finished `Gesture` once the pen has been up for `PAUSE`. Safe to call
    /// every frame regardless of whether a tap is open -- with no `rx` this
    /// is a no-op that always returns `None`.
    pub fn poll(&mut self) -> Option<Gesture> {
        // Unfocused: swallow whatever is queued and capture nothing (see
        // `set_armed`). Nothing that arrived while the window wasn't focused
        // can turn into a sample.
        if !self.armed {
            self.drain_channel();
            return None;
        }

        // Re-borrows `self.rx` fresh each iteration (rather than hoisting
        // one `&Receiver` above the loop) so the borrow never overlaps the
        // `self.assembler`/`self.char_strokes`/`self.last_activity` writes
        // below it.
        while let Some(ev) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            // Any contact activity resets the idle timer so multi-stroke
            // letters (brief lifts between strokes) stay grouped.
            self.last_activity = Some(Instant::now());
            if let Some(stroke) = self.assembler.feed(&ev) {
                self.char_strokes.push(stroke);
            }
        }

        if !self.assembler.in_progress().is_empty() || self.char_strokes.is_empty() {
            return None;
        }
        match self.last_activity {
            Some(t) if t.elapsed() >= PAUSE => {}
            _ => return None,
        }
        self.last_activity = None;
        Some(Gesture { strokes: std::mem::take(&mut self.char_strokes) })
    }

    /// Letterboxed live canvas: a chamfered dark panel + dot grid, the
    /// accumulated strokes of the in-progress character in dim amber, and
    /// the live in-progress stroke in bright amber with a lead dot at its
    /// latest point. Same drawing logic as the old standalone record app's
    /// `CentralPanel` body, parameterized on `size` instead of filling a
    /// whole window, now painted through the shared `paint` ink vocabulary.
    pub fn paint(&self, ui: &mut egui::Ui, size: egui::Vec2) {
        let (resp, painter) = ui.allocate_painter(size, egui::Sense::hover());
        let canvas = resp.rect;
        paint::draw_card(&painter, canvas, 10.0, true);

        let (x, y, w, h) = letterbox(canvas.width(), canvas.height(), TRACKPAD_ASPECT_FALLBACK);
        let draw = egui::Rect::from_min_size(
            egui::pos2(canvas.left() + x, canvas.top() + y),
            egui::vec2(w, h),
        );
        paint::draw_dot_grid(&painter, draw);

        for stroke in &self.char_strokes {
            let pts: Vec<egui::Pos2> = stroke.points.iter().map(|&p| to_screen(p, draw)).collect();
            paint::ink(&painter, &pts, paint::AMBER_DIM, 2.5, false);
        }
        let live: Vec<egui::Pos2> =
            self.assembler.in_progress().iter().map(|&p| to_screen(p, draw)).collect();
        paint::ink(&painter, &live, paint::AMBER, 3.0, true);
    }
}

impl Default for RecordPane {
    fn default() -> Self {
        Self::new()
    }
}

/// Display form for special labels (backspace '\u{8}', space) in the UI.
///
/// ASCII words, not "⌫"/"␣": an on-device render showed egui's default font
/// stack has no glyph for either symbol (Miscellaneous Technical / Control
/// Pictures), so both drew as tofu boxes on the Characters page. Same
/// reasoning and same strings as `overlay::glyph_str`.
pub(crate) fn glyph_str(s: &str) -> String {
    match s {
        "\u{8}" => "BKSP".to_string(),
        " " => "SPACE".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Phase;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn to_screen_maps_corners() {
        let draw = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(100.0, 50.0));
        let tl = to_screen(Point { x: 0.0, y: 0.0 }, draw);
        let br = to_screen(Point { x: 1.0, y: 1.0 }, draw);
        assert!((tl.x - 10.0).abs() < 1e-3 && (tl.y - 20.0).abs() < 1e-3);
        assert!((br.x - 110.0).abs() < 1e-3 && (br.y - 70.0).abs() < 1e-3);
    }

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    /// A manually-fed channel stands in for the runtime tap: two strokes (a
    /// lift-and-redown, as a real multi-stroke letter would look), then a
    /// real pause. `poll` should report no finished gesture until that
    /// pause has actually elapsed, and then return exactly the two strokes
    /// drawn -- not fewer (a premature split) or more (stuck buffering).
    #[test]
    fn poll_segments_a_gesture_on_pause() {
        let (tx, rx) = mpsc::channel::<ContactEvent>();
        let mut pane = RecordPane { rx: Some(rx), ..RecordPane::new() };

        tx.send(ev(0, 0.0, 0.0, Phase::Down)).unwrap();
        tx.send(ev(0, 0.5, 0.5, Phase::Move)).unwrap();
        tx.send(ev(0, 1.0, 1.0, Phase::Up)).unwrap();
        tx.send(ev(1, 0.2, 0.8, Phase::Down)).unwrap();
        tx.send(ev(1, 0.4, 0.6, Phase::Move)).unwrap();
        tx.send(ev(1, 0.6, 0.4, Phase::Up)).unwrap();

        // Immediately after both strokes: no pause has elapsed yet.
        assert_eq!(pane.poll(), None);

        std::thread::sleep(Duration::from_millis(120));

        let gesture = pane.poll().expect("gesture finalized after the pause");
        assert_eq!(gesture.strokes.len(), 2);
        assert_eq!(gesture.strokes[0].points.len(), 3);
        assert_eq!(gesture.strokes[1].points.len(), 3);

        // The pane clears its buffered strokes after finalizing -- polling
        // again with nothing new queued reports no further gesture.
        assert_eq!(pane.poll(), None);
    }

    /// `discard` closes the draw-then-Back race: a completed stroke sits
    /// buffered in the pane (finger up, PAUSE not yet elapsed) when the user
    /// hits Back; without the flush it would surface ~PAUSE later as a bogus
    /// sample of the NEW current symbol. After `discard`, it never surfaces.
    #[test]
    fn discard_drops_a_buffered_gesture_before_the_pause() {
        let (tx, rx) = mpsc::channel::<ContactEvent>();
        let mut pane = RecordPane { rx: Some(rx), ..RecordPane::new() };

        tx.send(ev(0, 0.0, 0.0, Phase::Down)).unwrap();
        tx.send(ev(0, 0.5, 0.5, Phase::Move)).unwrap();
        tx.send(ev(0, 1.0, 1.0, Phase::Up)).unwrap();

        // Drain the events into the buffer, but the PAUSE hasn't elapsed yet.
        assert_eq!(pane.poll(), None);
        pane.discard();
        std::thread::sleep(Duration::from_millis(120));
        // The buffered stroke was dropped -- nothing finalizes now or ever.
        assert_eq!(pane.poll(), None);
    }

    /// While unarmed (window unfocused) the pane captures nothing and drains
    /// the channel, so a background tap can't become a sample; re-arming
    /// restores normal capture.
    #[test]
    fn unarmed_drops_capture_and_rearming_restores_it() {
        let (tx, rx) = mpsc::channel::<ContactEvent>();
        let mut pane = RecordPane { rx: Some(rx), ..RecordPane::new() };

        pane.set_armed(false);
        tx.send(ev(0, 0.0, 0.0, Phase::Down)).unwrap();
        tx.send(ev(0, 0.5, 0.5, Phase::Move)).unwrap();
        tx.send(ev(0, 1.0, 1.0, Phase::Up)).unwrap();
        assert_eq!(pane.poll(), None); // unarmed: drained, captured nothing
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(pane.poll(), None);

        pane.set_armed(true);
        tx.send(ev(2, 0.0, 0.0, Phase::Down)).unwrap();
        tx.send(ev(2, 0.5, 0.5, Phase::Move)).unwrap();
        tx.send(ev(2, 1.0, 1.0, Phase::Up)).unwrap();
        assert_eq!(pane.poll(), None); // before the pause
        std::thread::sleep(Duration::from_millis(120));
        assert!(pane.poll().is_some(), "capture works again after re-arming");
    }
}
