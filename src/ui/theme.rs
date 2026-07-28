//! Shared dark visual theme for the product window: one `apply(ctx)` call
//! loads the Windows system fonts and sets the near-black amber palette every
//! page inherits (via `paint`'s chamfered-card chrome). Together these are
//! what make five otherwise-independent pages (Dashboard, Characters,
//! Gestures, GameMode, Settings) read as one designed app instead of five
//! separate egui demos.

use super::paint;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, Rounding, Stroke};

/// Load Bahnschrift + Cascadia Mono from the Windows system font dir and make
/// them the default proportional/monospace families. A missing file is logged
/// and skipped, and its `FontFamily::Name` is aliased to egui's built-in
/// default stack so the app degrades gracefully instead of panicking.
///
/// This aliasing is load-bearing, not belt-and-suspenders: `apply` binds every
/// `TextStyle` (and `paint` binds every draw call) to `FontFamily::Name(FAM_*)`
/// unconditionally, and epaint panics ("FontFamily::Name(..) is not bound to
/// any fonts", epaint-0.28.1 `text/fonts.rs`) the first time text is laid out
/// with a name that was never registered. So on a Windows install missing
/// either file, skipping registration would crash on the first frame. Aliasing
/// the name to the default proportional/monospace fonts keeps the "personal
/// tool, system fonts acceptable" posture (design spec §5) honest.
pub fn load_fonts(ctx: &egui::Context) {
    fn load(fonts: &mut FontDefinitions, dir: &std::path::Path, key: &str, file: &str) -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts.font_data.insert(key.to_owned(), FontData::from_owned(bytes));
                fonts.families.insert(FontFamily::Name(key.into()), vec![key.to_owned()]);
                true
            }
            Err(e) => {
                crate::logging::log(&format!("theme: font {file} not loaded: {e}"));
                false
            }
        }
    }
    let mut fonts = FontDefinitions::default();
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let bahn_ok = load(&mut fonts, dir, paint::FAM_BAHN, "bahnschrift.ttf");
    let mono_ok = load(&mut fonts, dir, paint::FAM_MONO, "CascadiaMono.ttf");

    // Wire each named face into the app: on success, make it the preferred
    // font of the matching built-in family (so egui built-ins pick it up
    // without per-widget font ids); on failure, alias its name to that
    // built-in family's existing default stack so drawing with the name still
    // resolves. Pushing the key into the built-in list is gated on success:
    // an unloaded key has no `font_data`, and epaint panics on a family list
    // that references a name with no data ("No font data found for ..").
    for (loaded, key, builtin) in [
        (bahn_ok, paint::FAM_BAHN, FontFamily::Proportional),
        (mono_ok, paint::FAM_MONO, FontFamily::Monospace),
    ] {
        if loaded {
            if let Some(list) = fonts.families.get_mut(&builtin) {
                list.insert(0, key.to_owned());
            }
        } else {
            let fallback = fonts.families.get(&builtin).cloned().unwrap_or_default();
            fonts.families.insert(FontFamily::Name(key.into()), fallback);
        }
    }
    ctx.set_fonts(fonts);
}

