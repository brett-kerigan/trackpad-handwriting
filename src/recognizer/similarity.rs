use crate::model::Gesture;
use crate::recognizer::store::{SampleSource, TemplateSample};

#[derive(Clone, Debug, PartialEq)]
pub enum ClashKind { RivalWins, ThinMargin, NoOwnSampleYet }

#[derive(Clone, Debug, PartialEq)]
pub struct ClashWarning {
    pub rival: String,
    pub own_score: Option<f32>,
    pub rival_score: f32,
    pub kind: ClashKind,
}

use crate::recognizer::pdollar::DollarP;

/// Mirror the real recognition decision: rank `pending` against the FULL set
/// (all labels including `label`), then compare the best candidate for
/// `label` against the best rival. Warn on a rival win or a thin margin.
pub fn clash(pending: &Gesture, label: &str, samples: &[TemplateSample], clash_margin: f32) -> Option<ClashWarning> {
    let pairs = crate::recognizer::store::pairs(samples);
    if pairs.is_empty() { return None; }
    let rec = DollarP::from_samples(&pairs);
    let ranked = rec.recognize(pending); // deduped, one per label, sorted desc
    if ranked.is_empty() { return None; }
    let own = ranked.iter().find(|c| c.label == label).map(|c| c.score);
    // Best candidate whose label != `label`.
    let rival = ranked.iter().find(|c| c.label != label);
    let rival = match rival { Some(r) => r, None => return None };
    match own {
        None => Some(ClashWarning { rival: rival.label.clone(), own_score: None, rival_score: rival.score, kind: ClashKind::NoOwnSampleYet }),
        Some(own_score) if rival.score > own_score =>
            Some(ClashWarning { rival: rival.label.clone(), own_score: Some(own_score), rival_score: rival.score, kind: ClashKind::RivalWins }),
        Some(own_score) if own_score - rival.score < clash_margin =>
            Some(ClashWarning { rival: rival.label.clone(), own_score: Some(own_score), rival_score: rival.score, kind: ClashKind::ThinMargin }),
        _ => None,
    }
}

/// Score `pending` against only this label's OTHER User samples. Returns
/// `Some(best)` when best < threshold (a warning), else `None`. Preset
/// samples are excluded so natural personal variation from a loaded preset
/// isn't flagged as inconsistency.
pub fn self_match(pending: &Gesture, label: &str, samples: &[TemplateSample], consistency_threshold: f32) -> Option<f32> {
    let pairs: Vec<(String, Gesture)> = samples.iter()
        .filter(|s| s.label == label && s.source == SampleSource::User)
        .map(|s| (s.label.clone(), s.gesture.clone()))
        .collect();
    if pairs.is_empty() { return None; }
    let rec = DollarP::from_samples(&pairs);
    let ranked = rec.recognize(pending);
    let best = ranked.first().map(|c| c.score)?;
    if best < consistency_threshold { Some(best) } else { None }
}

