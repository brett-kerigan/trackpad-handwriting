//! The Settings page: app-wide knobs that don't belong to a specific
//! gesture or Game Mode -- Windows startup, the click-through overlay, and
//! recognition thresholds -- plus an About card. Recognition's sliders sit
//! next to a live readout of `shared.last_candidates` specifically so
//! `reject_p`/`margin_p` can be tuned by watching real scores go by rather
//! than guessing at numbers in the abstract.
//!
//! Hybrid rendering, the same technique `gamemode.rs`/`gestures.rs`
//! established: chamfered amber chrome (`paint::card_title`) painted onto a
//! pre-allocated rect, with real egui built-ins (checkbox/combo/slider) laid
//! out on top via a clipped `child_ui_with_id_source`. The float sliders
//! (overlay scale/opacity, recognition reject/margin/direction weight) use
//! `paint::chamfer_slider`; the two integer sliders (`pause_ms`,
//! `multi_stroke_pause_ms`) stay restyled built-in `egui::Slider`s since
//! `chamfer_slider` is f32-only -- the same hybrid exception `gamemode.rs`'s
//! `double_tap_ms` slider makes.

use super::paint;
use crate::autostart;
use crate::config::{Config, Corner};
use crate::runtime::{RuntimeMsg, Shared};
use eframe::egui;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Borrowed inputs `show` needs. `shared` is read-only (the Recognition
/// card's live score readout); every other card mutates `config` in place
/// before routing through `super::save_and_notify`. `profiles` is the current
/// saved-profile listing, supplied by the caller (the running app reads it
/// from `%APPDATA%`; the screenshot harness injects synthetic entries) so this
/// page never touches the real profiles directory itself.
pub struct Params<'a> {
    pub config: &'a mut Config,
    pub tx: &'a Sender<RuntimeMsg>,
    pub shared: &'a Arc<Mutex<Shared>>,
    pub profiles: &'a [crate::profiles::ProfileMeta],
}

/// A destructive/navigational request the Profiles card raises for
/// `ProductApp` (in `ui/mod.rs`) to carry out -- the card itself only reads
/// `samples`/profiles and never mutates the live template set or launches the
/// wizard, so all the autosave-before-switch ordering lives in one place. The
/// recognition/overlay/startup cards still mutate `config` in place and save
/// inline (they don't produce an action); only these cross-subsystem ops flow
/// out. `None` on frames where nothing was committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    /// Snapshot the current templates + recognition under this display name.
    SaveProfile(String),
    /// Replace live templates + recognition with this profile (id), autosaving
    /// the outgoing setup first.
    LoadProfile(String),
    /// Delete this profile (id). Never the reserved `__autosave` -- that id is
    /// filtered out of the list this card renders.
    DeleteProfile(String),
    /// Launch the guided training wizard from Settings (not first-run).
    RunWizard,
    /// Fully exit the app (the window's X only hides to the tray, so this is
    /// the discoverable in-window way to actually quit).
    Quit,
}

pub fn show(ui: &mut egui::Ui, params: Params) -> Option<SettingsAction> {
    let Params { config, tx, shared, profiles } = params;

    // Two columns rather than one full-width stack (which left the right half
    // of a wide window empty): Startup/Overlay/About stack down the left, the
    // tall Recognition card fills the right -- and its live score readout sits
    // *beside* the sliders it exists to tune, not scrolled off below them.
    let full = ui.max_rect();
    let x0 = full.left();
    let x1 = full.right() - 32.0;
    let y0 = full.top() + 8.0;
    let col_gap = 20.0;
    let col_w = ((x1 - x0) - col_gap).max(280.0) / 2.0;
    let lx = x0;
    let rx = x0 + col_w + col_gap;

    let r_startup = egui::Rect::from_min_size(egui::pos2(lx, y0), egui::vec2(col_w, STARTUP_CARD_H));
    let r_overlay = egui::Rect::from_min_size(egui::pos2(lx, r_startup.bottom() + CARD_GAP), egui::vec2(col_w, OVERLAY_CARD_H));
    let r_about = egui::Rect::from_min_size(egui::pos2(lx, r_overlay.bottom() + CARD_GAP), egui::vec2(col_w, ABOUT_CARD_H));
    // Right column stacks Recognition (fixed height, tall enough for its
    // sliders + live score readout) over Profiles, which fills the rest so the
    // two columns bottom-align and read as a balanced pair.
    let r_recog = egui::Rect::from_min_size(egui::pos2(rx, y0), egui::vec2(col_w, RECOGNITION_CARD_H));
    let profiles_top = r_recog.bottom() + CARD_GAP;
    let r_profiles = egui::Rect::from_min_size(egui::pos2(rx, profiles_top), egui::vec2(col_w, (r_about.bottom() - profiles_top).max(120.0)));

    startup_card(ui, r_startup, config, tx);
    overlay_card(ui, r_overlay, config, tx);
    let about_action = about_card(ui, r_about);
    recognition_card(ui, r_recog, config, tx, shared);
    let profiles_action = profiles_card(ui, r_profiles, profiles);
    // Quit (About) wins if two commit in one frame -- it's terminal anyway.
    about_action.or(profiles_action)
}

