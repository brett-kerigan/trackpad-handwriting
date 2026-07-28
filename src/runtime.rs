#![cfg(windows)]
//! The always-on engine thread: owns capture, gesture/mode classification,
//! and injection end-to-end. Spawned once at app startup and driven purely
//! by two channels — trackpad `ContactEvent`s in (from `capture`), and
//! `RuntimeMsg` control messages in from any UI — plus one shared,
//! `Mutex`-guarded snapshot (`Shared`) that UI code polls to render itself.
//! There is no reply channel: the runtime never blocks waiting on a UI, and
//! a UI never blocks waiting on the runtime — it just reads whatever
//! `Shared` last had written into it.
//!
//! Replaces the old (deleted) `mode::runtime`, which had no `Shared`/message
//! channel — it just ran `Controller` against real capture/suppress/inject
//! with no way for a UI to observe or steer it. This module keeps that
//! proven 20ms-poll / 100ms-pause-finalize rhythm and adds the plumbing a
//! tray app needs: live dashboard state, pause, a recording tap for the
//! template editor, and hot config/template reloads.

use crate::action::Action;
use crate::capture;
use crate::config::{Config, MouseFilterStrategy};
use crate::game;
use crate::inject;
use crate::mode::{self, Actions, Controller, MouseMode, OverlayEvent};
use crate::model::{Candidate, ContactEvent, Phase, Recognition};
use crate::mousefilter;
use crate::paths;
use crate::recognizer::pdollar::DollarP;
use crate::recognizer::store::{self, TemplateSample};
use crate::suppress::{self, FilterMode};
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Contact-stream poll interval: how often the loop wakes up even with no
/// events, so Esc / pause-finalize / `RuntimeMsg` all get serviced promptly.
const POLL: Duration = Duration::from_millis(20);
// The idle-after-last-contact gap that segments one written character used
// to be a single PAUSE const here. How long to wait is now config-driven
// and adaptive instead (see `pause_for` below), so multi-stroke letters
// (i, j, t, x, k, f) get time to travel to their next stroke without taxing
// every single-stroke letter with the same latency.
/// How often the loop re-probes Raw Input for the trackpad device, so the
/// Dashboard's device-status reflects a driver install/uninstall or
/// (un)pairing that happens after startup instead of only ever showing the
/// one probe result taken at launch. Checked tick-time only (never on the
/// per-event hot path) -- enumeration isn't free, and nothing here needs
/// better than a few seconds' latency.
const DEVICE_PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// How often, while `BlockReinject` is actually in use, we re-claim raw
/// mouse input from winit (see `mousefilter::reassert_registration` -- the
/// eframe event loop registers the same usage for its own device events and
/// supersedes ours, including again on every focus change).
const RAW_REASSERT_INTERVAL: Duration = Duration::from_millis(300);

/// Live snapshot of the runtime, for any UI to poll. The runtime is the only
/// writer; UI code only ever reads (through the same `Mutex`). Plain data —
/// no behavior — by design, so the lock is never held longer than a copy.
pub struct Shared {
    pub state: mode::State,
    /// Last recognized label, or `"?"` for an Unsure classification, with
    /// the `Instant` it happened (so a UI can fade it out after N seconds).
    pub last_glyph: Option<(String, Instant)>,
    /// Ranked candidates from the last classify() call, for the
    /// threshold-tuning readout (reject/margin sliders).
    pub last_candidates: Vec<Candidate>,
    /// Virtual-key codes currently held down by game mode.
    pub game_keys: HashSet<u16>,
    /// Currently-down contacts (id, x, y), for the dashboard's live trace.
    pub contacts: Vec<(u8, f32, f32)>,
    pub device: capture::DeviceStatus,
    pub paused: bool,
    /// The connected touchpad's logical maxima `(max_x, max_y)` once known,
    /// so the UI can draw the live trace at the pad's *real* aspect ratio and
    /// outline its honest bounds instead of a placeholder. `None` until a
    /// device reports its `TouchpadInfo` (see `capture::start_capture`).
    pub pad: Option<(u32, u32)>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            state: mode::State::Passthrough,
            last_glyph: None,
            last_candidates: Vec::new(),
            game_keys: HashSet::new(),
            contacts: Vec::new(),
            device: capture::DeviceStatus::Missing,
            paused: false,
            pad: None,
        }
    }
}