/// Apply the app's dark theme to `ctx`. Called exactly once, from
/// `run_app`'s `eframe::run_native` creation closure (via `cc.egui_ctx`,
/// before `ProductApp::new` returns its first frame) -- not per-frame and
/// not inside `ProductApp::new` itself, so the constructor stays free of an
/// `egui::Context` field it would otherwise have no other use for.
pub fn apply(ctx: &egui::Context) {
    load_fonts(ctx);
    ctx.style_mut(|style| {
        let mut v = egui::Visuals::dark();
        v.window_fill = paint::WINDOW_BG;
        v.panel_fill = paint::WINDOW_BG;
        v.extreme_bg_color = paint::WELL_FILL;
        // NO `override_text_color`: it forces *every* built-in's text to one
        // color, which defeats two things -- selected radio/selectable pills
        // (Text/Key/Chord) need DARK text on their bright-amber fill (light
        // text on electric amber is a rough, low-contrast read), and
        // hyperlinks need `hyperlink_color`. Both are colors egui already
        // derives per-widget-state, so instead the normal text color is set on
        // each widget state's `fg_stroke` below, `selection.stroke` carries the
        // dark selected-text color, and `hyperlink_color` is free to be amber.
        v.selection.bg_fill = paint::AMBER;
        v.selection.stroke = Stroke::new(1.0, paint::WINDOW_BG);
        v.hyperlink_color = paint::AMBER;
        v.window_rounding = Rounding::ZERO;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.rounding = Rounding::ZERO;
            w.bg_fill = paint::WELL_FILL;
            w.weak_bg_fill = paint::WELL_FILL;
            w.bg_stroke = Stroke::new(1.0, paint::CARD_BORDER);
            // Normal (non-selected) built-in text: light on the dark fill.
            // Selected items override this with `selection.stroke` (dark on
            // amber); this replaces the removed `override_text_color`.
            w.fg_stroke = Stroke::new(1.0, paint::TEXT_PRIMARY);
        }
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, paint::AMBER_DIM);
        v.widgets.active.bg_stroke = Stroke::new(1.0, paint::AMBER);
        style.visuals = v;

        style.spacing.item_spacing = egui::vec2(10.0, 8.0);

        style.text_styles = std::collections::BTreeMap::from([
            (egui::TextStyle::Heading, paint::fid_heading()),
            (egui::TextStyle::Body, egui::FontId::new(14.0, FontFamily::Name(paint::FAM_BAHN.into()))),
            (egui::TextStyle::Button, egui::FontId::new(14.0, FontFamily::Name(paint::FAM_BAHN.into()))),
            (egui::TextStyle::Monospace, egui::FontId::new(13.0, FontFamily::Name(paint::FAM_MONO.into()))),
            (egui::TextStyle::Small, egui::FontId::new(11.5, FontFamily::Name(paint::FAM_BAHN.into()))),
        ]);
    });
}

/// Amber-theme the scroll handle for the *next widget only* (a `ScrollArea`
/// call immediately inside the same `ui.scope`) -- deliberately NOT folded
/// into `apply`'s global `Visuals`. egui 0.28's `ScrollArea` has no
/// scrollbar-only color field: the handle is a plain filled rect that reads
/// either `visuals.fg_stroke.color` (when `spacing.scroll.foreground_color`
/// is `true`, the default) or `visuals.widgets.{inactive,hovered,active}
/// .bg_fill` (when it's `false`) -- see egui-0.28.1
/// `containers/scroll_area.rs`'s `handle_color`. Both of those are the exact
/// same per-state fields every other interactive built-in (`Checkbox`,
/// `Slider`, `ComboBox`, `TextEdit`) reads for its own fill/text color, and
/// `Checkbox` in particular explicitly avoids using an accent color for its
/// box (`ui.style().interact(&response); // not interact_selectable --
/// too colorful`, per egui's own source comment) -- and its label text uses
/// the same per-state color too. Confirmed by screenshot: setting the
/// `bg_fill` variant globally in `apply` turned every *unchecked* checkbox
/// (Settings' "Start automatically...", GameMode's "Sprint") into a solid
/// filled amber-dim block indistinguishable at a glance from checked. The
/// `fg_stroke` variant was inspected in the same egui source rather than
/// separately screenshotted, but reads from checkbox/slider/combobox label
/// text the same way, so it was ruled out for the identical reason. Either
/// way, a real regression, not merely cosmetic drift -- hence this scoped
/// helper instead of a global `apply` change. Call immediately before a
/// `ScrollArea::show` whose content does
/// *not* itself contain standard interactive widgets (so nothing inside the
/// scroll area inherits the override too) -- e.g.
/// `ui.scope(|ui| { theme::style_scrollbar(ui); egui::ScrollArea::vertical().show(ui, |ui| { .. }) });`
/// Geometry/visibility (`floating`, `bar_width`, the opacity curves) are
/// left at their inherited defaults, so *when* the bar appears is
/// unchanged -- only its color is. The track needs no override: it already
/// paints from `extreme_bg_color`, set to `WELL_FILL` in `apply` above, and
/// that's inherited here same as everywhere else.
pub fn style_scrollbar(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.spacing.scroll.foreground_color = false;
    style.visuals.widgets.inactive.bg_fill = paint::AMBER_DIM;
    style.visuals.widgets.hovered.bg_fill = paint::AMBER;
    style.visuals.widgets.active.bg_fill = paint::AMBER;
}