const CARD_GAP: f32 = 16.0;
const STARTUP_CARD_H: f32 = 100.0;
const OVERLAY_CARD_H: f32 = 210.0;
// The two columns bottom-align by construction (Profiles fills whatever the
// right column has left below Recognition). `RECOGNITION_CARD_H` covers the
// five sliders plus a one-line plain-language caption under each -- the
// captions are what a stranger needs to tune anything here; Profiles absorbs
// the growth.
const ABOUT_CARD_H: f32 = 278.0;
const RECOGNITION_CARD_H: f32 = 404.0;

fn autostart_error_id() -> egui::Id {
    egui::Id::new("settings_autostart_error")
}

/// Startup card: unlike every other widget on this page, the autostart
/// checkbox can't just mutate `config` and move on -- `autostart::set_enabled`
/// touches the real registry and can fail (permissions, a locked key, ...).
/// Only a successful registry write is mirrored into `config.autostart` and
/// saved; on failure the checkbox is left alone (it always redraws from
/// `config.autostart`, so simply not writing to it *is* the revert) and the
/// error is stashed in egui's per-id temp storage so it stays visible for as
/// long as it's still the most recent attempt, not just the one frame the
/// error occurred on.
fn startup_card(ui: &mut egui::Ui, rect: egui::Rect, config: &mut Config, tx: &Sender<RuntimeMsg>) {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Startup");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "settings_startup_inner", None);
    inner_ui.set_clip_rect(rect);

    let mut checked = config.autostart;
    if inner_ui.checkbox(&mut checked, "Start automatically when Windows starts").changed() {
        match autostart::set_enabled(checked) {
            Ok(()) => {
                config.autostart = checked;
                inner_ui.data_mut(|d| d.remove::<String>(autostart_error_id()));
                super::save_and_notify(config, tx);
            }
            Err(e) => inner_ui.data_mut(|d| d.insert_temp(autostart_error_id(), e)),
        }
    }
    let error: Option<String> = inner_ui.data_mut(|d| d.get_temp(autostart_error_id()));
    if let Some(e) = error {
        inner_ui.colored_label(paint::WARNING, format!("Couldn't change the startup setting: {e}"));
    }
}

const CORNERS: [Corner; 4] =
    [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

fn corner_label(c: Corner) -> &'static str {
    match c {
        Corner::TopLeft => "Top-left",
        Corner::TopRight => "Top-right",
        Corner::BottomLeft => "Bottom-left",
        Corner::BottomRight => "Bottom-right",
    }
}