/// Control messages any UI thread can send the runtime. One-way: the
/// runtime applies each message to its `Controller`/config and reflects the
/// result back through `Shared` on its own; there is no reply.
pub enum RuntimeMsg {
    ToggleHandwriting,
    ToggleGame,
    SetPaused(bool),
    ConfigChanged(Config),
    TemplatesChanged,
    /// Recording tap: while set, raw contact events are forwarded to this
    /// sender instead of the controller (recording is modal).
    SetTap(Option<Sender<ContactEvent>>),
    Quit,
}

/// `mode::Actions` wired to the real OS: `suppress` for the mouse filter,
/// `inject` for keystrokes, and a mirror of every effect into `Shared` so a
/// UI can render it. Holds its own `prev_keys` (needed to diff game-key
/// holds into down/up strokes) and `strategy` (which `FilterMode` Game mode
/// maps to — a config choice, not something `Controller` itself knows).
struct RealActions {
    shared: Arc<Mutex<Shared>>,
    strategy: MouseFilterStrategy,
    prev_keys: HashSet<u16>,
}

impl Actions for RealActions {
    fn set_mouse(&mut self, m: MouseMode) {
        let fm = match m {
            MouseMode::Off => FilterMode::Off,
            MouseMode::Freeze => FilterMode::Freeze,
            MouseMode::Game => match self.strategy {
                MouseFilterStrategy::BlockReinject => FilterMode::BlockReinject,
                MouseFilterStrategy::ContactGated => FilterMode::ContactGated,
                MouseFilterStrategy::MotionGated => FilterMode::MotionGated,
            },
        };
        suppress::set_filter(fm);
    }

    fn perform(&mut self, action: &Action) {
        inject::send(&inject::action_strokes(action));
    }

    fn set_game_keys(&mut self, keys: &HashSet<u16>) {
        // Inject first, lock second: never hold `shared` across a SendInput call.
        inject::send(&inject::key_set_diff(&self.prev_keys, keys));
        self.prev_keys = keys.clone();
        if let Ok(mut s) = self.shared.lock() {
            s.game_keys = keys.clone();
        }
    }

    fn overlay(&mut self, ev: OverlayEvent) {
        if let Ok(mut s) = self.shared.lock() {
            match ev {
                OverlayEvent::Mode(state) => s.state = state,
                OverlayEvent::Recognized(label) => s.last_glyph = Some((label, Instant::now())),
                OverlayEvent::Unsure => s.last_glyph = Some(("?".to_string(), Instant::now())),
            }
        }
    }
}

/// Build a fresh `Controller` from the current config + template samples.
/// Used at startup and to rebuild after `ConfigChanged`/`TemplatesChanged`.
/// The caller is responsible for `force_exit`-ing the old controller first,
/// so no mouse/key state leaks across the swap.
fn build_controller(
    cfg: &Config,
    samples: &[TemplateSample],
    shared: Arc<Mutex<Shared>>,
) -> Controller<RealActions> {
    let recognizer = DollarP::from_samples(&store::pairs(samples));
    let actions_map = store::action_map(samples);
    let mapper = game::make_mapper(&cfg.game);
    let actions = RealActions { shared, strategy: cfg.game.mouse_filter, prev_keys: HashSet::new() };
    Controller::new(
        recognizer,
        actions_map,
        cfg.gestures.clone(),
        cfg.recognition.reject_p,
        cfg.recognition.margin_p,
        cfg.recognition.direction_weight,
        mapper,
        actions,
    )
}

