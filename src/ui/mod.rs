//! Product UI: `ProductApp` is the settings/training window shell (sidebar
//! nav over five pages) plus tray/close-to-hide plumbing; `record` is the
//! reusable on-trackpad recording surface (`RecordPane`) the Characters
//! page's record modal is built on, carved in Task 16 out of what used to
//! be a whole standalone recording app (see `record.rs`'s doc comment).
//!
//! Unlike `runtime`/`suppress`/`tray`/`autostart`, this file is NOT
//! `#![cfg(windows)]` at the top: `record`'s capture-assemble-paint core
//! (`RecordPane`, minus its `begin`/`end`) has no Windows dependency and
//! must keep building on any host, same as the old top-level `ui.rs` did.
//! Only `ProductApp`/`run_app` actually need Windows (they hold the
//! Windows-only `runtime::Shared`/`RuntimeMsg` and `tray::Tray`), so that
//! half lives in a private `product` submodule gated as a whole, then
//! re-exported under the same names the rest of the app expects
//! (`ui::ProductApp`, `ui::Page`, `ui::run_app`) — one gate on the module
//! instead of one on every item inside it.

pub mod paint;
pub mod record;

// The five page modules plus `theme`/`widgets` live here (top level,
// alongside `record`) rather than nested inside the `product` module
// below: `product` is an *inline* module (braced, not `mod product;`),
// and an inline module's nested `mod foo;` children resolve under a
// `<parent>/<inline-mod-name>/` subdirectory (`src/ui/product/theme.rs`),
// not next to the file the inline module itself is written in. Only
// `ui/mod.rs`'s own top level maps to `src/ui/`, which is where the
// task file layouts across Tasks 15-17 put all of these. Each is gated
// individually (rather than folded into `product`'s one gate) since
// that's the only way to get Windows-only modules at this level: `record`
// above is deliberately the one top-level module that must build on any
// host, so it isn't part of this gate.
#[cfg(windows)]
mod characters;
#[cfg(windows)]
mod dashboard;
#[cfg(windows)]
mod gamemode;
#[cfg(windows)]
mod gestures;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod widgets;
#[cfg(windows)]
mod wizard;

/// The one config-mutation protocol every settings-editing page
/// (Gestures/Game Mode/Settings) follows, immediately after any widget's
/// `changed()` fires: persist to disk, then tell the runtime thread to
/// rebuild its `Controller` from the new values. A failed save is
/// swallowed (`.ok()`) rather than surfaced -- the in-memory `config` this
/// frame and every frame after is still correct either way, only the
/// on-disk copy could lag, and there's no sensible place on these pages to
/// report a bare disk-write failure (contrast `settings::startup_card`'s
/// autostart toggle, which fails for a real, actionable reason and does
/// get an inline error label). RON is tiny, so saving on every
/// slider-tick/checkbox-click rather than debouncing is an acceptable
/// trade for not having to track "dirty" separately.
///
/// Lives here rather than in `widgets.rs` (also a candidate "shared spot")
/// because every one of its callers -- `gestures`/`gamemode`/`settings` --
/// is a *descendant* module of `ui` (this file), same as `characters`/
/// `dashboard`, so a plain private `fn` here is already visible to all of
/// them with no `pub` needed; `widgets` is a *sibling* of those modules
/// and would need to export it instead.
#[cfg(windows)]
fn save_and_notify(config: &crate::config::Config, tx: &std::sync::mpsc::Sender<crate::runtime::RuntimeMsg>) {
    config.save(crate::paths::config_file()).ok();
    let _ = tx.send(crate::runtime::RuntimeMsg::ConfigChanged(config.clone()));
}

/// Whether `ProductApp::new` should start first-run straight into the guided
/// training wizard (Task 8; the canonical style-pick screen was dropped in
/// D-Task 2 -- see `ProductApp::new`'s `first_run` wiring), decided once at
/// construction from the persisted flag AND the template
/// count -- deliberately an AND, not just `!onboarded`: an existing user
/// (templates already present, e.g. a config.ron predating this field, which
/// `#[serde(default)]` loads as `onboarded: false`) must never see onboarding
/// just because their config is old, and a user who later empties their
/// templates after already onboarding must not be re-prompted (`onboarded`
/// is already `true` by then). Free (not a `ProductApp` method) and outside
/// the `#[cfg(windows)]` `product` module so this logic is unit-testable
/// without an `egui::Context` and builds on any host.
fn should_onboard(onboarded: bool, template_count: usize) -> bool {
    !onboarded && template_count == 0
}

/// The ordering contract for every destructive template switch (profile load,
/// style load, and any future import), factored out of the `#[cfg(windows)]`
/// `ProductApp` so it is unit-testable on any host without an `egui::Context`,
/// a runtime channel, or the filesystem: the **outgoing** templates are handed
/// to `autosave` and only **after** that returns are they overwritten by
/// `incoming`, which is then handed to `persist_and_notify`. Both effects are
/// injected as closures, so `ProductApp::switch_templates` binds them to the
/// real `%APPDATA%` autosave + `store::save`/`TemplatesChanged`, while the test
/// binds them to a recorder that proves autosave strictly precedes the replace
/// (and sees the pre-switch set, not the new one). This is the single choke
/// point that makes "autosave can never be skipped before a replace" a
/// structural guarantee rather than a convention every call site must remember.
fn orchestrate_switch(
    live: &mut Vec<crate::recognizer::store::TemplateSample>,
    incoming: Vec<crate::recognizer::store::TemplateSample>,
    autosave: impl FnOnce(&[crate::recognizer::store::TemplateSample]),
    persist_and_notify: impl FnOnce(&[crate::recognizer::store::TemplateSample]),
) {
    autosave(live); // snapshots the OUTGOING set
    *live = incoming; // replace
    persist_and_notify(live); // now the NEW set
}

/// Decodes the bundled taskbar/titlebar icon (Task 12: an amber pen-nib
/// mark on a dark rounded tile -- see `assets/icon.png`, drawn to match
/// `paint::icon_characters`'s Characters-rail glyph so the real window
/// icon shares the app's own visual language instead of eframe's default
/// "e") into the RGBA buffer `egui::ViewportBuilder::with_icon` wants.
///
/// Lives here rather than inside the `#[cfg(windows)]` `product` module
/// (where `run_app`'s `ViewportBuilder` is built and this is called from)
/// because decoding a PNG via the `image` crate has no Windows dependency,
/// same reasoning as `should_onboard`/`orchestrate_switch` above -- it lets
/// the decode, and its unit test below, build and run on any host.
///
/// Returns `Err` (never panics) if the bundled PNG fails to decode, so a
/// corrupt or missing icon degrades the app to eframe's default icon at
/// startup instead of taking it down; `run_app` logs the failure via
/// `crate::logging::log` before falling back.
fn load_icon() -> Result<egui::IconData, image::ImageError> {
    let bytes = include_bytes!("../../assets/icon.png");
    let rgba = image::load_from_memory(bytes)?.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(egui::IconData { rgba: rgba.into_raw(), width, height })
}