fn overlay_card(ui: &mut egui::Ui, rect: egui::Rect, config: &mut Config, tx: &Sender<RuntimeMsg>) {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Overlay");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "settings_overlay_inner", None);
    inner_ui.set_clip_rect(rect);

    let mut changed = false;
    changed |= inner_ui
        .checkbox(&mut config.overlay.enabled, "Show the on-screen mode overlay")
        .changed();

    // `ComboBox` doesn't hand back a plain `changed()` the way
    // sliders/checkboxes do, so a before/after snapshot stands in --
    // simpler here than threading a `&mut bool` into the `show_ui`
    // closure the way `widgets::vk_combo` does, since there's only one
    // call site for this particular combo.
    let corner_before = config.overlay.corner;
    inner_ui.horizontal(|ui| {
        ui.label("Corner:");
        egui::ComboBox::from_id_source("settings_overlay_corner")
            .selected_text(corner_label(config.overlay.corner))
            .show_ui(ui, |ui| {
                for c in CORNERS {
                    ui.selectable_value(&mut config.overlay.corner, c, corner_label(c));
                }
            });
    });
    changed |= config.overlay.corner != corner_before;

    // 14px clearance: `chamfer_slider` paints its micro-label 2px above its
    // own allocated rect, so it needs a little more breathing room from the
    // widget above it than default item spacing gives (same reasoning as
    // gamemode's `tuning_card`).
    inner_ui.add_space(14.0);
    changed |= paint::chamfer_slider(&mut inner_ui, "settings_overlay_scale", &mut config.overlay.scale, 0.75..=1.5, "Scale");
    inner_ui.add_space(14.0);
    changed |= paint::chamfer_slider(&mut inner_ui, "settings_overlay_opacity", &mut config.overlay.opacity, 0.3..=1.0, "Opacity");

    if changed {
        super::save_and_notify(config, tx);
    }
}

fn recognition_card(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    config: &mut Config,
    tx: &Sender<RuntimeMsg>,
    shared: &Arc<Mutex<Shared>>,
) {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Recognition");

    // Split the card body into two sub-columns: the tuning sliders on the
    // left, the live score readout on the right -- observe-and-adjust
    // side-by-side, instead of the scores scrolling off below the sliders they
    // exist to tune. 52px top clearance (not 40) because `chamfer_slider`
    // paints its micro-label above its own rect (same as gamemode's tuning).
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 52.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let split_gap = 20.0;
    let sliders_w = ((inner.width() - split_gap) * 0.62).max(180.0);
    let sliders_rect = egui::Rect::from_min_size(inner.min, egui::vec2(sliders_w, inner.height()));
    let scores_rect = egui::Rect::from_min_max(egui::pos2(inner.left() + sliders_w + split_gap, inner.top()), inner.max);

    let mut inner_ui = ui.child_ui_with_id_source(sliders_rect, egui::Layout::top_down(egui::Align::Min), "settings_recognition_sliders", None);
    inner_ui.set_clip_rect(rect);

    // One muted caption line under a slider -- the plain-language explainer
    // pattern the DIRECTION slider established, now applied to every
    // recognition control (none of these names are guessable on their own).
    let caption = |ui: &mut egui::Ui, text: &str| {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(text).size(10.0).color(paint::TEXT_MUTED));
    };

    let mut changed = false;
    changed |= paint::chamfer_slider(&mut inner_ui, "settings_reject_p", &mut config.recognition.reject_p, 0.0..=1.0, "Reject threshold");
    caption(&mut inner_ui, "Scores below this are rejected as ? instead of typed");
    inner_ui.add_space(10.0);
    changed |= paint::chamfer_slider(&mut inner_ui, "settings_margin_p", &mut config.recognition.margin_p, 0.0..=0.5, "Margin threshold");
    caption(&mut inner_ui, "If the top two symbols score this close, reject rather than guess");

    inner_ui.add_space(10.0);
    changed |= paint::chamfer_slider(&mut inner_ui, "settings_direction_weight", &mut config.recognition.direction_weight, 0.0..=1.0, "Direction");
    caption(&mut inner_ui, "0 = shape only \u{b7} higher = stroke order/direction matters");

    inner_ui.add_space(10.0);
    changed |= inner_ui
        .add(egui::Slider::new(&mut config.recognition.pause_ms, 50..=300).text("Letter pause (ms)"))
        .changed();
    caption(&mut inner_ui, "Pen-up gap that ends a letter and triggers recognition");
    changed |= inner_ui
        .add(
            egui::Slider::new(&mut config.recognition.multi_stroke_pause_ms, 150..=700)
                .text("Multi-stroke pause (ms)"),
        )
        .changed();
    caption(&mut inner_ui, "Extra time allowed between strokes of one letter (the dot on i)");
    if changed {
        super::save_and_notify(config, tx);
    }

    // Score readout, in the right sub-column beside the sliders.
    let mut scores_ui = ui.child_ui_with_id_source(scores_rect, egui::Layout::top_down(egui::Align::Min), "settings_recognition_scores", None);
    scores_ui.set_clip_rect(rect);
    paint::micro_label(&painter, scores_rect.min, "LAST SCORES");
    scores_ui.add_space(20.0);
    scores_ui.label(egui::RichText::new("Tune the sliders against real scores as they go by.").size(11.0).color(paint::TEXT_MUTED));
    scores_ui.add_space(8.0);
    let candidates = shared.lock().map(|s| s.last_candidates.clone()).unwrap_or_default();
    let mono = paint::fid(13.0, paint::mono());
    if candidates.is_empty() {
        scores_ui.label(egui::RichText::new("no recognitions yet").font(mono).color(paint::TEXT_MUTED));
    } else {
        for c in candidates.iter().take(6) {
            scores_ui.label(
                egui::RichText::new(format!("{:<4} {:.2}", c.label, c.score))
                    .font(mono.clone())
                    .color(paint::TEXT_PRIMARY),
            );
        }
    }
}