/// Re-enter whichever mode was active before a `ConfigChanged`/
/// `TemplatesChanged` rebuild swapped in a brand new `Controller` (which
/// always starts in `Passthrough`, per `Controller::new`) -- otherwise
/// every settings tweak or template edit while Handwriting or Game mode was
/// active would silently force the user back out to Passthrough instead of
/// just picking up the fresh config/templates. `toggle_handwriting`/
/// `toggle_game` are the same programmatic entry points the tray menu and
/// Dashboard buttons use, so re-entering goes through the exact same
/// `set_state` teardown/mouse/overlay ordering a fresh gesture would -- the
/// new controller's mapper/suspended/held state is already correct (it's
/// brand new), and suppression re-engages via the normal
/// `set_mouse` -> `RealActions::set_mouse` path (a brief mode-badge flicker
/// on the overlay is expected and fine). A no-op for `Passthrough`.
fn reenter(controller: &mut Controller<RealActions>, prev: mode::State) {
    match prev {
        mode::State::Game => controller.toggle_game(),
        mode::State::Handwriting => controller.toggle_handwriting(),
        mode::State::Passthrough => {}
    }
}

/// How far (normalized pad units, ~1.3 mm on a Magic Trackpad 2) a contact
/// must drift from its anchor before it counts as real movement.
const MOTION_EPS: f32 = 0.008;

/// Decides whether a contact report represents actual finger movement.
///
/// A finger resting on a capacitive pad keeps reporting, jittering a little
/// around one spot, so "a Move event arrived" is NOT the same as "the finger
/// moved" -- treating it that way kept `MotionGated` permanently muted while
/// a direction was held, which is exactly when aiming matters most.
///
/// Each contact keeps an *anchor*: the position where motion was last
/// reported. Jitter oscillates around the anchor and never crosses
/// `MOTION_EPS`; genuine movement -- however slow -- accumulates against a
/// fixed reference until it does, and then re-anchors. Comparing against the
/// previous event instead would miss slow drags entirely, since a slow drag
/// moves only a fraction of `MOTION_EPS` per report.
#[derive(Default)]
struct MotionTracker {
    anchors: std::collections::HashMap<u8, (f32, f32)>,
}

impl MotionTracker {
    /// Feed one contact event; true when it represents real movement.
    fn moved(&mut self, ev: &ContactEvent) -> bool {
        match ev.phase {
            // A landing finger can jump the cursor on its own, so a fresh
            // contact always counts.
            Phase::Down => {
                self.anchors.insert(ev.id, (ev.x, ev.y));
                true
            }
            Phase::Move => {
                let Some(anchor) = self.anchors.get_mut(&ev.id) else {
                    self.anchors.insert(ev.id, (ev.x, ev.y));
                    return true;
                };
                let (dx, dy) = (ev.x - anchor.0, ev.y - anchor.1);
                if (dx * dx + dy * dy).sqrt() >= MOTION_EPS {
                    *anchor = (ev.x, ev.y);
                    true
                } else {
                    false
                }
            }
            Phase::Up => {
                self.anchors.remove(&ev.id);
                false
            }
        }
    }

    fn clear(&mut self) {
        self.anchors.clear();
    }
}

/// Upsert (Down/Move) or remove (Up) one contact in `shared.contacts`, then
/// mirror "any finger down?" into `suppress`'s lock-free contact flag (for
/// `FilterMode::ContactGated`). Runs unconditionally — even while paused or
/// tapped — since the dashboard trace and contact-gated suppression both
/// need real physical contact state, independent of whether the controller
/// is currently listening.
fn update_contacts(shared: &Arc<Mutex<Shared>>, ev: &ContactEvent) {
    let any_down = {
        let Ok(mut s) = shared.lock() else { return };
        match ev.phase {
            Phase::Down | Phase::Move => {
                if let Some(c) = s.contacts.iter_mut().find(|c| c.0 == ev.id) {
                    c.1 = ev.x;
                    c.2 = ev.y;
                } else {
                    s.contacts.push((ev.id, ev.x, ev.y));
                }
            }
            Phase::Up => s.contacts.retain(|c| c.0 != ev.id),
        }
        !s.contacts.is_empty()
    };
    suppress::set_contact_active(any_down);
}

