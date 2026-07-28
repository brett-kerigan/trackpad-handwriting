use crate::assembler::StrokeAssembler;
use crate::geom::Point;
use crate::model::{ContactEvent, Phase, Stroke};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Ink(Stroke),
    Space,
    Backspace,
    Send,
    Toggle,
    ToggleGame,
}

/// Net movement (normalized units) above which a 2-finger episode is a swipe
/// (rather than a tap). Also gates the analogous 5-finger case: below this,
/// a 5-finger episode is a tap (`Command::Toggle`); at or above it (moving
/// mostly upward) it's a swipe (`Command::ToggleGame`) -- see `classify`.
pub const SWIPE_EPS: f32 = 0.05;

/// Events (Down + Moves) a second contact must contribute, while ink is in
/// progress, before the episode escalates to gesture mode. Below this, a
/// brief mid-ink touch (resting palm/thumb) is quarantined and ignored.
pub const PALM_GATE_EVENTS: usize = 6;

/// Classifies contact activity into high-level commands. Time-independent:
/// decisions use finger count and net movement only, so it is fully unit-testable.
pub struct GestureDetector {
    down: HashSet<u8>,
    max_fingers: usize,
    gesture_mode: bool, // episode reached >=2 fingers -> not ink
    active: bool,       // an episode (first-finger-down .. all-up) is in progress
    /// First and latest position of every contact seen this episode, so a swipe
    /// is measured by the finger that moved MOST — otherwise an anchored finger
    /// makes a real swipe look like a stationary tap.
    starts: HashMap<u8, Point>,
    latests: HashMap<u8, Point>,
    assembler: StrokeAssembler,
    /// A second contact that landed while ink was in progress: (contact id,
    /// events seen so far). Quarantined until it proves persistent (see
    /// PALM_GATE_EVENTS) or a third finger forces an immediate decision.
    gated: Option<(u8, usize)>,
}

impl Default for GestureDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureDetector {
    pub fn new() -> Self {
        Self {
            down: HashSet::new(),
            max_fingers: 0,
            gesture_mode: false,
            active: false,
            starts: HashMap::new(),
            latests: HashMap::new(),
            assembler: StrokeAssembler::new(),
            gated: None,
        }
    }

    /// A single-finger ink stroke is being drawn right now.
    pub fn stroke_in_progress(&self) -> bool {
        !self.down.is_empty() && !self.gesture_mode
    }