#[cfg(test)]
mod tests {
    use super::{load_icon, orchestrate_switch, should_onboard};
    use crate::action::Action;
    use crate::model::Gesture;
    use crate::recognizer::store::{SampleSource, TemplateSample};

    /// Catches a corrupt/missing `assets/icon.png` at test time (`cargo
    /// test --lib`) instead of at first launch: the bundled icon must
    /// decode to a non-empty, correctly-sized RGBA buffer.
    #[test]
    fn icon_decodes_to_expected_rgba() {
        let icon = load_icon().expect("assets/icon.png must decode");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert!(icon.rgba.iter().any(|&b| b != 0), "icon must not be fully blank/transparent");
    }

    #[test]
    fn onboard_only_when_flag_unset_and_empty() {
        assert!(should_onboard(false, 0));
        assert!(!should_onboard(true, 0)); // dismissed earlier
        assert!(!should_onboard(false, 27)); // existing user, pre-flag config
        assert!(!should_onboard(true, 27));
    }

    fn sample(label: &str) -> TemplateSample {
        TemplateSample {
            label: label.to_string(),
            action: Action::Text(label.to_string()),
            gesture: Gesture { strokes: Vec::new() },
            source: SampleSource::User,
        }
    }

    #[test]
    fn switch_autosaves_outgoing_before_replacing() {
        use std::cell::RefCell;
        // A shared trace of what happened, in order, plus what each step saw.
        let events: RefCell<Vec<&'static str>> = RefCell::new(Vec::new());
        let autosaved: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let persisted: RefCell<Vec<String>> = RefCell::new(Vec::new());

        let mut live = vec![sample("old")];
        let incoming = vec![sample("new1"), sample("new2")];

        orchestrate_switch(
            &mut live,
            incoming,
            |outgoing| {
                events.borrow_mut().push("autosave");
                *autosaved.borrow_mut() = outgoing.iter().map(|s| s.label.clone()).collect();
            },
            |current| {
                events.borrow_mut().push("persist");
                *persisted.borrow_mut() = current.iter().map(|s| s.label.clone()).collect();
            },
        );

        // Autosave ran, and ran BEFORE the persist/replace.
        assert_eq!(*events.borrow(), vec!["autosave", "persist"]);
        // Autosave saw the OUTGOING (pre-switch) set...
        assert_eq!(*autosaved.borrow(), vec!["old".to_string()]);
        // ...and persist/notify saw the NEW set, which is now live.
        assert_eq!(*persisted.borrow(), vec!["new1".to_string(), "new2".to_string()]);
        assert_eq!(live.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), vec!["new1", "new2"]);
    }
}

#[cfg(windows)]
mod product {
    use super::settings::SettingsAction;
    use super::{characters, dashboard, gamemode, gestures, overlay, paint, settings, theme, wizard};
    use crate::profiles;
    use crate::action::Action;
    use crate::config::Config;
    use crate::geom::Point;
    use crate::model::{Gesture, Stroke};
    use crate::recognizer::store::{self, TemplateSample};
    use crate::runtime::{RuntimeMsg, Shared};
    use crate::tray::{Tray, TrayCmd};
    use crate::ui::record::RecordPane;
    use eframe::egui;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Sidebar destinations, in display order.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Page {
        Dashboard,
        Characters,
        Gestures,
        GameMode,
        Settings,
    }

    /// Rail slot order, `Dashboard` 0 .. `Settings` 4 -- the one place
    /// `ProductApp::update` maps a `Page` to/from its position in the icon
    /// rail (compare `preview_scene`'s parallel `scene_index` for
    /// `PreviewScene`).
    const RAIL_PAGES: [Page; 5] = [Page::Dashboard, Page::Characters, Page::Gestures, Page::GameMode, Page::Settings];

    /// Draws the chrome shared by the real app window and the `preview_scene`
    /// screenshot harness -- background hatch, the 64px icon rail, and a
    /// topbar (tracked title + live/idle mode chip) -- and returns the
    /// content rect pages should draw into, inset past the rail and topbar.
    /// `active` is the rail slot index (see `RAIL_PAGES`); `live` drives the
    /// topbar chip. Both callers (`ProductApp::update` and `preview_scene`)
    /// go through this one function so the rail/topbar/inset geometry can
    /// never drift between the running app and its screenshots.
    fn draw_shell(ui: &mut egui::Ui, active: usize, mode_label: &str, live: bool) -> (egui::Rect, Option<usize>) {
        let full = ui.max_rect();
        let painter = ui.painter().clone();
        paint::draw_hatch(&painter, full);
        let clicked = paint::nav_rail(ui, full.height(), active);

        let topbar = egui::Rect::from_min_size(
            egui::pos2(full.left() + paint::RAIL_W, full.top()),
            egui::vec2(full.width() - paint::RAIL_W, paint::TOPBAR_H),
        );
        painter.line_segment([topbar.left_bottom(), topbar.right_bottom()], egui::Stroke::new(1.0, paint::CARD_BORDER));
        paint::draw_tracked_lc(
            &painter,
            topbar.left() + 28.0,
            topbar.center().y,
            "TRACKPAD HANDWRITING",
            paint::fid(15.0, paint::bahn()),
            paint::TEXT_PRIMARY,
            1.6,
        );
        // Pill shows the actual mode (IDLE / HANDWRITING / GAME), glowing amber
        // when live -- one status vocabulary shared with the Dashboard MODE
        // card, instead of a separate live/idle word. Width fits the label
        // (HANDWRITING is far wider than IDLE).
        let chip_font = paint::fid(11.0, paint::bahn());
        let label_w = paint::tracked_width(&painter, &mode_label.to_uppercase(), &chip_font, 1.5);
        let chip_size = egui::vec2((label_w + 32.0).max(74.0), 28.0);
        let chip_rect = egui::Rect::from_min_size(
            egui::pos2(topbar.right() - chip_size.x - 24.0, topbar.center().y - chip_size.y / 2.0),
            chip_size,
        );
        paint::chip(&painter, chip_rect, mode_label, live);

        let content_rect = egui::Rect::from_min_max(egui::pos2(topbar.left() + 32.0, topbar.bottom() + 24.0), full.max);
        (content_rect, clicked)
    }