/// Clear the runtime-side view of "what's touching the trackpad right now"
/// when `SetPaused`/`SetTap` engage: `shared.contacts` (the dashboard's live
/// trace) and `suppress`'s contact-active mirror. `Controller::force_exit`
/// (called by both callers just before this) already resets its own
/// detector's in-flight episode state, so nothing on the `Controller` side
/// survives stale -- this function only has these two runtime-level mirrors
/// left to clear. They live here, separate from `Controller`, because the
/// dashboard trace and `ContactGated` suppression both need real physical
/// contact state independent of whatever the controller is currently
/// listening to (paused/tapped or not).
fn reset_contact_tracking(shared: &Arc<Mutex<Shared>>, motion: &mut MotionTracker) {
    motion.clear();
    if let Ok(mut s) = shared.lock() {
        s.contacts.clear();
    }
    suppress::set_contact_active(false);
}

/// Route one raw contact event: always update the dashboard/suppression
/// contact state; then either forward to an active recording tap, drop it
/// (paused), or feed the controller.
#[allow(clippy::too_many_arguments)]
fn handle_event(
    ev: &ContactEvent,
    shared: &Arc<Mutex<Shared>>,
    tap: &mut Option<Sender<ContactEvent>>,
    paused: bool,
    controller: &mut Controller<RealActions>,
    last_activity: &mut Option<Instant>,
    now_ms: u64,
    motion: &mut MotionTracker,
) {
    // Windows synthesizes cursor motion from this same finger movement, and
    // that motion is indistinguishable from a real mouse's at the hook, so
    // *when the pad actually moved* is the only signal `MotionGated` has.
    if motion.moved(ev) {
        suppress::note_trackpad_motion();
    }
    update_contacts(shared, ev);

    if let Some(sender) = tap.take() {
        // Recording is modal: the controller was already force_exited when
        // the tap was set, so every event goes to the recorder instead.
        if sender.send(*ev).is_ok() {
            *tap = Some(sender);
        }
        // else: the recorder's receiver hung up -- drop the tap, same as SetTap(None).
        return;
    }

    if paused {
        return; // still tracked above (dashboard + ContactGated); not fed to the controller
    }

    controller.on_event(ev, now_ms);
    *last_activity = Some(Instant::now());
}

/// Required idle-after-last-contact gap before the buffered character
/// finalizes: the fast `pause_ms` normally, or the longer
/// `multi_stroke_pause_ms` while the strokes drawn so far plausibly begin a
/// trained letter with more strokes than we have yet (see
/// `Controller::pending_needs_more_time`) -- e.g. give the pen time to reach
/// the dot on "i"/"j" instead of finalizing mid-letter. Re-evaluated on every
/// call rather than cached: once the trailing stroke lands and nothing
/// trained needs more, this drops back to the fast pause immediately.
fn pause_for(cfg: &Config, controller: &Controller<RealActions>) -> Duration {
    if controller.pending_needs_more_time(cfg.recognition.prefix_min_score) {
        Duration::from_millis(cfg.recognition.multi_stroke_pause_ms)
    } else {
        Duration::from_millis(cfg.recognition.pause_ms)
    }
}

/// Copy the controller's latest classify() candidates into `Shared`. Called
/// once per loop tick rather than strictly "per event batch": the common
/// path to a finalized character is the *pause* timeout below, not an
/// incoming event -- by definition nothing is arriving right when a
/// character is finalized, so gating this on event-arrival alone would
/// leave the readout stale for exactly the case it exists to show.
fn refresh_candidates(shared: &Arc<Mutex<Shared>>, controller: &Controller<RealActions>) {
    let candidates = match controller.last_recognition() {
        Some(Recognition::Letter { candidates, .. }) => candidates.clone(),
        Some(Recognition::Unsure { candidates }) => candidates.clone(),
        None => return, // nothing classified yet; leave the readout as-is
    };
    if let Ok(mut s) = shared.lock() {
        s.last_candidates = candidates;
    }
}