    pub fn feed(&mut self, ev: &ContactEvent) -> Option<Command> {
        match ev.phase {
            Phase::Down => {
                self.down.insert(ev.id);
            }
            Phase::Up => {
                self.down.remove(&ev.id);
            }
            Phase::Move => {}
        }

        // The gate belongs to a specific contact id, so its lift must be caught
        // here, unconditionally -- by the time the `count >= 2` block below runs,
        // this Up has already dropped `count` under 2 (the removal just above)
        // and that block never executes for it. Leaving the gate stale on a
        // bounce (brief touch that lifts before the threshold) would strand it
        // pointing at an id that no longer exists, silently swallowing whatever
        // contact lands next instead of gating it. Treat the bounce as fully
        // resolved and swallowed: it was never a gesture.
        if ev.phase == Phase::Up {
            if let Some((gid, _)) = self.gated {
                if gid == ev.id {
                    self.gated = None;
                    return None;
                }
            }
        }

        let count = self.down.len();

        // episode start: first finger down
        if count == 1 && ev.phase == Phase::Down && !self.active {
            self.active = true;
            self.max_fingers = 1;
            self.gesture_mode = false;
            self.starts.clear();
            self.latests.clear();
        }
        self.max_fingers = self.max_fingers.max(count);

        // record every contact's first + latest position this episode
        if self.active {
            let p = Point { x: ev.x, y: ev.y };
            match ev.phase {
                Phase::Down => {
                    self.starts.entry(ev.id).or_insert(p);
                    self.latests.insert(ev.id, p);
                }
                Phase::Move | Phase::Up => {
                    if self.starts.contains_key(&ev.id) {
                        self.latests.insert(ev.id, p);
                    }
                }
            }
        }

        // A second contact mid-ink might be a resting palm: gate it before
        // abandoning the letter. Any other multi-finger situation escalates now.
        if count >= 2 && !self.gesture_mode {
            // "Ink in progress" means a real stroke (Down + at least one Move),
            // not just the primary's bare Down -- in_progress() already holds
            // one point the instant the primary lands, before any second
            // contact could physically arrive, so a >=1 threshold would gate
            // every 2-finger tap/swipe too and break their immediate escalation.
            let inking = self.assembler.in_progress().len() >= 2;
            match (self.gated, ev.phase, inking) {
                // third finger (or an event storm past 2) -> deliberate multi-finger
                // gesture; don't wait on the gate.
                _ if count >= 3 => {
                    self.gated = None;
                    self.gesture_mode = true;
                    self.assembler.reset();
                    self.starts = self.latests.clone(); // measure the swipe from here
                }
                // second finger lands mid-ink -> start the gate, swallow the event
                (None, Phase::Down, true) => {
                    self.gated = Some((ev.id, 1));
                    return None;
                }
                // events from the gated contact tick the counter (or resolve it).
                // Phase::Up for this id can't reach here -- it's caught
                // unconditionally at the top of feed(), before `count` (and
                // thus this block's `count >= 2` guard) is even recomputed.
                (Some((gid, n)), _, _) if gid == ev.id => {
                    let n = n + 1;
                    if n >= PALM_GATE_EVENTS {
                        self.gated = None;
                        self.gesture_mode = true; // persistent: real gesture
                        self.assembler.reset();
                        self.starts = self.latests.clone(); // measure the swipe from here
                    } else {
                        self.gated = Some((gid, n));
                        return None; // still gated: swallow
                    }
                }
                // no ink in progress -> classic immediate escalation
                (None, _, false) => {
                    self.gesture_mode = true;
                    self.assembler.reset();
                }
                // primary finger's own events while another contact is gated:
                // let the ink continue undisturbed.
                _ => {}
            }
        }

        // ink path (only while strictly single-finger)
        if !self.gesture_mode {
            if let Some(stroke) = self.assembler.feed(ev) {
                self.end_episode();
                return Some(Command::Ink(stroke));
            }
        }

        // episode end: all fingers lifted
        if count == 0 && self.active {
            let cmd = self.classify();
            self.end_episode();
            return cmd;
        }
        None
    }

    /// Classify a finished multi-finger episode by max finger count and the
    /// largest net movement across its contacts. Returns None for single-finger
    /// and for unassigned directions (right / down / 3-4 fingers).
    fn classify(&self) -> Option<Command> {
        if self.max_fingers >= 5 {
            let (dx, dy) = self.max_displacement();
            let moved = (dx * dx + dy * dy).sqrt();
            if moved >= SWIPE_EPS && dy < 0.0 && dy.abs() >= dx.abs() {
                return Some(Command::ToggleGame);
            }
            return Some(Command::Toggle);
        }
        if self.max_fingers == 2 {
            let (dx, dy) = self.max_displacement();
            let moved = (dx * dx + dy * dy).sqrt();
            if moved < SWIPE_EPS {
                return Some(Command::Space);
            }
            return if dx.abs() > dy.abs() {
                if dx < 0.0 { Some(Command::Backspace) } else { None }
            } else if dy < 0.0 {
                Some(Command::Send)
            } else {
                None
            };
        }
        None
    }

