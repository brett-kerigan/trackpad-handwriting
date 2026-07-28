use crate::action::Action;
use crate::config::GestureActions;
use crate::game::Mapper;
use crate::gesture::{Command, GestureDetector};
use crate::model::{ContactEvent, Gesture, Phase, Recognition, Stroke};
use crate::recognizer::classify;
use crate::recognizer::pdollar::DollarP;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Passthrough,
    Handwriting,
    Game,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseMode {
    Off,
    Freeze,
    Game,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayEvent {
    Mode(State),
    Recognized(String),
    Unsure,
}

pub trait Actions {
    fn set_mouse(&mut self, mode: MouseMode);
    fn perform(&mut self, action: &Action);
    fn set_game_keys(&mut self, keys: &std::collections::HashSet<u16>);
    fn overlay(&mut self, ev: OverlayEvent);
}

/// Mouse behavior entering each state: Passthrough leaves the OS cursor
/// alone, Handwriting freezes it so ink strokes don't drag the pointer,
/// Game hands it to the mapper's own filtering strategy.
fn mouse_for(state: State) -> MouseMode {
    match state {
        State::Passthrough => MouseMode::Off,
        State::Handwriting => MouseMode::Freeze,
        State::Game => MouseMode::Game,
    }
}

pub struct Controller<A: Actions> {
    state: State,
    detector: GestureDetector,
    char_strokes: Vec<Stroke>,
    recognizer: DollarP,
    actions_map: HashMap<String, Action>,
    gestures: GestureActions,
    reject: f32,
    margin: f32,
    direction_weight: f32,
    mapper: Box<dyn Mapper>,
    held: HashSet<u16>,
    downs: HashSet<u8>,
    suspended: bool,
    actions: A,
    last_recognition: Option<Recognition>,
}

impl<A: Actions> Controller<A> {
    pub fn new(
        recognizer: DollarP,
        actions_map: HashMap<String, Action>,
        gestures: GestureActions,
        reject: f32,
        margin: f32,
        direction_weight: f32,
        mapper: Box<dyn Mapper>,
        actions: A,
    ) -> Self {
        Self {
            state: State::Passthrough,
            detector: GestureDetector::new(),
            char_strokes: Vec::new(),
            recognizer,
            actions_map,
            gestures,
            reject,
            margin,
            direction_weight,
            mapper,
            held: HashSet::new(),
            downs: HashSet::new(),
            suspended: false,
            actions,
            last_recognition: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The most recent classify() result (from a finalized character), for
    /// the runtime's threshold-tuning candidate readout. `None` until the
    /// first character is finalized.
    pub fn last_recognition(&self) -> Option<&Recognition> {
        self.last_recognition.as_ref()
    }

    /// Programmatic equivalent of the 5-finger tap gesture (`Command::Toggle`) —
    /// same Handwriting/Passthrough transition, for tray-menu / hotkey callers.
    pub fn toggle_handwriting(&mut self) {
        self.handle_toggle();
    }

    /// Programmatic equivalent of the 5-finger swipe-up gesture
    /// (`Command::ToggleGame`) — same Game/Passthrough transition.
    pub fn toggle_game(&mut self) {
        self.handle_toggle_game();
    }

    pub fn stroke_in_progress(&self) -> bool {
        self.detector.stroke_in_progress()
    }

    pub fn has_pending_char(&self) -> bool {
        !self.char_strokes.is_empty()
    }

    /// Whether the strokes buffered so far plausibly begin a trained
    /// template with more strokes than we have yet -- i.e. whether the
    /// runtime should hold off finalizing at the fast pause and instead
    /// wait the longer multi-stroke pause. `false` with nothing pending
    /// (finalizing is moot -- there's no character to cut short).
    pub fn pending_needs_more_time(&self, min_score: f32) -> bool {
        if self.char_strokes.is_empty() {
            return false;
        }
        let partial = Gesture { strokes: self.char_strokes.clone() };
        self.recognizer.prefix_plausible(&partial, min_score)
    }

    pub fn on_event(&mut self, ev: &ContactEvent, now_ms: u64) {
        // Raw contact-count tracking, independent of the gesture detector's
        // internal (possibly gated) episode state -- the game-key suspension
        // below must react to the physical finger count, not to whatever the
        // detector has classified so far.
        match ev.phase {
            Phase::Down => {
                self.downs.insert(ev.id);
            }
            Phase::Up => {
                self.downs.remove(&ev.id);
            }
            Phase::Move => {}
        }

        let cmd = self.detector.feed(ev);

        if self.state == State::Game {
            if self.downs.len() >= 5 && !self.suspended {
                self.suspended = true;
                self.mapper.reset();
                if !self.held.is_empty() {
                    self.held.clear();
                    self.actions.set_game_keys(&self.held);
                }
            }
            if self.suspended && self.downs.is_empty() {
                self.suspended = false;
            }
            if !self.suspended {
                let keys = self.mapper.feed(ev, now_ms);
                if keys != self.held {
                    self.held = keys;
                    self.actions.set_game_keys(&self.held);
                }
            }
        }

        let Some(cmd) = cmd else {
            return;
        };

        match cmd {
            Command::Toggle => self.handle_toggle(),
            Command::ToggleGame => self.handle_toggle_game(),
            Command::Ink(stroke) => {
                if self.state == State::Handwriting {
                    self.char_strokes.push(stroke);
                }
            }
            Command::Space => self.perform_gesture(|g| g.two_finger_tap.clone()),
            Command::Backspace => self.perform_gesture(|g| g.two_finger_swipe_left.clone()),
            Command::Send => self.perform_gesture(|g| g.two_finger_swipe_up.clone()),
        }
    }

    /// Guaranteed exit (Esc). Idempotent.
    pub fn force_exit(&mut self) {
        self.set_state(State::Passthrough);
        // `set_state`'s Handwriting-leaving arm clears `char_strokes`, but
        // the detector's own in-flight episode state (down contacts,
        // gesture_mode, the gated-palm quarantine, the stroke assembler's
        // buffered points) isn't touched by a state transition -- and every
        // `force_exit` caller (Esc, tray, pause, SetTap, a config/template
        // rebuild) can land mid-episode, if a finger was still down the
        // instant it fired. Left alone, that stale episode silently resumes
        // on whatever event the same contact (or its reused id) produces
        // next, which can misclassify as a phantom stroke or an unintended
        // multi-finger gesture once handwriting/game mode is re-entered. A
        // fresh detector has no episode in flight, so there's nothing left
        // to resume.
        self.detector = GestureDetector::new();
        // The controller's own contact tally needs the same treatment, and
        // for a sharper reason: `runtime` drops contact events entirely
        // while paused or tapped, so a finger that was down when pause /
        // recording / Esc fired never delivers its matching `Up` here. That
        // id would stay in `downs` forever, and Game mode reads `downs` to
        // decide when five fingers are present -- a phantom entry can trip
        // the suspend early, or keep `downs` from ever emptying again and
        // leave movement input suspended for the rest of the session.
        self.downs.clear();
        self.suspended = false;
    }

    /// Finalize the buffered character. Called by the app loop after the pause.
    pub fn finalize_char(&mut self) {
        self.flush_char();
    }

    /// Handwriting-only 2-finger gesture: flush any buffered character first,
    /// then perform the configured action. No-op outside Handwriting (this is
    /// how Space/Backspace/Send end up ignored in Passthrough and Game).
    fn perform_gesture(&mut self, pick: impl FnOnce(&GestureActions) -> Action) {
        if self.state != State::Handwriting {
            return;
        }
        let action = pick(&self.gestures);
        self.flush_char();
        self.actions.perform(&action);
    }

    /// Shared by `Command::Toggle` (5-finger tap) and `toggle_handwriting()`
    /// (programmatic callers).
    fn handle_toggle(&mut self) {
        let next = match self.state {
            State::Passthrough => State::Handwriting,
            State::Handwriting => State::Passthrough,
            State::Game => State::Handwriting,
        };
        self.set_state(next);
    }

    /// Shared by `Command::ToggleGame` (5-finger swipe-up) and `toggle_game()`
    /// (programmatic callers).
    fn handle_toggle_game(&mut self) {
        let next = match self.state {
            State::Passthrough => State::Game,
            State::Game => State::Passthrough,
            State::Handwriting => State::Game,
        };
        self.set_state(next);
    }

    /// Transition to `new` (no-op if already there). Order matters: any
    /// leave-state teardown (releasing held game keys) happens before
    /// `set_mouse`, which happens before the mode overlay for the new state.
    fn set_state(&mut self, new: State) {
        if new == self.state {
            return;
        }
        match self.state {
            State::Handwriting => self.char_strokes.clear(),
            State::Game => {
                self.mapper.reset();
                self.suspended = false;
                if !self.held.is_empty() {
                    self.held.clear();
                    self.actions.set_game_keys(&self.held);
                }
            }
            State::Passthrough => {}
        }
        self.actions.set_mouse(mouse_for(new));
        self.actions.overlay(OverlayEvent::Mode(new));
        self.state = new;
    }

    fn flush_char(&mut self) {
        if self.char_strokes.is_empty() {
            return;
        }
        let gesture = Gesture { strokes: std::mem::take(&mut self.char_strokes) };
        let result = classify(
            self.recognizer.recognize_weighted(&gesture, self.direction_weight),
            self.reject,
            self.margin,
        );
        match &result {
            Recognition::Letter { label, .. } => {
                let action = self.actions_map.get(label).cloned().unwrap_or(Action::Text(label.clone()));
                self.actions.perform(&action);
                self.actions.overlay(OverlayEvent::Recognized(label.clone()));
            }
            Recognition::Unsure { .. } => {
                self.actions.overlay(OverlayEvent::Unsure);
            }
        }
        self.last_recognition = Some(result);
    }
}

#[cfg(test)]
impl<A: Actions> Controller<A> {
    // test-only read access to the injected actions
    fn actions(&self) -> &A {
        &self.actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GameConfig;
    use crate::model::Phase;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    // a recognizer that knows one vertical-line template labelled 'l'
    fn rec_l() -> DollarP {
        let g = Gesture { strokes: vec![Stroke {
            points: vec![
                crate::geom::Point { x: 0.5, y: 0.0 },
                crate::geom::Point { x: 0.5, y: 1.0 },
            ],
        }]};
        DollarP::from_samples(&[("l".to_string(), g)])
    }

    #[derive(Default)]
    struct FakeActions { log: Vec<String> }

    impl Actions for FakeActions {
        fn set_mouse(&mut self, m: MouseMode) { self.log.push(format!("mouse={m:?}")); }
        fn perform(&mut self, a: &Action) { self.log.push(format!("do {}", a.describe())); }
        fn set_game_keys(&mut self, keys: &std::collections::HashSet<u16>) {
            let mut v: Vec<u16> = keys.iter().copied().collect();
            v.sort_unstable();
            self.log.push(format!("keys={v:?}"));
        }
        fn overlay(&mut self, ev: OverlayEvent) { self.log.push(format!("ov {ev:?}")); }
    }

    fn ctrl() -> Controller<FakeActions> {
        ctrl_with_map(HashMap::from([("l".to_string(), Action::Text("l".into()))]))
    }

    fn ctrl_with_map(map: HashMap<String, Action>) -> Controller<FakeActions> {
        Controller::new(
            rec_l(),
            map,
            GestureActions::default(),
            0.0,
            0.0,
            0.0,
            crate::game::make_mapper(&GameConfig::default()),
            FakeActions::default(),
        )
    }

    fn five_finger_tap(c: &mut Controller<FakeActions>) {
        for id in 0..5u8 { c.on_event(&ev(id, 0.1 * id as f32 + 0.1, 0.5, Phase::Down), 0); }
        for id in 0..5u8 { c.on_event(&ev(id, 0.1 * id as f32 + 0.1, 0.5, Phase::Up), 0); }
    }

    #[test]
    fn force_exit_clears_stale_contact_tally() {
        // `runtime` drops contact events while paused or tapped, so a finger
        // that was down when pause / recording / Esc fired never delivers its
        // matching Up here. Left in `downs`, that phantom id can trip Game
        // mode's five-finger suspend -- or keep `downs` from ever emptying,
        // wedging movement input off for the rest of the session.
        let mut c = ctrl();
        c.toggle_game();
        for id in 0..3u8 {
            c.on_event(&ev(id, 0.2 * id as f32 + 0.2, 0.5, Phase::Down), 0);
        }
        assert!(!c.downs.is_empty(), "precondition: contacts tracked");
        c.force_exit();
        assert!(c.downs.is_empty(), "force_exit left stale contacts behind");
        assert!(!c.suspended, "force_exit left the mapper suspended");
    }

    fn five_finger_swipe_up(c: &mut Controller<FakeActions>) {
        for id in 0..5u8 { c.on_event(&ev(id, 0.1 * id as f32 + 0.1, 0.8, Phase::Down), 0); }
        for id in 0..5u8 { c.on_event(&ev(id, 0.1 * id as f32 + 0.1, 0.3, Phase::Move), 0); }
        for id in 0..5u8 { c.on_event(&ev(id, 0.1 * id as f32 + 0.1, 0.3, Phase::Up), 0); }
    }

    #[test]
    fn tap_toggles_handwriting_with_freeze_and_overlay() {
        let mut c = ctrl();
        five_finger_tap(&mut c);
        assert_eq!(c.state(), State::Handwriting);
        assert!(c.actions().log.contains(&"mouse=Freeze".to_string()));
        assert!(c.actions().log.contains(&"ov Mode(Handwriting)".to_string()));
        five_finger_tap(&mut c);
        assert_eq!(c.state(), State::Passthrough);
        assert!(c.actions().log.contains(&"mouse=Off".to_string()));
    }

    #[test]
    fn draw_then_finalize_performs_mapped_action_and_overlay() {
        let mut c = ctrl_with_map(HashMap::from([("l".to_string(), Action::Key(0x0D))]));
        five_finger_tap(&mut c);
        c.on_event(&ev(0, 0.5, 0.0, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Move), 0);
        c.on_event(&ev(0, 0.5, 1.0, Phase::Up), 0);
        c.finalize_char();
        assert!(c.actions().log.contains(&"do presses Enter".to_string()));
        assert!(c.actions().log.contains(&"ov Recognized(\"l\")".to_string()));
    }

    #[test]
    fn unmapped_label_falls_back_to_text() {
        let mut c = ctrl_with_map(HashMap::new());
        five_finger_tap(&mut c);
        c.on_event(&ev(0, 0.5, 0.0, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Move), 0);
        c.on_event(&ev(0, 0.5, 1.0, Phase::Up), 0);
        c.finalize_char();
        assert!(c.actions().log.contains(&"do types \"l\"".to_string()));
    }

    #[test]
    fn two_finger_tap_performs_configured_action_only_in_handwriting() {
        let mut c = ctrl();
        let tap = |c: &mut Controller<FakeActions>| {
            c.on_event(&ev(0, 0.4, 0.5, Phase::Down), 0);
            c.on_event(&ev(1, 0.5, 0.5, Phase::Down), 0);
            c.on_event(&ev(0, 0.4, 0.5, Phase::Up), 0);
            c.on_event(&ev(1, 0.5, 0.5, Phase::Up), 0);
        };
        tap(&mut c); // Passthrough: nothing
        assert!(!c.actions().log.iter().any(|l| l.starts_with("do ")));
        five_finger_tap(&mut c);
        tap(&mut c); // Handwriting: default two_finger_tap action = Space
        assert!(c.actions().log.contains(&"do types Space".to_string()));
    }

    #[test]
    fn swipe_up_enters_game_mode() {
        let mut c = ctrl();
        five_finger_swipe_up(&mut c);
        assert_eq!(c.state(), State::Game);
        assert!(c.actions().log.contains(&"mouse=Game".to_string()));
        assert!(c.actions().log.contains(&"ov Mode(Game)".to_string()));
    }

    #[test]
    fn game_drag_holds_and_releases_keys() {
        let mut c = ctrl();
        five_finger_swipe_up(&mut c);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.3, Phase::Move), 0); // up -> W
        assert!(c.actions().log.contains(&"keys=[87]".to_string()));
        c.on_event(&ev(0, 0.5, 0.3, Phase::Up), 0);
        assert_eq!(c.actions().log.last().unwrap(), "keys=[]");
    }

    #[test]
    fn game_ignores_handwriting_commands() {
        let mut c = ctrl();
        five_finger_swipe_up(&mut c);
        c.on_event(&ev(0, 0.4, 0.5, Phase::Down), 0);
        c.on_event(&ev(1, 0.5, 0.5, Phase::Down), 0);
        c.on_event(&ev(0, 0.4, 0.5, Phase::Up), 0);
        c.on_event(&ev(1, 0.5, 0.5, Phase::Up), 0); // would be Space in handwriting
        assert!(!c.actions().log.iter().any(|l| l.starts_with("do ")));
    }

    #[test]
    fn five_fingers_suspend_game_keys_then_toggle_switches_to_handwriting() {
        let mut c = ctrl();
        five_finger_swipe_up(&mut c);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Down), 0);
        // drag DOWN (holds S): a downward net displacement classifies the coming
        // 5-finger episode as Toggle, not ToggleGame (which needs an UP swipe)
        c.on_event(&ev(0, 0.5, 0.7, Phase::Move), 0);
        assert!(c.actions().log.contains(&"keys=[83]".to_string())); // S
        for id in 1..5u8 { c.on_event(&ev(id, 0.1 * id as f32, 0.8, Phase::Down), 0); }
        // 5 contacts down -> suspension released the keys BEFORE the gesture resolves
        assert_eq!(c.actions().log.last().unwrap(), "keys=[]");
        for id in 0..5u8 { c.on_event(&ev(id, if id == 0 { 0.5 } else { 0.1 * id as f32 }, if id == 0 { 0.7 } else { 0.8 }, Phase::Up), 0); }
        assert_eq!(c.state(), State::Handwriting); // down-swipe 5-episode = Toggle
        assert!(c.actions().log.contains(&"mouse=Freeze".to_string()));
    }

    #[test]
    fn handwriting_to_game_directly() {
        let mut c = ctrl();
        five_finger_tap(&mut c);
        five_finger_swipe_up(&mut c);
        assert_eq!(c.state(), State::Game);
    }

    #[test]
    fn force_exit_from_game_releases_keys_and_mouse() {
        let mut c = ctrl();
        five_finger_swipe_up(&mut c);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.3, Phase::Move), 0);
        c.force_exit();
        assert_eq!(c.state(), State::Passthrough);
        assert_eq!(c.actions().log.iter().filter(|l| *l == "keys=[]").count(), 1);
        assert_eq!(c.actions().log.last().unwrap(), "ov Mode(Passthrough)");
        assert!(c.actions().log.contains(&"mouse=Off".to_string()));
    }

    #[test]
    fn force_exit_mid_stroke_leaves_no_stale_detector_state() {
        // Regression for: force_exit() (Esc/tray/pause/SetTap/a config or
        // template rebuild) used to reset only Controller::state, leaving
        // the GestureDetector's in-flight episode (down contacts,
        // gesture_mode, the buffered stroke) untouched. A contact that was
        // still down mid-stroke when force_exit fired could then resume
        // that stale episode the next time its id produced an event, once
        // Handwriting was re-entered -- a phantom character out of thin air.
        //
        // `toggle_handwriting()` (not `five_finger_tap`) is used to re-enter
        // Handwriting here deliberately: `five_finger_tap` itself feeds
        // contact ids 0..5 through a full down/up episode, which would
        // incidentally clear any stale detector state on its own (via the
        // normal end-of-episode reset) and mask exactly the bug this test
        // exists to catch.
        let mut c = ctrl();
        c.toggle_handwriting();
        assert_eq!(c.state(), State::Handwriting);

        // Finger lands and starts moving -- an in-progress stroke -- but
        // never lifts before force_exit fires (simulating pause/tap/Esc
        // engaging while a letter is being drawn).
        c.on_event(&ev(0, 0.5, 0.0, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.3, Phase::Move), 0);
        assert!(c.stroke_in_progress());

        c.force_exit();
        assert_eq!(c.state(), State::Passthrough);
        assert!(!c.stroke_in_progress(), "force_exit must leave no in-progress stroke behind");

        // Handwriting resumes (pause lifts / recording ends), same contact
        // id continues from wherever the physical finger actually was --
        // no fresh Down, since the finger never lifted.
        c.toggle_handwriting();
        c.on_event(&ev(0, 0.5, 0.6, Phase::Move), 0);
        c.on_event(&ev(0, 0.5, 1.0, Phase::Up), 0);

        assert!(
            !c.has_pending_char(),
            "orphaned Move/Up from a pre-force_exit contact must not produce a phantom stroke"
        );
    }

    #[test]
    fn toggle_game_enters_game_same_as_swipe_gesture() {
        // Task 13: toggle_game() is the programmatic (tray-menu / hotkey) path
        // into Game mode; it must produce exactly the same transition as the
        // 5-finger swipe-up gesture (see swipe_up_enters_game_mode).
        let mut c = ctrl();
        c.toggle_game();
        assert_eq!(c.state(), State::Game);
        assert!(c.actions().log.contains(&"mouse=Game".to_string()));
        assert!(c.actions().log.contains(&"ov Mode(Game)".to_string()));
    }

    #[test]
    fn pending_needs_more_time_false_with_nothing_pending() {
        // Task: adaptive pause -- with no buffered strokes at all, there is
        // nothing to evaluate a continuation for, regardless of min_score.
        let c = ctrl();
        assert!(!c.pending_needs_more_time(0.75));
    }

    #[test]
    fn last_recognition_is_set_after_finalize_char() {
        // Task 13: runtime reads controller.last_recognition() after every
        // finalize to refresh the threshold-tuning candidate readout.
        let mut c = ctrl();
        assert!(c.last_recognition().is_none());
        five_finger_tap(&mut c);
        c.on_event(&ev(0, 0.5, 0.0, Phase::Down), 0);
        c.on_event(&ev(0, 0.5, 0.5, Phase::Move), 0);
        c.on_event(&ev(0, 0.5, 1.0, Phase::Up), 0);
        c.finalize_char();
        match c.last_recognition() {
            Some(Recognition::Letter { label, .. }) => assert_eq!(label, "l"),
            other => panic!("expected Some(Recognition::Letter(\"l\")), got {other:?}"),
        }
    }
}