/// Belt-and-braces teardown for the runtime thread, released automatically
/// when this drops. `run`'s own explicit teardown at the bottom of the
/// function (see its comment) already covers every *normal* exit path --
/// `Quit`, the capture channel dying, the control channel dying -- by
/// running the same two releases directly. What it can't cover is the loop
/// panicking partway through an iteration: a panic here only unwinds this
/// thread (no `panic = "abort"` in this workspace), so without a `Drop`-based
/// guard a bug mid-loop could leave the mouse permanently suppressed and/or
/// game keys permanently held down, with no way to recover short of killing
/// the process. Installing this at loop start means it's in scope for every
/// iteration, so it runs during unwinding no matter which iteration panics.
///
/// Needs no state of its own to know what to release: `shared.game_keys`
/// already doubles as "keys currently held" (`RealActions::set_game_keys`
/// mirrors `prev_keys` there on every change), so the guard just reads that
/// through the same `shared` handle `run` already has.
struct TeardownGuard {
    shared: Arc<Mutex<Shared>>,
}

impl Drop for TeardownGuard {
    fn drop(&mut self) {
        suppress::set_filter(FilterMode::Off);
        let held = self.shared.lock().map(|s| s.game_keys.clone()).unwrap_or_default();
        if !held.is_empty() {
            inject::send(&inject::key_set_diff(&held, &HashSet::new()));
        }
    }
}

/// Spawn the runtime thread. Returns immediately; all work -- including the
/// first-run config write, device probe, and the poll loop -- happens on
/// the spawned thread.
pub fn spawn(shared: Arc<Mutex<Shared>>, rx: Receiver<RuntimeMsg>) -> JoinHandle<()> {
    thread::spawn(move || run(shared, rx))
}