/// The Profiles card (design spec §E): save the current setup under a name,
/// load/delete a saved one, or launch the guided wizard. It is deliberately
/// *inert* about the live template set -- every destructive op is handed back
/// to `ProductApp` as a [`SettingsAction`] so the autosave-before-switch
/// ordering lives in exactly one place. Load and Delete each arm on the first
/// click (button reads amber CONFIRM / SURE?) and fire on the second -- the
/// same two-click guard the Characters DEL button uses -- so a mis-tap never
/// wipes a trained set. The one-line "current setup saved as 'autosave'"
/// reassurance shows while a template-replacing op is armed.
fn profiles_card(ui: &mut egui::Ui, rect: egui::Rect, profiles: &[crate::profiles::ProfileMeta]) -> Option<SettingsAction> {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "Profiles");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "settings_profiles_inner", None);
    let ui = &mut inner_ui;
    ui.set_clip_rect(rect);
    ui.spacing_mut().item_spacing.y = 6.0;

    let mut action: Option<SettingsAction> = None;

    // Two-click confirm state, and the draft name / style selection, all in
    // egui's per-id temp store so this card stays a pure per-frame `show`
    // (like the rest of the page) with no state threaded through `Params`.
    let pending_load_id = egui::Id::new("settings_pending_load");
    let pending_del_id = egui::Id::new("settings_pending_del");
    let draft_id = egui::Id::new("settings_profile_draft");

    // --- Save current as… ---
    let mut draft: String = ui.data(|d| d.get_temp(draft_id)).unwrap_or_default();
    ui.horizontal(|ui| {
        let field_w = (ui.available_width() - 74.0).max(80.0);
        ui.add_sized([field_w, 24.0], egui::TextEdit::singleline(&mut draft).hint_text("Save current as\u{2026}"));
        let can_save = !draft.trim().is_empty();
        if paint::chamfer_button_sized(ui, "settings_profile_save", "SAVE", can_save, 24.0, 9.5).clicked() && can_save {
            action = Some(SettingsAction::SaveProfile(draft.trim().to_string()));
            draft.clear();
        }
    });
    ui.data_mut(|d| d.insert_temp(draft_id, draft));

    ui.add_space(2.0);
    ui.label(egui::RichText::new("SAVED PROFILES").size(10.0).color(paint::MICRO_LABEL));

    // --- Saved profiles list ---
    // Rendered directly in the card's flow (no scroll area -- a handful of
    // named profiles is the norm, and a scroll viewport inside this bounded
    // child_ui collapses to a single row). A very long list clips at the card
    // edge, which is acceptable for this rare case.
    if profiles.is_empty() {
        ui.label(egui::RichText::new("No saved profiles yet.").size(11.0).color(paint::TEXT_MUTED));
    }
    for meta in profiles {
        let load_armed = ui.data(|d| d.get_temp::<String>(pending_load_id)).as_deref() == Some(meta.id.as_str());
        let del_armed = ui.data(|d| d.get_temp::<String>(pending_del_id)).as_deref() == Some(meta.id.as_str());
        // Right-to-left so the buttons anchor to the right edge and the
        // (possibly long) name fills the remaining left space, clipped by the
        // card rather than wrapping the row. Height is pinned to one row via
        // `allocate_ui_with_layout` -- a bare `with_layout` in this flow would
        // grab the whole remaining card height for a single row.
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let del_txt = if del_armed { "SURE?" } else { "DEL" };
            if paint::chamfer_button_sized(ui, &format!("settings_del_{}", meta.id), del_txt, del_armed, 20.0, 9.0).clicked() {
                if del_armed {
                    action = Some(SettingsAction::DeleteProfile(meta.id.clone()));
                    ui.data_mut(|d| d.remove::<String>(pending_del_id));
                } else {
                    ui.data_mut(|d| {
                        d.insert_temp(pending_del_id, meta.id.clone());
                        d.remove::<String>(pending_load_id);
                    });
                }
            }
            let load_txt = if load_armed { "CONFIRM" } else { "LOAD" };
            if paint::chamfer_button_sized(ui, &format!("settings_load_{}", meta.id), load_txt, load_armed, 20.0, 9.0).clicked() {
                if load_armed {
                    action = Some(SettingsAction::LoadProfile(meta.id.clone()));
                    ui.data_mut(|d| d.remove::<String>(pending_load_id));
                } else {
                    ui.data_mut(|d| {
                        d.insert_temp(pending_load_id, meta.id.clone());
                        d.remove::<String>(pending_del_id);
                    });
                }
            }
            ui.label(egui::RichText::new(&meta.display_name).size(12.0).color(paint::TEXT_PRIMARY));
        });
    }

    // The autosave reassurance, shown while a template-replacing op is armed
    // (profile load -- delete removes a snapshot, it doesn't replace the live
    // set, so it gets its own short warning instead).
    let load_armed_any = ui.data(|d| d.get_temp::<String>(pending_load_id)).is_some();
    let del_armed_any = ui.data(|d| d.get_temp::<String>(pending_del_id)).is_some();
    if load_armed_any {
        ui.label(
            egui::RichText::new("Replaces all current symbols. Current setup saved as 'autosave'.")
                .size(10.0)
                .color(paint::AMBER),
        );
    } else if del_armed_any {
        ui.label(egui::RichText::new("Deletes this saved profile. This can't be undone.").size(10.0).color(paint::WARNING));
    }

    ui.add_space(2.0);
    if paint::chamfer_button_sized(ui, "settings_run_wizard", "Run training wizard", false, 26.0, 10.0).clicked() {
        action = Some(SettingsAction::RunWizard);
    }

    action
}