    /// Net displacement of whichever contact moved farthest this episode. Using
    /// the max (not the first finger down) makes a swipe register even when one
    /// finger anchors and the other does the moving.
    fn max_displacement(&self) -> (f32, f32) {
        let mut best = (0.0, 0.0);
        let mut best_sq = 0.0;
        for (id, start) in &self.starts {
            if let Some(latest) = self.latests.get(id) {
                let dx = latest.x - start.x;
                let dy = latest.y - start.y;
                let sq = dx * dx + dy * dy;
                if sq > best_sq {
                    best_sq = sq;
                    best = (dx, dy);
                }
            }
        }
        best
    }

    fn end_episode(&mut self) {
        self.down.clear();
        self.active = false;
        self.max_fingers = 0;
        self.gesture_mode = false;
        self.starts.clear();
        self.latests.clear();
        self.gated = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    #[test]
    fn single_finger_stroke_yields_ink() {
        let mut d = GestureDetector::new();
        assert_eq!(d.feed(&ev(0, 0.5, 0.0, Phase::Down)), None);
        assert_eq!(d.feed(&ev(0, 0.5, 0.5, Phase::Move)), None);
        assert!(d.stroke_in_progress());
        match d.feed(&ev(0, 0.5, 1.0, Phase::Up)) {
            Some(Command::Ink(s)) => assert_eq!(s.points.len(), 3),
            other => panic!("expected Ink, got {other:?}"),
        }
        assert!(!d.stroke_in_progress());
    }

    #[test]
    fn one_finger_tap_is_ignored() {
        // down + immediate up (single point) -> no command
        let mut d = GestureDetector::new();
        assert_eq!(d.feed(&ev(0, 0.5, 0.5, Phase::Down)), None);
        assert_eq!(d.feed(&ev(0, 0.5, 0.5, Phase::Up)), None);
    }

    fn tap(d: &mut GestureDetector, ids_positions: &[(u8, f32, f32)]) -> Option<Command> {
        // press all, then release all at the same positions; return the last command
        let mut last = None;
        for &(id, x, y) in ids_positions {
            last = d.feed(&ev(id, x, y, Phase::Down));
        }
        for &(id, x, y) in ids_positions {
            last = d.feed(&ev(id, x, y, Phase::Up));
        }
        last
    }

    #[test]
    fn two_finger_tap_is_space() {
        let mut d = GestureDetector::new();
        assert_eq!(tap(&mut d, &[(0, 0.4, 0.5), (1, 0.5, 0.5)]), Some(Command::Space));
    }

    #[test]
    fn two_finger_swipe_left_is_backspace() {
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.8, 0.5, Phase::Down));
        d.feed(&ev(1, 0.85, 0.5, Phase::Down));
        d.feed(&ev(0, 0.3, 0.5, Phase::Move));
        d.feed(&ev(1, 0.35, 0.5, Phase::Move));
        d.feed(&ev(0, 0.3, 0.5, Phase::Up));
        let cmd = d.feed(&ev(1, 0.35, 0.5, Phase::Up));
        assert_eq!(cmd, Some(Command::Backspace));
    }

    #[test]
    fn two_finger_swipe_left_with_one_finger_anchored_is_backspace() {
        // finger 0 lands first and barely moves (anchor); finger 1 does the
        // swiping. Must still be Backspace — the earlier bug read this as Space
        // because only the first-down finger's (near-zero) motion was measured.
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.6, 0.5, Phase::Down));
        d.feed(&ev(1, 0.7, 0.5, Phase::Down));
        d.feed(&ev(1, 0.2, 0.5, Phase::Move));
        d.feed(&ev(0, 0.61, 0.5, Phase::Up)); // anchor drifts a hair
        let cmd = d.feed(&ev(1, 0.2, 0.5, Phase::Up));
        assert_eq!(cmd, Some(Command::Backspace));
    }

    #[test]
    fn two_finger_swipe_up_is_send() {
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.5, 0.9, Phase::Down));
        d.feed(&ev(1, 0.55, 0.9, Phase::Down));
        d.feed(&ev(0, 0.5, 0.3, Phase::Move));
        d.feed(&ev(1, 0.55, 0.3, Phase::Move));
        d.feed(&ev(0, 0.5, 0.3, Phase::Up));
        let cmd = d.feed(&ev(1, 0.55, 0.3, Phase::Up));
        assert_eq!(cmd, Some(Command::Send));
    }

    #[test]
    fn five_finger_tap_is_toggle() {
        let mut d = GestureDetector::new();
        let five = [(0, 0.2, 0.5), (1, 0.35, 0.5), (2, 0.5, 0.5), (3, 0.65, 0.5), (4, 0.8, 0.5)];
        assert_eq!(tap(&mut d, &five), Some(Command::Toggle));
    }

    #[test]
    fn brief_palm_touch_mid_ink_is_ignored_and_ink_survives() {
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.5, 0.0, Phase::Down));
        d.feed(&ev(0, 0.5, 0.3, Phase::Move));
        // palm lands mid-stroke: 1 Down + 2 Moves (< PALM_GATE_EVENTS), then lifts
        d.feed(&ev(1, 0.9, 0.9, Phase::Down));
        d.feed(&ev(1, 0.9, 0.9, Phase::Move));
        d.feed(&ev(1, 0.9, 0.9, Phase::Move));
        assert_eq!(d.feed(&ev(1, 0.9, 0.9, Phase::Up)), None); // no Space!
        d.feed(&ev(0, 0.5, 0.7, Phase::Move));
        match d.feed(&ev(0, 0.5, 1.0, Phase::Up)) {
            Some(Command::Ink(s)) => assert!(s.points.len() >= 4),
            other => panic!("expected Ink to survive palm touch, got {other:?}"),
        }
    }

    #[test]
    fn persistent_second_finger_mid_ink_still_escalates_to_gesture() {
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.5, 0.0, Phase::Down));
        d.feed(&ev(0, 0.5, 0.3, Phase::Move));
        d.feed(&ev(1, 0.6, 0.3, Phase::Down)); // event 1 of the gate
        for _ in 0..PALM_GATE_EVENTS {         // events 2..=7: crosses the gate
            d.feed(&ev(1, 0.6, 0.3, Phase::Move));
        }
        d.feed(&ev(0, 0.5, 0.3, Phase::Up));
        let cmd = d.feed(&ev(1, 0.6, 0.3, Phase::Up));
        // stationary two-finger episode -> Space; and critically NOT Ink
        assert_eq!(cmd, Some(Command::Space));
    }

    #[test]
    fn third_finger_during_gate_escalates_immediately() {
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.5, 0.0, Phase::Down));
        d.feed(&ev(0, 0.5, 0.3, Phase::Move));
        d.feed(&ev(1, 0.6, 0.3, Phase::Down)); // gated
        d.feed(&ev(2, 0.7, 0.3, Phase::Down)); // third finger: instant gesture mode
        assert!(!d.stroke_in_progress());
    }

    #[test]
    fn primary_lifts_first_while_palm_still_gated_then_palm_up_is_silent() {
        // The other lift order from brief_palm_touch_mid_ink_is_ignored_and_ink_survives:
        // there the palm lifts before the primary; here the primary (ink) lifts
        // FIRST while the palm is still down and still under the gate threshold.
        let mut d = GestureDetector::new();
        d.feed(&ev(0, 0.5, 0.0, Phase::Down));
        d.feed(&ev(0, 0.5, 0.3, Phase::Move));
        d.feed(&ev(1, 0.9, 0.9, Phase::Down)); // palm lands: gate event 1
        d.feed(&ev(1, 0.9, 0.9, Phase::Move)); // gate event 2 (still < PALM_GATE_EVENTS)
        match d.feed(&ev(0, 0.5, 0.7, Phase::Up)) {
            Some(Command::Ink(s)) => assert!(s.points.len() >= 3),
            other => panic!("expected Ink on primary lift, got {other:?}"),
        }
        // palm's later Up must be silent: episode already ended with the primary.
        assert_eq!(d.feed(&ev(1, 0.9, 0.9, Phase::Up)), None);
    }

    #[test]
    fn bounced_gate_does_not_wedge_and_new_contact_can_still_escalate() {
        // Regression for: a gated contact's Up wasn't clearing `gated` (the
        // count>=2 block that used to own that reset never ran, because this
        // very Up had already dropped count below 2). A bounce (brief touch,
        // lifts before the threshold) left `gated` stranded on a dead id, so a
        // *different* contact landing afterward matched no arm and silently
        // fell through instead of gating -- a real, persistent second finger
        // could never escalate, and the episode wrongly ended as plain Ink.
        let mut d = GestureDetector::new();
        assert_eq!(d.feed(&ev(0, 0.5, 0.0, Phase::Down)), None); // primary: real ink
        assert_eq!(d.feed(&ev(0, 0.5, 0.3, Phase::Move)), None);
        // palm (id 1) bounces: lands, one move, lifts -- gated, then cleared
        assert_eq!(d.feed(&ev(1, 0.9, 0.9, Phase::Down)), None);
        assert_eq!(d.feed(&ev(1, 0.9, 0.9, Phase::Move)), None);
        assert_eq!(d.feed(&ev(1, 0.9, 0.9, Phase::Up)), None); // gate must clear here
        // a DIFFERENT contact (id 2) lands mid-ink and persists past the threshold
        assert_eq!(d.feed(&ev(2, 0.6, 0.3, Phase::Down)), None); // event 1 of a fresh gate
        for _ in 0..PALM_GATE_EVENTS {
            assert_eq!(d.feed(&ev(2, 0.6, 0.3, Phase::Move)), None); // crosses the gate
        }
        // primary lifts: gesture_mode is already true, so no Ink here either
        assert_eq!(d.feed(&ev(0, 0.5, 0.3, Phase::Up)), None);
        // id 2 lifts: episode ends as a stationary two-finger gesture, never Ink
        let cmd = d.feed(&ev(2, 0.6, 0.3, Phase::Up));
        assert_eq!(cmd, Some(Command::Space));
    }

    #[test]
    fn five_finger_swipe_up_is_toggle_game() {
        let mut d = GestureDetector::new();
        for (i, x) in [(0u8, 0.2f32), (1, 0.35), (2, 0.5), (3, 0.65), (4, 0.8)] {
            d.feed(&ev(i, x, 0.8, Phase::Down));
        }
        for (i, x) in [(0u8, 0.2f32), (1, 0.35), (2, 0.5), (3, 0.65), (4, 0.8)] {
            d.feed(&ev(i, x, 0.3, Phase::Move));
        }
        let mut last = None;
        for (i, x) in [(0u8, 0.2f32), (1, 0.35), (2, 0.5), (3, 0.65), (4, 0.8)] {
            last = d.feed(&ev(i, x, 0.3, Phase::Up));
        }
        assert_eq!(last, Some(Command::ToggleGame));
    }

    #[test]
    fn five_finger_sideways_swipe_stays_toggle() {
        let mut d = GestureDetector::new();
        for (i, y) in [(0u8, 0.2f32), (1, 0.3), (2, 0.4), (3, 0.5), (4, 0.6)] {
            d.feed(&ev(i, 0.2, y, Phase::Down));
        }
        for (i, y) in [(0u8, 0.2f32), (1, 0.3), (2, 0.4), (3, 0.5), (4, 0.6)] {
            d.feed(&ev(i, 0.7, y, Phase::Move));
        }
        let mut last = None;
        for (i, y) in [(0u8, 0.2f32), (1, 0.3), (2, 0.4), (3, 0.5), (4, 0.6)] {
            last = d.feed(&ev(i, 0.7, y, Phase::Up));
        }
        assert_eq!(last, Some(Command::Toggle));
    }
}
