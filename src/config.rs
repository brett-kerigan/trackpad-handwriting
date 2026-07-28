use crate::action::Action;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub autostart: bool,
    pub overlay: OverlayConfig,
    pub recognition: RecognitionConfig,
    pub game: GameConfig,
    pub gestures: GestureActions,
    /// Whether the user has completed (or dismissed) first-run onboarding.
    /// `#[serde(default)]` (struct-level, above) means an existing
    /// config.ron predating this field loads it as `false` -- see
    /// `ui::should_onboard` for how that's reconciled with existing users'
    /// non-empty template sets so they're never re-prompted.
    pub onboarded: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct OverlayConfig {
    pub enabled: bool,
    pub corner: Corner,
    pub scale: f32,
    pub opacity: f32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct RecognitionConfig {
    pub reject_p: f32,
    pub margin_p: f32,
    /// Fast pen-up finalize gap, for single-stroke letters (the common case).
    pub pause_ms: u64,
    /// Longer finalize gap used only while the strokes drawn so far
    /// plausibly begin a trained multi-stroke letter (see
    /// `DollarP::prefix_plausible`) -- gives the pen time to travel to the
    /// next stroke (e.g. the dot on "i"/"j") without cutting the letter short.
    pub multi_stroke_pause_ms: u64,
    /// Minimum prefix-cloud score to treat a partial gesture as plausibly
    /// continuing into a longer template.
    pub prefix_min_score: f32,
    /// Advisory (non-blocking) similarity thresholds used by the wizard's
    /// `clash`/`self_match` checks.
    pub clash_margin: f32,
    pub consistency_threshold: f32,
    /// Weight of the ordered stroke-direction score blended with the $P cloud
    /// score at classify time: `final = (1-w)*p + w*direction`, w in [0,1].
    /// `0.0` = pure $P (order/direction-blind); higher makes stroke
    /// order/direction increasingly decisive. Ships at 0.15 -- see the
    /// rationale on the default in `RecognitionConfig::default`, calibrated
    /// by a measured confusion/reject sweep over real recorded templates
    /// (`recognizer::eval`, `measure_hand`).
    pub direction_weight: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct GameConfig {
    pub style: ControlStyle,
    pub bindings: DirectionKeys,
    pub dead_zone: f32,
    pub hysteresis_deg: f32,
    pub sprint: SprintConfig,
    pub mouse_filter: MouseFilterStrategy,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStyle {
    Joystick,
    Dpad,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseFilterStrategy {
    /// Block every real mouse event and re-inject non-trackpad devices from
    /// Raw Input. The trackpad contributes no mouse device at all, so its
    /// cursor stays dead while a real mouse keeps working continuously --
    /// including mid-swipe, unlike the gated strategies below.
    BlockReinject,
    /// Block all mice while any finger rests on the trackpad. Simple, but in
    /// game mode a finger is down almost continuously, so the mouse is too.
    ContactGated,
    /// Block all mice only in the brief window after the trackpad actually
    /// moves. A resting finger leaves the mouse completely free, so you can
    /// hold a direction and still aim.
    MotionGated,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct DirectionKeys {
    pub up: u16,
    pub down: u16,
    pub left: u16,
    pub right: u16,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct SprintConfig {
    pub enabled: bool,
    pub key: u16,
    pub ring_radius: f32,
    pub double_tap_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct GestureActions {
    pub two_finger_tap: Action,
    pub two_finger_swipe_left: Action,
    pub two_finger_swipe_up: Action,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            autostart: false,
            overlay: OverlayConfig::default(),
            recognition: RecognitionConfig::default(),
            game: GameConfig::default(),
            gestures: GestureActions::default(),
            onboarded: false,
        }
    }
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self { enabled: true, corner: Corner::BottomRight, scale: 1.0, opacity: 0.85 }
    }
}

impl Default for RecognitionConfig {
    // reject_p/margin_p ship at the values validated on hardware (see the
    // template-tuning pass): reject below 0.70 $P-score, require a 0.01 margin
    // over the runner-up. A fresh install with 0.0/0.0 would instead accept the
    // top candidate for *every* stroke -- typing a letter even for an
    // accidental smudge -- which reads worse out of the box than an occasional
    // "?"; both are adjustable live via the Recognition sliders. pause_ms/
    // multi_stroke_pause_ms/prefix_min_score = adaptive-pause defaults: 100ms
    // fast finalize, 350ms while a longer letter looks plausible.
    // clash_margin (0.06) / consistency_threshold (0.45) drive the wizard's
    // advisory (non-blocking) clash/self-match hints. They were originally
    // tuned from a noisy-redraw simulation over the (since-removed) canonical
    // letterform set: consistency 0.45 sits below a typical noisy own-score p10
    // (~0.50) so genuine redraws pass while outliers warn; clash 0.06 near a
    // typical healthy own-rival gap p10 (~0.07) so only genuinely-close pairs
    // warn. Since they only gate advisories (never recognition), these remain
    // reasonable defaults; a real per-user retune awaits recorded templates
    // (feed them through `recognizer::eval::top1_confusions_weighted`).
    fn default() -> Self {
        Self {
            reject_p: 0.70,
            margin_p: 0.01,
            pause_ms: 100,
            multi_stroke_pause_ms: 350,
            prefix_min_score: 0.75,
            clash_margin: 0.06,
            consistency_threshold: 0.45,
            // direction_weight = 0.15: MECHANISM-proven, not yet per-user
            // calibrated. Validated via leave-one-out (`top1_confusions_weighted`
            // in `src/recognizer/eval.rs`) on a CONSTRUCTED cloud-ambiguous,
            // direction-distinct fixture set (a straight diagonal drawn fwd vs
            // reversed; a loop drawn cw vs ccw; a 2-stroke glyph in swapped
            // stroke order, 3 jittered samples/label so leave-one-out has
            // same-label siblings to match): pure $P (w=0) confuses these,
            // fully resolved (0 confusions) by w=0.15 (see
            // `direction_weight_resolves_constructed_collisions` and
            // `shipped_default_resolves_constructed_collisions`). Kept
            // deliberately low (near-$P) per the spec's caveat that direction
            // sensitivity trades away tolerance to a writer's own
            // inconsistency, and confirmed `w=0`-safe (no regression vs pure
            // $P) on the same constructed set under jittered-redraw queries
            // and the full live gating pipeline (`classify`'s reject/margin
            // gate), see `shipped_default_does_not_regress_jittered_redraws`.
            // CONFIRMED ON REAL TEMPLATES: the constructed set above proves
            // the mechanism; 0.15 was then held against a real recorded
            // `user_templates.ron` (160 samples, all 36 labels with >=2
            // samples) swept over w in {0, .05, .10, .15, .25, .40} via
            // `src/bin/measure_hand.rs`. Leave-one-out confusions fall
            // monotonically with w (49 -> 38 by 0.15), and through the full
            // `classify` gate 0.15 is the MINIMUM of wrong-letter
            // misclassifications (83 at w=0 -> 78) while also cutting
            // "Unsure" rejections ~11% -- both axes improve, and higher
            // weights (0.25+) start re-adding errors. Re-run `measure_hand`
            // against your own templates to re-fit this for your hand.
            direction_weight: 0.15,
        }
    }
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            style: ControlStyle::Joystick,
            bindings: DirectionKeys::default(),
            dead_zone: 0.08,
            hysteresis_deg: 10.0,
            sprint: SprintConfig::default(),
            mouse_filter: MouseFilterStrategy::BlockReinject,
        }
    }
}

impl Default for DirectionKeys {
    // WASD
    fn default() -> Self {
        Self { up: 0x57, down: 0x53, left: 0x41, right: 0x44 }
    }
}

impl Default for SprintConfig {
    fn default() -> Self {
        Self { enabled: false, key: 0x10, ring_radius: 0.35, double_tap_ms: 300 }
    }
}

impl Default for GestureActions {
    fn default() -> Self {
        Self {
            two_finger_tap: Action::Text(" ".into()),
            two_finger_swipe_left: Action::Key(0x08),
            two_finger_swipe_up: Action::Key(0x0D),
        }
    }
}

impl Config {
    /// Load from `path`; missing or unparseable files yield defaults (never panic,
    /// never overwrite the file here).
    pub fn load(path: impl AsRef<std::path::Path>) -> Config {
        match std::fs::read_to_string(path.as_ref()) {
            Ok(s) => match ron::from_str(&s) {
                Ok(c) => c,
                Err(e) => {
                    crate::logging::log(&format!("config parse error ({e}); using defaults"));
                    Config::default()
                }
            },
            Err(_) => Config::default(),
        }
    }

    /// Atomic save: write `<path>.tmp`, then rename over the destination.
    pub fn save(&self, path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        let s = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = std::path::PathBuf::from(format!("{}.tmp", path.display()));
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_wasd_joystick() {
        let c = Config::default();
        assert_eq!(c.version, 1);
        assert_eq!(c.game.bindings.up, 0x57);
        assert_eq!(c.game.style, ControlStyle::Joystick);
        assert_eq!(c.game.mouse_filter, MouseFilterStrategy::BlockReinject);
        assert_eq!(c.gestures.two_finger_tap, Action::Text(" ".into()));
        assert!(!c.autostart);
        assert!(!c.onboarded);
    }

    #[test]
    fn onboarded_defaults_false_when_absent_from_ron() {
        // A config string predating the `onboarded` field (e.g. an existing
        // user's on-disk config.ron) must load with `onboarded: false`, not
        // fail to parse -- covered by the struct-level `#[serde(default)]`.
        let c: Config = ron::from_str("(autostart: true)").unwrap();
        assert!(!c.onboarded);
    }

    #[test]
    fn load_missing_file_gives_defaults() {
        assert_eq!(Config::load("no_such_config_zzz.ron"), Config::default());
    }

    #[test]
    fn partial_file_fills_missing_fields_with_defaults() {
        // only autostart present; everything else defaulted via #[serde(default)]
        let c: Config = ron::from_str("(autostart: true)").unwrap();
        assert!(c.autostart);
        assert_eq!(c.game.dead_zone, 0.08);
        assert_eq!(c.overlay.corner, Corner::BottomRight);
    }

    #[test]
    fn recognition_has_similarity_thresholds() {
        let c = RecognitionConfig::default();
        assert!(c.clash_margin > 0.0);
        assert!(c.consistency_threshold > 0.0 && c.consistency_threshold < 1.0);
    }

    #[test]
    fn recognition_has_direction_weight() {
        let c = RecognitionConfig::default();
        assert!((0.0..=1.0).contains(&c.direction_weight));
        // Ships at the Task 5 calibrated default (0.15): the smallest swept
        // direction weight that resolves the constructed cloud-ambiguous /
        // direction-distinct collisions with 0 new preset confusions. See
        // `RecognitionConfig::default` and `recognizer/eval.rs`.
        assert_eq!(c.direction_weight, 0.15);
        // A config predating the field loads as that calibrated default (via
        // the struct-level `#[serde(default)]`), NOT 0.0 -- so existing users
        // get the direction-aware behavior on upgrade without re-writing config.
        let old: Config = ron::from_str("(recognition: (reject_p: 0.7))").unwrap();
        assert_eq!(old.recognition.direction_weight, 0.15);
    }

    #[test]
    fn save_load_round_trip() {
        let dir = std::env::temp_dir().join("hw_cfg_test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.ron");
        let path = path.to_str().unwrap();
        let mut c = Config::default();
        c.autostart = true;
        c.game.style = ControlStyle::Dpad;
        c.gestures.two_finger_swipe_up = Action::Chord(vec![0x11], 0x0D);
        c.save(path).unwrap();
        assert_eq!(Config::load(path), c);
        std::fs::remove_file(path).ok();
    }
}