    /// The settings/training window. Talks to the always-on runtime thread
    /// only through `shared` (read) and `tx` (write) — see `runtime.rs` —
    /// never touching capture/hooks/injection directly itself.
    ///
    /// `config` is read by the overlay and Dashboard page (Task 15) and
    /// mutated by Gestures/Game Mode/Settings (Task 17, through each
    /// page's own `Params` and the shared `save_and_notify` above).
    /// Characters (Task 16) is the only page that mutates `samples`.
    pub struct ProductApp {
        shared: Arc<Mutex<Shared>>,
        tx: Sender<RuntimeMsg>,
        config: Config,
        samples: Vec<TemplateSample>,
        page: Page,
        tray: Option<Tray>,
        /// What the overlay last showed and when, kept across frames so it
        /// can fade out smoothly instead of vanishing the instant `state`
        /// returns to `Passthrough`; see `overlay::Held`.
        overlay_held: overlay::Held,
        /// The Characters page's on-trackpad recording surface. Lives here
        /// (not inside `characters`) so it survives across frames the same
        /// way `samples`/`config` do; `characters::show` only ever borrows
        /// it for the duration of one frame.
        record_pane: RecordPane,
        /// `Some` for as long as the Characters page's record modal is
        /// open -- i.e. for as long as `record_pane`'s tap is open too.
        /// The two are meant to be set/cleared together; see `end_recording`.
        recording: Option<characters::RecordingSession>,
        /// `Some` while the window is "closed to tray". See [`Parked`].
        parked: Option<Parked>,
        /// The Dashboard hero's live-trace path: normalized (0..1) trackpad
        /// points of the current (or most-recent) finger stroke, accumulated
        /// across frames so the panel shows the *actual* ink drawn rather than
        /// a synthetic placeholder. Held here (not on the page, which is
        /// per-frame stateless) so it survives page switches and persists after
        /// the finger lifts. Cleared and restarted when a new stroke begins.
        hero_trace: Vec<(f32, f32)>,
        /// Whether a finger was on the pad last frame -- the edge that tells
        /// the accumulator a *new* stroke is starting (so it clears the old
        /// trace) versus continuing the current one.
        hero_drawing: bool,
        /// Recent recognitions `(label, top score)`, newest last, for the
        /// Dashboard feed. `Shared` only holds the single latest glyph, so this
        /// history is accumulated here as `last_glyph` changes.
        recent: Vec<(String, f32)>,
        /// The `Instant` of the last `last_glyph` we recorded, so a *new*
        /// recognition (changed instant) is told apart from the same one still
        /// sitting in `Shared`.
        last_glyph_at: Option<Instant>,
        /// The guided training wizard, `Some` while it is the active
        /// full-window takeover (in place of the normal shell). `Some` from
        /// construction when this is a first-run launch (D-Task 2: the
        /// canonical style-pick onboarding screen was dropped, so a first
        /// run goes straight into the wizard -- see `ProductApp::new`), or
        /// entered later from Settings via [`ProductApp::launch_wizard`].
        wizard: Option<wizard::WizardState>,
    }

    /// Cap on `hero_trace` length: one handwritten character is well under
    /// this many samples, and it bounds the work `paint::ink` does per frame.
    const HERO_TRACE_MAX: usize = 600;
    /// How many recent recognitions the Dashboard feed keeps.
    const RECENT_MAX: usize = 12;

    /// Where to put the window back when it is reopened, plus when it was
    /// parked.
    ///
    /// "Hidden to tray" is implemented by parking the window off-screen at
    /// 1x1 rather than by `ViewportCommand::Visible(false)`, because eframe
    /// runs `App::update` only in response to a window repaint: a hidden
    /// (or minimized) window is never repainted, so `update` stops being
    /// called entirely, taking tray polling and the overlay down with it --
    /// the tray menu goes dead, including Quit. `request_repaint` from
    /// another thread does not revive it, and neither does keeping a child
    /// viewport alive (that viewport can only be re-rendered from `update`,
    /// which is exactly what has stopped). An off-screen window still gets
    /// repainted, so frames keep flowing.
    /// `examples/hidden_update_probe.rs` demonstrates all four cases.
    struct Parked {
        /// Size to restore; the window keeps its 1x1 size while parked.
        size: egui::Vec2,
        /// Position to restore, if the backend reported one when parking.
        pos: Option<egui::Pos2>,
        /// Parking usually happens while the window is focused, so a focus
        /// report from the same instant would immediately unpark it again.
        at: Instant,
        /// Whether focus has left this window at least once since parking.
        ///
        /// Clicking the close button parks a window that is still focused,
        /// and an off-screen window can simply *keep* that focus — so
        /// treating "focused" as the reopen signal made the window spring
        /// straight back a moment after being closed. Requiring focus to be
        /// lost first turns the trigger into a real transition (the user
        /// picked the window out of the taskbar or Alt-Tab) rather than a
        /// level that was never false to begin with.
        was_unfocused: bool,
    }

    /// Somewhere far off any real monitor.
    const PARK_POS: egui::Pos2 = egui::pos2(-30000.0, -30000.0);
    /// Focus reports within this long after parking are ignored (see [`Parked::at`]).
    const PARK_SETTLE: Duration = Duration::from_millis(700);

    impl ProductApp {
        pub fn new(shared: Arc<Mutex<Shared>>, tx: Sender<RuntimeMsg>) -> Self {
            // A tray-less run is a degraded but working app (Settings is
            // still reachable by re-running the exe, single-instance guard
            // aside) rather than a startup crash — same hardened posture
            // as suppress::spawn_hook_thread/mousefilter::spawn.
            let tray = match Tray::new() {
                Ok(t) => Some(t),
                Err(e) => {
                    crate::logging::log(&format!("tray: {e} (continuing without a tray icon)"));
                    None
                }
            };
            let config = Config::load(crate::paths::config_file());
            let samples = store::load(crate::paths::templates_file());
            // D-Task 2: no more style-pick onboarding screen -- a first run
            // (empty templates, not yet onboarded) goes straight into the
            // guided wizard. `from_onboarding: true` is what makes finishing
            // or quitting that wizard commit `config.onboarded` (see
            // `update`'s wizard-outcome handling) and land on Characters.
            let first_run = super::should_onboard(config.onboarded, samples.len());
            let mut record_pane = RecordPane::new();
            if first_run {
                record_pane.begin(&tx);
            }
            Self {
                shared,
                tx,
                config,
                samples,
                page: Page::Dashboard,
                tray,
                overlay_held: None,
                record_pane,
                recording: None,
                parked: None,
                hero_trace: Vec::new(),
                hero_drawing: false,
                recent: Vec::new(),
                last_glyph_at: None,
                wizard: if first_run { Some(wizard::WizardState::new(true)) } else { None },
            }
        }