/// Compose the inline advisory string from the two similarity checks (spec
/// §D). Both are advisory and non-blocking; the cross-symbol clash (about
/// misfiring) leads, then the weak-self-match note. `None` when both are
/// quiet. Shared by the wizard (Task 5) and the Characters ADD SAMPLE record
/// flow (Task 10) so the two surfaces never drift in wording.
pub fn advisory_text(label: &str, clash: Option<ClashWarning>, self_match: Option<f32>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(w) = clash {
        parts.push(match w.kind {
            ClashKind::RivalWins => format!("Reads as '{}', not this symbol \u{2014} may misfire.", w.rival),
            ClashKind::ThinMargin => format!("Looks close to '{}' \u{2014} may misfire.", w.rival),
            ClashKind::NoOwnSampleYet => format!("Resembles '{}' (first sample \u{2014} low confidence).", w.rival),
        });
    }
    if let Some(best) = self_match {
        parts.push(format!("Differs from your other '{label}' samples ({best:.2})."));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("   "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Stroke;
    use crate::geom::Point;
    use crate::action::Action;

    fn stroke(pts: &[(f32, f32)]) -> Stroke {
        Stroke { points: pts.iter().map(|&(x, y)| Point { x, y }).collect() }
    }
    fn line() -> Gesture { Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.5,1.0)])] } }
    fn loop_o() -> Gesture { Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.9,0.5),(0.5,1.0),(0.1,0.5),(0.5,0.0)])] } }
    fn sample(label: &str, g: Gesture, src: SampleSource) -> TemplateSample {
        TemplateSample { label: label.into(), action: Action::Text(label.into()), gesture: g, source: src }
    }

    #[test]
    fn clash_flags_a_gesture_that_reads_as_another_label() {
        // Two labels whose samples are near-identical vertical bars: a pending
        // bar drawn for "l" reads as good-or-better for "one".
        let samples = vec![
            sample("l", line(), SampleSource::User),
            sample("one", Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.51,1.0)])] }, SampleSource::User),
        ];
        let pending = line();
        let w = clash(&pending, "l", &samples, 0.05);
        assert!(w.is_some(), "near-identical rival should clash");
        let w = w.unwrap();
        assert_eq!(w.rival, "one");
        // Pin the branch: own ("l") and rival ("one") are near-identical, so
        // own still edges out rival on score -- this is ThinMargin, not
        // RivalWins. See `clash_flags_rival_win_when_pending_resembles_another_label`
        // below for the RivalWins arm.
        assert_eq!(w.kind, ClashKind::ThinMargin);
    }

    #[test]
    fn clash_flags_rival_win_when_pending_resembles_another_label() {
        // "a" owns a straight line; "o" owns a loop. A pending gesture drawn
        // as a loop clearly resembles "o", not "a" -- the rival must
        // genuinely outscore the owner (not just edge past it within
        // clash_margin), pinning the RivalWins arm rather than ThinMargin.
        let samples = vec![
            sample("a", line(), SampleSource::User),
            sample("o", loop_o(), SampleSource::User),
        ];
        let pending = loop_o();
        let w = clash(&pending, "a", &samples, 0.05).expect("rival should clash");
        assert_eq!(w.rival, "o");
        assert_eq!(w.kind, ClashKind::RivalWins);
        let own_score = w.own_score.expect("own score present for a known label");
        assert!(
            w.rival_score > own_score,
            "rival ({}) must genuinely outscore own ({own_score}), not just edge it out",
            w.rival_score
        );
    }

    #[test]
    fn clash_flags_no_own_sample_yet() {
        // Only "o" has any samples; "a" has none, so `own` is None.
        let samples = vec![sample("o", loop_o(), SampleSource::User)];
        let w = clash(&line(), "a", &samples, 0.05).expect("no own sample yet should still clash");
        assert_eq!(w.rival, "o");
        assert!(w.own_score.is_none());
        assert_eq!(w.kind, ClashKind::NoOwnSampleYet);
    }

    #[test]
    fn clash_quiet_for_clearly_distinct_shapes() {
        let samples = vec![
            sample("l", line(), SampleSource::User),
            sample("o", loop_o(), SampleSource::User),
        ];
        assert!(clash(&loop_o(), "o", &samples, 0.05).is_none());
    }

    #[test]
    fn self_match_flags_outlier_and_ignores_preset_samples() {
        // Label "a" has one consistent User loop + a Preset bar (must be ignored).
        let samples = vec![
            sample("a", loop_o(), SampleSource::User),
            sample("a", line(), SampleSource::Preset), // ignored
        ];
        // A pending bar is unlike the User loop -> outlier -> warn.
        assert!(self_match(&line(), "a", &samples, 0.60).is_some());
        // A pending loop matches the User loop -> consistent -> quiet.
        assert!(self_match(&loop_o(), "a", &samples, 0.60).is_none());
    }

    #[test]
    fn self_match_quiet_when_no_prior_user_samples() {
        let samples = vec![sample("a", loop_o(), SampleSource::Preset)];
        assert!(self_match(&line(), "a", &samples, 0.60).is_none());
    }

    #[test]
    fn advisory_text_quiet_when_both_checks_are_quiet() {
        assert_eq!(advisory_text("a", None, None), None);
    }

    #[test]
    fn advisory_text_formats_each_clash_kind() {
        let w = |kind| ClashWarning { rival: "o".into(), own_score: Some(0.8), rival_score: 0.9, kind };
        assert_eq!(
            advisory_text("a", Some(w(ClashKind::RivalWins)), None),
            Some("Reads as 'o', not this symbol \u{2014} may misfire.".to_string())
        );
        assert_eq!(
            advisory_text("a", Some(w(ClashKind::ThinMargin)), None),
            Some("Looks close to 'o' \u{2014} may misfire.".to_string())
        );
        assert_eq!(
            advisory_text("a", Some(w(ClashKind::NoOwnSampleYet)), None),
            Some("Resembles 'o' (first sample \u{2014} low confidence).".to_string())
        );
    }

    #[test]
    fn advisory_text_formats_self_match_and_joins_both_parts() {
        assert_eq!(
            advisory_text("a", None, Some(0.321)),
            Some("Differs from your other 'a' samples (0.32).".to_string())
        );
        let w = ClashWarning { rival: "o".into(), own_score: Some(0.8), rival_score: 0.9, kind: ClashKind::RivalWins };
        assert_eq!(
            advisory_text("a", Some(w), Some(0.321)),
            Some("Reads as 'o', not this symbol \u{2014} may misfire.   Differs from your other 'a' samples (0.32).".to_string())
        );
    }
}