fn about_card(ui: &mut egui::Ui, rect: egui::Rect) -> Option<SettingsAction> {
    let painter = ui.painter().clone();
    paint::card_title(&painter, rect, 8.0, "About");

    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 16.0, rect.top() + 40.0),
        egui::pos2(rect.right() - 16.0, rect.bottom() - 12.0),
    );
    let mut inner_ui = ui.child_ui_with_id_source(inner, egui::Layout::top_down(egui::Align::Min), "settings_about_inner", None);
    inner_ui.set_clip_rect(rect);

    inner_ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
    inner_ui.label(format!("Config file: {}", crate::paths::config_file().display()));
    inner_ui.hyperlink_to(
        "mac-precision-touchpad driver",
        "https://github.com/imbushuo/mac-precision-touchpad",
    );

    // Closing the window only hides the app to the tray (it stays running so
    // handwriting keeps working system-wide), so surface the actual exit here
    // -- the tray-menu Quit was the only way out before, and it wasn't findable.
    inner_ui.add_space(10.0);
    inner_ui.label(
        egui::RichText::new("Closing the window keeps the app running in the tray.")
            .size(10.0)
            .color(paint::TEXT_MUTED),
    );
    inner_ui.add_space(4.0);
    let mut action = None;
    if paint::chamfer_button_sized(&mut inner_ui, "settings_quit", "QUIT", false, 24.0, 9.5).clicked() {
        action = Some(SettingsAction::Quit);
    }
    action
}