        /// Launch the guided training wizard outside onboarding (the Settings
        /// "Run training wizard" entry point). `from_onboarding` is false so
        /// finishing just returns to the shell without touching the onboarding
        /// flag. Opens the record tap immediately (there is no depth pre-prompt
        /// anymore -- the user controls sample count by how many they draw
        /// before pausing), which is why `WizardState::is_training` is always
        /// true while the wizard is active.
        pub fn launch_wizard(&mut self) {
            self.wizard = Some(wizard::WizardState::new(false));
            self.record_pane.begin(&self.tx);
        }

        /// Launch the fluid wizard scoped to just `labels` -- the Characters
        /// "top up under-sampled" entry point, which passes the labels below
        /// the sample target so the user re-records only those (no skipping
        /// through the whole alphabet). Same tap/finish contract as
        /// [`launch_wizard`]; a `from_onboarding: false` run, so finishing just
        /// returns to the shell (here, the Characters page it was launched
        /// from). Caller guarantees `labels` is non-empty.
        pub fn launch_wizard_for(&mut self, labels: Vec<String>) {
            self.wizard = Some(wizard::WizardState::for_labels(labels));
            self.record_pane.begin(&self.tx);
        }

        /// Replace the live template set, always autosaving the outgoing setup
        /// first. The single method every destructive template replacement
        /// (profile load, style load) goes through, so the
        /// autosave-before-replace ordering can never be forgotten on a new
        /// path -- it delegates to the host-independent, unit-tested
        /// [`super::orchestrate_switch`] rather than open-coding the order here.
        /// Recognition config is intentionally NOT touched here: a style
        /// carries no recognition tuning, and a profile load applies its own
        /// recognition separately *after* this returns -- so the autosave still
        /// snapshots the true outgoing recognition alongside the outgoing
        /// templates (see `update`'s `LoadProfile` handler).
        fn switch_templates(&mut self, new_samples: Vec<TemplateSample>) {
            let recognition = self.config.recognition.clone();
            let tx = self.tx.clone();
            super::orchestrate_switch(
                &mut self.samples,
                new_samples,
                |outgoing| profiles::autosave_before_switch(crate::paths::profiles_dir(), outgoing, &recognition),
                |current| {
                    store::save(crate::paths::templates_file(), current).ok();
                    let _ = tx.send(RuntimeMsg::TemplatesChanged);
                },
            );
        }

        /// Commits (dismisses) onboarding: persists `config.onboarded = true`
        /// so the flag survives a restart and `should_onboard` never routes a
        /// later launch back into the first-run wizard. Called from
        /// `update`'s wizard-outcome handling when `from_onboarding` is true,
        /// on EITHER `Finish` or `Quit` -- committing to the first-run wizard
        /// at all (even bailing out partway) dismisses onboarding for good,
        /// same as the old style-pick screen's "any path commits" contract.
        fn finish_onboarding(&mut self) {
            self.config.onboarded = true;
            super::save_and_notify(&self.config, &self.tx);
        }