fn run(shared: Arc<Mutex<Shared>>, rx: Receiver<RuntimeMsg>) {
    let config_path = paths::config_file();
    let templates_path = paths::templates_file();

    if !config_path.exists() {
        if let Err(e) = Config::default().save(&config_path) {
            crate::logging::log(&format!("runtime: failed to write default config: {e}"));
        }
    }

    let (events, pad_dims) = capture::start_capture();
    suppress::spawn_hook_thread();
    mousefilter::spawn();

    let mut cfg = Config::load(&config_path);
    let mut samples = store::load(&templates_path);

    if let Ok(mut s) = shared.lock() {
        s.device = capture::device_status();
    }

    let mut controller = build_controller(&cfg, &samples, shared.clone());
    let mut tap: Option<Sender<ContactEvent>> = None;
    let mut paused = false;
    let mut last_activity: Option<Instant> = None;
    let mut motion = MotionTracker::default();
    let mut last_reassert = Instant::now();
    let loop_start = Instant::now();
    let mut last_probe = Instant::now();

    // See TeardownGuard's doc comment: belt-and-braces for a panic partway
    // through the loop below. A no-op on every normal exit path (the
    // explicit teardown at the bottom of this function already ran first;
    // both of the guard's releases are idempotent).
    let _teardown_guard = TeardownGuard { shared: shared.clone() };

    'main: loop {
        match events.recv_timeout(POLL) {
            Ok(ev) => {
                let now_ms = loop_start.elapsed().as_millis() as u64;
                handle_event(&ev, &shared, &mut tap, paused, &mut controller, &mut last_activity, now_ms, &mut motion);
                // Drain whatever else is already queued this tick without
                // re-blocking -- several fingers moving at once shouldn't
                // each wait out a fresh 20ms poll.
                while let Ok(ev) = events.try_recv() {
                    let now_ms = loop_start.elapsed().as_millis() as u64;
                    handle_event(&ev, &shared, &mut tap, paused, &mut controller, &mut last_activity, now_ms, &mut motion);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break 'main, // capture thread died
        }

        if suppress::take_esc() {
            controller.force_exit();
        }

        // Finalize a buffered character once the finger has paused --
        // identical shape to the old mode::runtime loop, except how long to
        // wait is picked fresh each tick by `pause_for` instead of a single
        // constant (see its doc comment).
        if controller.state() == mode::State::Handwriting
            && !controller.stroke_in_progress()
            && controller.has_pending_char()
        {
            let required = pause_for(&cfg, &controller);
            if matches!(last_activity, Some(t) if t.elapsed() >= required) {
                controller.finalize_char();
                last_activity = None;
            }
        }

        refresh_candidates(&shared, &controller);

        // Tick-time only (see DEVICE_PROBE_INTERVAL's doc comment) -- not
        // gated on event arrival, since the whole point is to notice a
        // device that appears/disappears independent of any contact event.
        if last_probe.elapsed() >= DEVICE_PROBE_INTERVAL {
            last_probe = Instant::now();
            let status = capture::device_status();
            let pad = capture::unpack_dims(pad_dims.load(std::sync::atomic::Ordering::Relaxed));
            if let Ok(mut s) = shared.lock() {
                s.device = status;
                s.pad = pad;
            }
        }

        // Only while BlockReinject is actually running: winit keeps taking
        // the mouse usage back for its own device events, and a stolen
        // registration means no raw reports, which means no mouse at all in
        // game mode. Re-asserting costs one syscall.
        if suppress::filter() == FilterMode::BlockReinject
            && last_reassert.elapsed() >= RAW_REASSERT_INTERVAL
        {
            last_reassert = Instant::now();
            mousefilter::reassert_registration();
        }

        loop {
            match rx.try_recv() {
                Ok(RuntimeMsg::ToggleHandwriting) => controller.toggle_handwriting(),
                Ok(RuntimeMsg::ToggleGame) => controller.toggle_game(),
                Ok(RuntimeMsg::SetPaused(p)) => {
                    controller.force_exit();
                    paused = p;
                    if let Ok(mut s) = shared.lock() {
                        s.paused = p;
                    }
                    reset_contact_tracking(&shared, &mut motion);
                }
                Ok(RuntimeMsg::SetTap(t)) => {
                    controller.force_exit();
                    tap = t;
                    reset_contact_tracking(&shared, &mut motion);
                }
                Ok(RuntimeMsg::ConfigChanged(c)) => {
                    let prev = controller.state();
                    controller.force_exit();
                    cfg = c;
                    controller = build_controller(&cfg, &samples, shared.clone());
                    reenter(&mut controller, prev);
                }
                Ok(RuntimeMsg::TemplatesChanged) => {
                    let prev = controller.state();
                    controller.force_exit();
                    samples = store::load(&templates_path);
                    controller = build_controller(&cfg, &samples, shared.clone());
                    reenter(&mut controller, prev);
                }
                Ok(RuntimeMsg::Quit) => {
                    controller.force_exit();
                    suppress::set_filter(FilterMode::Off);
                    break 'main;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'main, // no UI left to control us
            }
        }
    }

    // Defensive teardown: however the loop broke -- explicit Quit, the
    // capture channel dying, or the control channel dying -- leaves no
    // suppressed mouse and no held game keys behind. Idempotent with the
    // Quit arm above (force_exit()/set_filter(Off) are both no-ops if
    // already in that state).
    controller.force_exit();
    suppress::set_filter(FilterMode::Off);
}

/// Dev wrapper for the `handwrite` bin: build a `Shared`/channel, `spawn`,
/// then block forever printing state transitions once a second. Replaces
/// the old standalone `handwrite` console loop now that the engine takes a
/// `Shared` + control channel instead of running solo.
pub fn run_console() {
    let shared = Arc::new(Mutex::new(Shared::default()));
    // Kept alive for the life of the process so `rx` never sees Disconnected
    // -- this console has no UI to drive `RuntimeMsg`, it only observes.
    let (_tx, rx) = mpsc::channel::<RuntimeMsg>();
    let _handle = spawn(shared.clone(), rx);

    println!(
        "handwriting runtime started. 5-finger tap toggles handwriting; \
         5-finger swipe-up toggles game mode; Esc exits either. Ctrl+C to quit."
    );

    let mut last_state: Option<mode::State> = None;
    loop {
        thread::sleep(Duration::from_secs(1));
        let state = shared.lock().map(|s| s.state).ok();
        if state != last_state {
            if let Some(s) = state {
                println!(">>> state: {s:?}");
            }
            last_state = state;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `reenter` is what stands between a settings/template edit and
    /// silently dumping the user back to Passthrough (Task: final-review
    /// Fix 4). `build_controller` always returns a fresh `Passthrough`
    /// controller (real `RealActions`, but neither `toggle_handwriting`/
    /// `toggle_game`/`Passthrough`-noop below ever holds game keys or
    /// performs an `Action`, so this never actually injects input --  only
    /// `suppress::set_filter`'s process-global atomic and the local
    /// `shared` mutex are touched, both safe to exercise in-process).
    #[test]
    fn reenter_restores_previously_active_mode() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let cfg = Config::default();
        let samples: Vec<TemplateSample> = Vec::new();

        let mut handwriting = build_controller(&cfg, &samples, shared.clone());
        reenter(&mut handwriting, mode::State::Handwriting);
        assert_eq!(handwriting.state(), mode::State::Handwriting);

        let mut game = build_controller(&cfg, &samples, shared.clone());
        reenter(&mut game, mode::State::Game);
        assert_eq!(game.state(), mode::State::Game);

        let mut passthrough = build_controller(&cfg, &samples, shared.clone());
        reenter(&mut passthrough, mode::State::Passthrough);
        assert_eq!(passthrough.state(), mode::State::Passthrough);
    }

    /// End-to-end shape of the `ConfigChanged`/`TemplatesChanged` arms:
    /// capture `prev` before `force_exit` (which would otherwise reset it
    /// to `Passthrough` first), rebuild, then `reenter`.
    #[test]
    fn full_reload_sequence_ends_back_in_the_same_mode() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let cfg = Config::default();
        let samples: Vec<TemplateSample> = Vec::new();

        let mut controller = build_controller(&cfg, &samples, shared.clone());
        controller.toggle_handwriting();
        assert_eq!(controller.state(), mode::State::Handwriting);

        let prev = controller.state();
        controller.force_exit();
        controller = build_controller(&cfg, &samples, shared.clone());
        reenter(&mut controller, prev);

        assert_eq!(controller.state(), mode::State::Handwriting);
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    #[test]
    fn landing_finger_counts_as_motion() {
        let mut m = MotionTracker::default();
        assert!(m.moved(&ev(0, 0.5, 0.5, Phase::Down)));
    }

    #[test]
    fn jitter_around_one_spot_is_never_motion() {
        // A finger held still still reports; treating those reports as
        // movement is what kept the mouse muted while holding a direction.
        let mut m = MotionTracker::default();
        m.moved(&ev(0, 0.5, 0.5, Phase::Down));
        for i in 0..200 {
            let wobble = if i % 2 == 0 { 0.001 } else { -0.001 };
            assert!(
                !m.moved(&ev(0, 0.5 + wobble, 0.5 - wobble, Phase::Move)),
                "jitter at step {i} was reported as movement"
            );
        }
    }

    #[test]
    fn slow_drift_accumulates_until_it_counts() {
        // Each step is far below MOTION_EPS, so comparing against the
        // previous event would never fire; against a fixed anchor it must.
        let mut m = MotionTracker::default();
        m.moved(&ev(0, 0.5, 0.5, Phase::Down));
        let mut x = 0.5;
        let mut fired = false;
        for _ in 0..20 {
            x += MOTION_EPS / 5.0;
            if m.moved(&ev(0, x, 0.5, Phase::Move)) {
                fired = true;
                break;
            }
        }
        assert!(fired, "slow drag never registered as movement");
    }

    #[test]
    fn a_real_swipe_counts_immediately() {
        let mut m = MotionTracker::default();
        m.moved(&ev(0, 0.5, 0.5, Phase::Down));
        assert!(m.moved(&ev(0, 0.7, 0.5, Phase::Move)));
    }

    #[test]
    fn lifting_forgets_the_contact() {
        let mut m = MotionTracker::default();
        m.moved(&ev(0, 0.5, 0.5, Phase::Down));
        assert!(!m.moved(&ev(0, 0.5, 0.5, Phase::Up)));
        assert!(m.anchors.is_empty());
    }
}