        /// "Close to tray": park the window off-screen at 1x1 instead of
        /// hiding it, so frames -- and with them tray polling and the
        /// overlay -- keep running. See [`Parked`].
        fn park(&mut self, ctx: &egui::Context) {
            if self.parked.is_some() {
                return;
            }
            // A wizard parked mid-training holds `record_pane`'s tap open just
            // as the Characters modal does; `end_recording` (called alongside
            // this park in `update`) only tears down the tap when
            // `self.recording` is set, which the wizard never touches. Left
            // open, the runtime's `handle_event` routes every contact to the
            // now-unpolled recorder channel *before* its paused check
            // (`runtime.rs`), so Handwriting/Game recognition would go silently
            // dead while parked. End the wizard's tap here so recognition
            // resumes; `unpark` re-opens it so the user can keep drawing.
            if self.wizard_tap_open() {
                self.record_pane.end(&self.tx);
            }
            // Size comes from `inner_rect`, position from `outer_rect`:
            // `InnerSize` restores the content area, so feeding it an outer
            // size would grow the window by its borders on every
            // park/reopen cycle.
            let (size, pos) = ctx.input(|i| {
                let vp = i.viewport();
                (
                    vp.inner_rect.map(|r| r.size()).unwrap_or(egui::vec2(1000.0, 864.0)),
                    vp.outer_rect.map(|r| r.min),
                )
            });
            self.parked = Some(Parked { size, pos, at: Instant::now(), was_unfocused: false });
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(PARK_POS));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1.0, 1.0)));
        }

        /// Bring a parked window back where it was and focus it. A no-op if
        /// it was never parked (the tray's Open Settings just refocuses).
        fn unpark(&mut self, ctx: &egui::Context) {
            let Some(p) = self.parked.take() else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                return;
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(p.size));
            if let Some(pos) = p.pos {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            // Mirror of `park`: a wizard still mid-training had its tap ended on
            // park so recognition could run in the tray. Re-open it now so the
            // user can resume drawing the current symbol. Accepted samples are
            // already persisted per-Accept, so nothing trained is lost; only
            // the current symbol's in-progress (unaccepted) stroke, if any, is
            // dropped -- the same as pressing Redo. Runs only on a real unpark
            // (we took `parked`); the early no-op-refocus path above never
            // ended a tap, so it never needs to re-open one.
            if self.wizard_tap_open() {
                self.record_pane.begin(&self.tx);
            }
        }

        /// End any in-progress Characters recording session: closes
        /// `record_pane`'s tap (`RuntimeMsg::SetTap(None)`) and clears
        /// `recording`. A no-op if no session is open. Called whenever the
        /// record modal could otherwise be silently abandoned still
        /// holding the tap open -- leaving the runtime force-bypassed
        /// (Handwriting/Game mode both dead) with no UI left visibly
        /// explaining why. See callers in `update` (page switch, window
        /// close).
        fn end_recording(&mut self) {
            if self.recording.is_some() {
                self.record_pane.end(&self.tx);
                self.recording = None;
            }
        }

        /// Whether a guided wizard is active (and thus holding the trackpad tap
        /// open -- the tap is opened at launch and held for the wizard's whole
        /// lifetime, so this is simply `wizard.is_some()`). The pivot for the
        /// park/unpark tap lifecycle below: on park the tap is ended so
        /// recognition isn't left dead in the tray; on unpark it's re-opened.
        fn wizard_tap_open(&self) -> bool {
            self.wizard.as_ref().map(|w| w.is_training()).unwrap_or(false)
        }

        /// At most one tray command per frame: mode/pause toggles go
        /// straight to the runtime, `OpenSettings` shows+focuses this
        /// window, and `Quit` tears down the runtime and ends the process
        /// (see `quit`). The window's own close button normally only hides
        /// to tray (see `update`) — unless there is no tray to reopen it
        /// from, in which case closing the window quits too.
        fn poll_tray(&mut self, ctx: &egui::Context) {
            let Some(tray) = &self.tray else { return };
            let Some(cmd) = tray.poll() else { return };
            match cmd {
                TrayCmd::OpenSettings => self.unpark(ctx),
                TrayCmd::ToggleHandwriting => {
                    let _ = self.tx.send(RuntimeMsg::ToggleHandwriting);
                }
                TrayCmd::ToggleGame => {
                    let _ = self.tx.send(RuntimeMsg::ToggleGame);
                }
                TrayCmd::TogglePause => {
                    // Poisoned lock -> assume "not paused", so the toggle
                    // sends SetPaused(true): a guess, but pausing capture
                    // on error is the safer of the two possible wrong ones.
                    let paused = self.shared.lock().map(|s| s.paused).unwrap_or(false);
                    let _ = self.tx.send(RuntimeMsg::SetPaused(!paused));
                }
                TrayCmd::Quit => self.quit(),
            }
        }

        /// Render (or fade out) the overlay. It is a separate always-on-top
        /// viewport rather than part of this window, so it must be drawn
        /// every frame whichever page is showing -- and while the window is
        /// parked to tray, which is when it matters most. One short lock
        /// copies out just what `overlay::show` needs; the lock is released
        /// before `overlay::show` is called, so it is never held across
        /// `show_viewport_immediate`'s nested event pump (see `overlay.rs`).
        fn draw_overlay(&mut self, ctx: &egui::Context) {
            let snap = self
                .shared
                .lock()
                .map(|s| overlay::Snapshot {
                    state: s.state,
                    last_glyph: s.last_glyph.clone(),
                    game_keys: s.game_keys.clone(),
                })
                .unwrap_or_default();
            overlay::show(ctx, &self.config.overlay, &snap, &mut self.overlay_held);
        }

        /// Ask the runtime to tear down (release hooks/keys), give it a
        /// moment, then end the process outright. The only two callers:
        /// the tray's Quit menu item, and a window close-request when
        /// there's no tray left to reopen the window from (see `update`).
        fn quit(&self) -> ! {
            let _ = self.tx.send(RuntimeMsg::Quit);
            std::thread::sleep(Duration::from_millis(100));
            std::process::exit(0);
        }
    }

    impl eframe::App for ProductApp {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            self.poll_tray(ctx);

            // Close button hides to tray -- UNLESS there is no tray (e.g.
            // Tray::new() failed at startup), in which case hiding would stop
            // the app rendering while leaving no way to ever bring the
            // window back: with no tray, closing the window quits instead.
            // Either way, a still-open recording session must not survive
            // the window going away: see `end_recording`.
            if ctx.input(|i| i.viewport().close_requested()) {
                self.end_recording();
                if self.tray.is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.park(ctx);
                } else {
                    self.quit();
                }
            }

            // While parked the window is 1x1 off-screen, so there is nothing
            // worth laying out -- but the overlay and the tray still need
            // their frames, so this returns *after* those, not before.
            // Focus arriving while parked means the user picked the window
            // out of the taskbar or Alt-Tab, which is the same intent as the
            // tray's Open Settings.
            if let Some(p) = &mut self.parked {
                let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
                if !focused {
                    p.was_unfocused = true;
                }
                let reopen = focused && p.was_unfocused && p.at.elapsed() > PARK_SETTLE;
                if reopen {
                    self.unpark(ctx);
                } else {
                    self.draw_overlay(ctx);
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
            }

            // Guided training wizard takeover: a full-window amber screen shown
            // instead of the normal rail/topbar shell while active. This is
            // also the first-run entry point since D-Task 2 (there is no more
            // canonical style-pick onboarding screen to render first -- see
            // `ProductApp::new`, which constructs `wizard: Some(..)` directly
            // on a first run). It drives `record_pane` (begin/poll/end) the
            // same way the Characters record modal does; each accepted batch
            // persists immediately via `store::save` + `TemplatesChanged`
            // inside `wizard::show`. The overlay + a standing repaint still
            // run so the tray stays alive and pause segmentation keeps
            // polling.
            if self.wizard.is_some() {
                let clash_margin = self.config.recognition.clash_margin;
                let mut outcome = None;
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().fill(paint::WINDOW_BG))
                    .show(ctx, |ui| {
                        outcome = wizard::show(
                            ui,
                            wizard::Params {
                                tx: &self.tx,
                                samples: &mut self.samples,
                                pane: &mut self.record_pane,
                                state: self.wizard.as_mut().unwrap(),
                                shared: &self.shared,
                                clash_margin,
                            },
                        );
                    });
                if outcome.is_some() {
                    // Finish or Quit: close the record tap and return to the
                    // shell. On the first-run path (`from_onboarding`), this
                    // is also the moment `onboarded` is committed -- EITHER
                    // outcome dismisses onboarding for good, same contract
                    // the old style-pick screen had -- and we land on
                    // Characters so the freshly-trained symbols are visible;
                    // a later Settings-launched run just returns to wherever
                    // the user was.
                    let from_onboarding = self.wizard.as_ref().map(|w| w.from_onboarding).unwrap_or(false);
                    self.record_pane.end(&self.tx);
                    self.wizard = None;
                    if from_onboarding {
                        self.finish_onboarding();
                        self.page = Page::Characters;
                    }
                }
                self.draw_overlay(ctx);
                // Continuous repaint while capturing, so pause segmentation
                // keeps polling every frame (same rhythm as the record modal).
                ctx.request_repaint();
                return;
            }

            let page_before = self.page;
            let active_idx = RAIL_PAGES.iter().position(|&p| p == self.page).unwrap_or(0);
            // One short lock: whether a mode is live (drives the topbar chip)
            // plus this frame's contacts, copied out to feed the Dashboard
            // hero's live trace. Poisoned lock -> assume Passthrough (idle) and
            // no contacts, the same fail-safe direction `poll_tray`'s pause
            // read uses.
            #[allow(clippy::type_complexity)]
            let (state, contacts, last_glyph, top_score): (_, Vec<(u8, f32, f32)>, Option<(String, Instant)>, Option<f32>) = self
                .shared
                .lock()
                .map(|s| (s.state, s.contacts.clone(), s.last_glyph.clone(), s.last_candidates.first().map(|c| c.score)))
                .unwrap_or((crate::mode::State::Passthrough, Vec::new(), None, None));
            let live = state != crate::mode::State::Passthrough;
            // Append to the recent-recognitions feed when `last_glyph` is a
            // *new* one (its instant changed) rather than the same result still
            // sitting in `Shared` from the previous frame.
            if let Some((glyph, at)) = last_glyph {
                if self.last_glyph_at != Some(at) {
                    self.last_glyph_at = Some(at);
                    self.recent.push((glyph, top_score.unwrap_or(0.0)));
                    if self.recent.len() > RECENT_MAX {
                        self.recent.remove(0);
                    }
                }
            }
            let mode_label = match state {
                crate::mode::State::Passthrough => "IDLE",
                crate::mode::State::Handwriting => "HANDWRITING",
                crate::mode::State::Game => "GAME",
            };
            // Accumulate the real finger path for the hero panel: a fresh
            // stroke (finger just went down after being up) clears the previous
            // trace; while down, append the primary contact; on lift, freeze
            // the trace so the panel keeps showing exactly what was just drawn
            // instead of reverting to anything synthetic.
            if let Some(&(_, x, y)) = contacts.first() {
                if !self.hero_drawing {
                    self.hero_trace.clear();
                }
                self.hero_drawing = true;
                if self.hero_trace.last() != Some(&(x, y)) {
                    self.hero_trace.push((x, y));
                    if self.hero_trace.len() > HERO_TRACE_MAX {
                        let excess = self.hero_trace.len() - HERO_TRACE_MAX;
                        self.hero_trace.drain(0..excess);
                    }
                }
            } else {
                self.hero_drawing = false;
            }

            // Saved-profile listing for the Settings Profiles card. Read from
            // disk only while actually on that page (a tiny RON dir scan, in
            // the same "cheap enough to redo per frame" spirit as the config
            // save-on-every-tick); an empty list otherwise so no other page
            // pays for it. Any destructive op the card raises comes back as a
            // `SettingsAction` and is carried out AFTER the panel closes, where
            // `&mut self` is free of the panel closure's borrows.
            let profiles_list = if self.page == Page::Settings { profiles::list() } else { Vec::new() };
            let mut settings_action: Option<SettingsAction> = None;
            let mut characters_action: Option<characters::CharactersAction> = None;

            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(paint::WINDOW_BG))
                .show(ctx, |ui| {
                    let (content_rect, clicked) = draw_shell(ui, active_idx, mode_label, live);
                    if let Some(i) = clicked {
                        self.page = RAIL_PAGES[i];
                    }
                    // Navigating away from Characters while its record modal
                    // is open would otherwise leak the tap: `characters::show`
                    // (the only thing that ever calls `RecordPane::end`)
                    // simply stops being called once `self.page` is no longer
                    // `Characters`, so this is the one place left to close it
                    // out.
                    if page_before == Page::Characters && self.page != Page::Characters {
                        self.end_recording();
                    }

                    let mut content_ui = ui.child_ui(content_rect, egui::Layout::top_down(egui::Align::Min), None);
                    match self.page {
                        Page::Dashboard => dashboard::show(
                            &mut content_ui,
                            dashboard::Params {
                                shared: &self.shared,
                                tx: &self.tx,
                                samples: &self.samples,
                                trace: &self.hero_trace,
                                drawing: self.hero_drawing,
                                recent: &self.recent,
                            },
                        ),
                        Page::Characters => {
                            characters_action = characters::show(
                                &mut content_ui,
                                characters::Params {
                                    tx: &self.tx,
                                    samples: &mut self.samples,
                                    pane: &mut self.record_pane,
                                    recording: &mut self.recording,
                                    clash_margin: self.config.recognition.clash_margin,
                                    consistency_threshold: self.config.recognition.consistency_threshold,
                                },
                            );
                        }
                        Page::Gestures => gestures::show(
                            &mut content_ui,
                            gestures::Params { config: &mut self.config, tx: &self.tx },
                        ),
                        Page::GameMode => gamemode::show(
                            &mut content_ui,
                            gamemode::Params { config: &mut self.config, tx: &self.tx, shared: &self.shared },
                        ),
                        Page::Settings => {
                            settings_action = settings::show(
                                &mut content_ui,
                                settings::Params {
                                    config: &mut self.config,
                                    tx: &self.tx,
                                    shared: &self.shared,
                                    profiles: &profiles_list,
                                },
                            );
                        }
                    }
                });

            // Carry out whatever the Profiles card asked for, now that the
            // panel closure's borrows of `self` are released. Every
            // template-replacing path autosaves first via `switch_templates`.
            if let Some(action) = settings_action {
                match action {
                    SettingsAction::SaveProfile(name) => {
                        if let Err(e) = profiles::save(&name, &self.samples, &self.config.recognition) {
                            crate::logging::log(&format!("profiles: save '{name}' failed: {e}"));
                        }
                    }
                    SettingsAction::LoadProfile(id) => {
                        // Load first (a corrupt/missing profile is a no-op that
                        // never touches live state), then switch. `switch_templates`
                        // autosaves the OUTGOING templates + the still-current
                        // recognition; only after it returns do we apply the
                        // profile's recognition, so the autosave captures the true
                        // pre-load setup, not a half-applied one.
                        if let Some(profile) = profiles::load(&id) {
                            self.switch_templates(profile.templates);
                            self.config.recognition = profile.recognition;
                            super::save_and_notify(&self.config, &self.tx);
                        }
                    }
                    SettingsAction::DeleteProfile(id) => {
                        if let Err(e) = profiles::delete(&id) {
                            crate::logging::log(&format!("profiles: delete '{id}' failed: {e}"));
                        }
                    }
                    SettingsAction::RunWizard => self.launch_wizard(),
                    SettingsAction::Quit => self.quit(),
                }
            }

            // The Characters "top up under-sampled" button, handled here (like
            // the Settings actions) now that the panel closure's borrows of
            // `self` are released. Launches the fluid wizard over just the
            // under-sampled labels; the button is only offered when at least
            // one exists, so `labels` is non-empty.
            if let Some(characters::CharactersAction::TopUpUnderSampled(labels)) = characters_action {
                self.launch_wizard_for(labels);
            }

            self.draw_overlay(ctx);

            // eframe only calls `update` when the window repaints, so
            // without a standing repaint request the app would tick only on
            // input. The overlay's fade and the tray menu both need frames
            // regardless of whether anyone is touching this window.
            //
            // While a finger is on the pad, tick as fast as the compositor
            // allows instead of at 10Hz, so the Dashboard hero trace samples
            // the moving contact finely and draws a smooth path rather than a
            // coarse ~10-points-per-second polyline.
            if self.hero_drawing {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    /// Launch the product window. Blocks until the process exits (via the
    /// tray's Quit inside `poll_tray`, or the OS ending the process).
    pub fn run_app(shared: Arc<Mutex<Shared>>, tx: Sender<RuntimeMsg>) -> eframe::Result<()> {
        // Real taskbar/titlebar icon (Task 12), replacing eframe's default
        // "e". A decode failure (corrupt/missing `assets/icon.png`) is
        // logged and falls back to no custom icon rather than panicking at
        // startup -- `super::load_icon`'s unit test is what's meant to catch
        // that case long before it ever reaches a user.
        // Default opens a touch above the minimum so there's initial bottom
        // margin; the min floor (960x844) is the size at which the Dashboard's
        // full content -- hero + instrument column, the RECENT feed, and the
        // bottom gesture-hint bar -- all fit without being clipped below the
        // fold (shrinking under it was cutting RECENT/the hint bar off).
        // No taskbar button: this is a tray-resident input method, so the
        // window living in the taskbar (with a "running" indicator that
        // persists after the X hides it to tray) read as "still open, where'd
        // it go?". With the taskbar entry gone, closing the window leaves only
        // the system-tray icon -- the intended "minimized to tray" state --
        // and the tray icon (double-click / Open Settings) is the way back
        // (see `poll_tray` -> `unpark`); Quit lives in the tray menu and in
        // Settings > About.
        let mut viewport = egui::ViewportBuilder::default()
            .with_inner_size(egui::vec2(1000.0, 864.0))
            .with_min_inner_size(egui::vec2(960.0, 844.0))
            .with_taskbar(false);
        match super::load_icon() {
            Ok(icon) => viewport = viewport.with_icon(icon),
            Err(e) => crate::logging::log(&format!("icon: failed to decode assets/icon.png: {e} (using default icon)")),
        }
        let options = eframe::NativeOptions { viewport, ..Default::default() };
        eframe::run_native(
            "Trackpad Handwriting",
            options,
            Box::new(move |cc| {
                // Applied once here (not per-frame, not inside
                // `ProductApp::new`) so the very first frame is already
                // themed, and `ProductApp` doesn't need an `egui::Context`
                // field of its own just for this one setup call.
                theme::apply(&cc.egui_ctx);
                Ok(Box::new(ProductApp::new(shared, tx)))
            }),
        )
    }

    /// One-time setup for `examples/ui_probe.rs`: applies the exact same
    /// font/palette path `run_app`'s creation closure does, so the
    /// screenshot harness never carries its own drifting copy of the theme.
    pub fn preview_setup(ctx: &egui::Context) {
        theme::apply(ctx);
    }

    /// Which page/overlay the screenshot harness should render.
    #[derive(Clone, Copy)]
    pub enum PreviewScene {
        Dashboard,
        Characters,
        /// Characters with a pre-loaded pending gesture + similarity advisory
        /// in its record modal (Task 10) -- screenshot-only, see
        /// `characters::RecordingSession::preview_with_advisory`.
        CharactersAdvisory,
        Gestures,
        GameMode,
        Settings,
        Overlay,
        Wizard,
    }

    /// Maps a scene to its rail slot index (`Dashboard` 0 .. `Settings` 4);
    /// `Overlay` has no rail slot of its own, so it just points at 0.
    fn scene_index(scene: PreviewScene) -> usize {
        match scene {
            PreviewScene::Dashboard => 0,
            PreviewScene::Characters | PreviewScene::CharactersAdvisory => 1,
            PreviewScene::Gestures => 2,
            PreviewScene::GameMode => 3,
            PreviewScene::Settings => 4,
            PreviewScene::Overlay => 0,
            // A full-window takeover with no rail slot of its own.
            PreviewScene::Wizard => 0,
        }
    }

    /// Densify a polyline through a centripetal-ish Catmull-Rom spline,
    /// `per_seg` samples per input segment. Screenshot-harness only: it turns
    /// the low-segment-count vector letterforms in `paint::letter_paths` into
    /// the many closely-spaced points a real captured stroke has, so the
    /// Dashboard preview's hero trace reads as ink rather than as a polygon.
    /// Endpoints are duplicated for the first/last control points, so the
    /// curve starts and ends exactly on the original path.
    fn smooth_trace(pts: &[egui::Pos2], per_seg: usize) -> Vec<(f32, f32)> {
        if pts.len() < 3 || per_seg == 0 {
            return pts.iter().map(|p| (p.x, p.y)).collect();
        }
        let n = pts.len();
        let mut out = Vec::with_capacity(n * per_seg + 1);
        for i in 0..n - 1 {
            let p0 = pts[i.saturating_sub(1)];
            let (p1, p2) = (pts[i], pts[i + 1]);
            let p3 = pts[(i + 2).min(n - 1)];
            for s in 0..per_seg {
                let t = s as f32 / per_seg as f32;
                let (t2, t3) = (t * t, t * t * t);
                let cr = |a: f32, b: f32, c: f32, d: f32| {
                    0.5 * ((2.0 * b) + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3)
                };
                out.push((cr(p0.x, p1.x, p2.x, p3.x), cr(p0.y, p1.y, p2.y, p3.y)));
            }
        }
        out.push((pts[n - 1].x, pts[n - 1].y));
        out
    }

    /// Render one page (or the overlay) with representative sample data, for
    /// the `ui_probe` screenshot example. NOT used by the running app -- it
    /// exists so each migrated page produces a reviewable PNG without a live
    /// trackpad. Builds its own throwaway `Shared`/`Config`/`samples`/
    /// `RecordPane` rather than touching any real `ProductApp`, so it never
    /// reads or writes the user's actual config/templates on disk.
    pub fn preview_scene(ctx: &egui::Context, scene: PreviewScene) {
        use crate::mode::State;

        if let PreviewScene::Overlay = scene {
            // The overlay is its own always-on-top viewport in the real
            // app, with none of `draw_shell`'s rail/topbar chrome (see
            // `overlay::show`) -- so its preview skips `draw_shell` too and
            // renders `overlay::preview` straight onto a plain near-black
            // background, matching the approved `scene_overlay` two-badge
            // design comp (since-retired `peripheral_mock.rs`).
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(egui::Color32::from_rgb(0x05, 0x06, 0x07)))
                .show(ctx, |ui| overlay::preview(ui));
            return;
        }

        // The wizard is a chromeless full-window takeover (also the first-run
        // entry point since D-Task 2 -- there is no more onboarding screen). Its preview
        // renders the clean training screen at the first symbol ("a", captured
        // 0 / 3) with a throwaway pane/samples/tx/shared, so the layout gets a
        // reviewable comp without a live trackpad. State is rebuilt each frame
        // (so `last_contact_at` never elapses) -- fine for a static screenshot.
        if let PreviewScene::Wizard = scene {
            let mut state = wizard::WizardState::preview_training();
            let mut pane = RecordPane::new();
            let mut samples = sample_templates();
            let (tx, _rx) = std::sync::mpsc::channel();
            // Present a healthy device: `Shared::default()` is `Missing`,
            // which would put the wizard's missing-driver warning into every
            // screenshot of an otherwise-normal training screen.
            let shared = {
                let mut s = Shared::default();
                s.device = crate::capture::DeviceStatus::AppleTrackpad;
                Arc::new(Mutex::new(s))
            };
            let recognition = Config::default().recognition;
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(paint::WINDOW_BG))
                .show(ctx, |ui| {
                    let _ = wizard::show(
                        ui,
                        wizard::Params {
                            tx: &tx,
                            samples: &mut samples,
                            pane: &mut pane,
                            state: &mut state,
                            shared: &shared,
                            clash_margin: recognition.clash_margin,
                        },
                    );
                });
            return;
        }

        let mut shared = Shared::default();
        shared.state = State::Handwriting;
        shared.device = crate::capture::DeviceStatus::AppleTrackpad;
        shared.contacts = vec![(0, 0.41, 0.88)];
        shared.game_keys = [0x57u16].into_iter().collect(); // W held
        shared.pad = Some((1391, 1000)); // ~Magic Trackpad 2 aspect (160 x 114.9mm)
        let shared = Arc::new(Mutex::new(shared));
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut config = Config::default();
        let mut samples = sample_templates();
        let mut pane = RecordPane::new();
        // `CharactersAdvisory` pre-loads a captured "o"-shaped pending gesture
        // under label "a" (against the `sample_templates` set, which trains
        // "a" as a distinct straight-ish shape) so the record modal's amber
        // advisory note is visible without a live trackpad draw -- computed
        // via the real `similarity` fns so the screenshot reflects actual
        // logic, not a hand-typed string.
        let mut recording: Option<characters::RecordingSession> =
            if matches!(scene, PreviewScene::CharactersAdvisory) {
                let o_like = Gesture {
                    strokes: paint::letter_paths('o')
                        .into_iter()
                        .map(|path| Stroke { points: path.into_iter().map(|p| Point { x: p.x, y: p.y }).collect() })
                        .collect(),
                };
                let advisory = crate::recognizer::similarity::advisory_text(
                    "a",
                    crate::recognizer::similarity::clash(&o_like, "a", &samples, config.recognition.clash_margin),
                    crate::recognizer::similarity::self_match(&o_like, "a", &samples, config.recognition.consistency_threshold),
                )
                .unwrap_or_else(|| "Reads as 'o', not this symbol -- may misfire.".to_string());
                Some(characters::RecordingSession::preview_with_advisory("a", Action::Text("a".into()), o_like, advisory))
            } else {
                None
            };
        // A sample hero trace so the Dashboard preview shows real-looking ink
        // instead of the honest-but-blank empty state. Deliberately a letter
        // whose `letter_paths` form is ONE continuous stroke ('e'): the live
        // trace accumulates a single stroke at a time, so flattening a
        // multi-stroke letter (an 'a' bowl + stem) would draw a connecting
        // line the user never made and read as a low-poly vector glyph rather
        // than ink. Densified through a Catmull-Rom pass because real captured
        // ink is many closely-spaced samples, not a 20-segment polygon.
        let hero_trace: Vec<(f32, f32)> = smooth_trace(&paint::letter_paths('e')[0], 8);
        // Newest-first in the feed, so the leading chip is the same letter the
        // hero trace shows.
        let sample_recent: Vec<(String, f32)> =
            vec![("b".into(), 0.79), ("?".into(), 0.58), ("c".into(), 0.91), ("a".into(), 0.86), ("e".into(), 0.93)];
        // Synthetic saved-profile entries so the Settings Profiles card renders
        // a populated list without ever reading the real `%APPDATA%` profiles
        // dir (sample data only; never persisted, never loaded).
        let sample_profiles: Vec<crate::profiles::ProfileMeta> = vec![
            crate::profiles::ProfileMeta { id: "block-print".into(), display_name: "Block Print".into() },
            crate::profiles::ProfileMeta { id: "my-cursive-v2".into(), display_name: "My Cursive v2".into() },
        ];

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(paint::WINDOW_BG))
            .show(ctx, |ui| {
                // Same shell helper `ProductApp::update` uses, so the
                // harness's rail/topbar/inset geometry can never drift from
                // the real app's.
                let (content_rect, _clicked) = draw_shell(ui, scene_index(scene), "HANDWRITING", true);
                let mut content_ui = ui.child_ui(content_rect, egui::Layout::top_down(egui::Align::Min), None);
                let ui = &mut content_ui;
                match scene {
                    PreviewScene::Dashboard => dashboard::show(
                        ui,
                        dashboard::Params { shared: &shared, tx: &tx, samples: &samples, trace: &hero_trace, drawing: false, recent: &sample_recent },
                    ),
                    PreviewScene::Characters | PreviewScene::CharactersAdvisory => {
                        // The returned action is a no-op in the static
                        // screenshot harness (no `ProductApp` to launch a
                        // wizard).
                        let _ = characters::show(
                        ui,
                        characters::Params {
                            tx: &tx,
                            samples: &mut samples,
                            pane: &mut pane,
                            recording: &mut recording,
                            clash_margin: config.recognition.clash_margin,
                            consistency_threshold: config.recognition.consistency_threshold,
                        },
                        );
                    }
                    PreviewScene::Gestures => {
                        gestures::show(ui, gestures::Params { config: &mut config, tx: &tx })
                    }
                    PreviewScene::GameMode => gamemode::show(
                        ui,
                        gamemode::Params { config: &mut config, tx: &tx, shared: &shared },
                    ),
                    PreviewScene::Settings => {
                        // The returned `SettingsAction` is a no-op in the static
                        // screenshot harness (no live template set to switch).
                        let _ = settings::show(
                            ui,
                            settings::Params { config: &mut config, tx: &tx, shared: &shared, profiles: &sample_profiles },
                        );
                    }
                    // Handled by the early returns above -- unreachable here,
                    // but the match must stay exhaustive over `PreviewScene`.
                    PreviewScene::Overlay | PreviewScene::Wizard => {
                        unreachable!("full-window scenes are handled before draw_shell")
                    }
                }
            });
    }

    /// A few labels with hand-plausible strokes -- traced directly off
    /// `paint::letter_paths` (already defined in the same 0..1 unit square a
    /// recorded `Gesture` uses) -- so the Characters preview has real ink
    /// instead of an empty grid. Each sub-path `letter_paths` returns for a
    /// glyph becomes its own `Stroke` (e.g. "b"'s stem and bowl), matching
    /// how a real multi-stroke recording is represented.
    fn sample_templates() -> Vec<TemplateSample> {
        ['a', 'b', 'c', 'd']
            .into_iter()
            .map(|ch| {
                let strokes = super::paint::letter_paths(ch)
                    .into_iter()
                    .map(|path| Stroke { points: path.into_iter().map(|p| Point { x: p.x, y: p.y }).collect() })
                    .collect();
                TemplateSample {
                    label: ch.to_string(),
                    action: Action::Text(ch.to_string()),
                    gesture: Gesture { strokes },
                    source: store::SampleSource::User,
                }
            })
            .collect()
    }
}

#[cfg(windows)]
pub use product::{preview_scene, preview_setup, run_app, Page, PreviewScene, ProductApp};
