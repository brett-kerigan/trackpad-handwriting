pub mod direction;
pub mod dollar;
pub mod eval;
pub mod pdollar;
pub mod similarity;
pub mod store;
pub mod templates;

use crate::geom::Point;
use crate::model::{Candidate, Recognition, Recognizer, Stroke};
use dollar::{distance_at_best_angle, resample, scale_uniform, translate_to_origin};

pub const N: usize = 64;
pub const SIZE: f32 = 250.0;
pub const ANGLE_RANGE: f32 = 15.0 * std::f32::consts::PI / 180.0; // ±15°
pub const ANGLE_PRECISION: f32 = 2.0 * std::f32::consts::PI / 180.0; // 2°
pub const HALF_DIAGONAL: f32 = 0.5 * std::f32::consts::SQRT_2 * SIZE; // ≈176.78
// Tuned against the $1 confusion harness + hardware: the authored a-z templates
// are well-separated (top-1 reliably correct), so a tight margin only discarded
// correct recognitions. Lowered margin to keep them; reject loosened so real
// (noisier than synthetic) strokes register.
pub const REJECT: f32 = 0.70;
pub const MARGIN: f32 = 0.01;

/// Canonical $1 preprocessing, WITHOUT the indicative-angle rotation step
/// (orientation is meaningful for letters): resample -> uniform scale ->
/// translate centroid to origin.
pub fn preprocess(raw: &[Point]) -> Vec<Point> {
    let resampled = resample(raw, N);
    let scaled = scale_uniform(&resampled, SIZE);
    translate_to_origin(&scaled)
}

struct Template {
    label: String,
    points: Vec<Point>, // already preprocessed
}

pub struct DollarOne {
    templates: Vec<Template>,
}

impl DollarOne {
    /// Build from raw (un-preprocessed) template polylines. Multiple entries
    /// may share a label (alternate stroke directions).
    pub fn from_raw(raw: Vec<(String, Vec<Point>)>) -> Self {
        let templates = raw
            .into_iter()
            .map(|(label, pts)| Template { label, points: preprocess(&pts) })
            .collect();
        Self { templates }
    }

    /// Build from a RON template document string.
    pub fn from_ron_str(s: &str) -> Result<Self, ron::error::SpannedError> {
        Ok(Self::from_raw(templates::parse_ron(s)?))
    }
}

impl Recognizer for DollarOne {
    fn recognize(&self, stroke: &Stroke) -> Vec<Candidate> {
        if stroke.points.len() < 2 || self.templates.is_empty() {
            return vec![];
        }
        let candidate = preprocess(&stroke.points);
        // best score per template
        let mut scored: Vec<Candidate> = self
            .templates
            .iter()
            .map(|t| {
                let d = distance_at_best_angle(
                    &candidate,
                    &t.points,
                    -ANGLE_RANGE,
                    ANGLE_RANGE,
                    ANGLE_PRECISION,
                );
                Candidate { label: t.label.clone(), score: (1.0 - d / HALF_DIAGONAL).max(0.0) }
            })
            .collect();
        // collapse to the best score per label
        scored.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut seen = std::collections::HashSet::new();
        scored.retain(|c| seen.insert(c.label.clone()));
        scored
    }
}

/// Decide a letter vs. '?' from a score-sorted candidate list.
pub fn classify(candidates: Vec<Candidate>, reject: f32, margin: f32) -> Recognition {
    match candidates.first().cloned() {
        None => Recognition::Unsure { candidates },
        Some(top) => {
            let second = candidates.get(1).map(|c| c.score).unwrap_or(0.0);
            if top.score < reject || (top.score - second) < margin {
                Recognition::Unsure { candidates }
            } else {
                Recognition::Letter { label: top.label, candidates }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(label: &str, a: (f32, f32), b: (f32, f32)) -> (String, Vec<Point>) {
        (label.to_string(), vec![Point { x: a.0, y: a.1 }, Point { x: b.0, y: b.1 }])
    }

    #[test]
    fn template_recognizes_itself() {
        let raws = vec![
            line("h", (0.0, 0.0), (0.0, 1.0)),   // vertical
            line("z", (0.0, 0.0), (1.0, 0.0)),   // horizontal
        ];
        let rec = DollarOne::from_raw(raws);
        // a vertical stroke should be 'h' as the top candidate
        let stroke = Stroke { points: vec![Point { x: 5.0, y: 0.0 }, Point { x: 5.0, y: 9.0 }] };
        let out = rec.recognize(&stroke);
        assert_eq!(out[0].label, "h");
        assert!(out[0].score > 0.9);
    }

    #[test]
    fn one_candidate_per_label() {
        let raws = vec![
            line("a", (0.0, 0.0), (0.0, 1.0)),
            line("a", (0.0, 1.0), (0.0, 0.0)), // alt direction, same label
        ];
        let rec = DollarOne::from_raw(raws);
        let stroke = Stroke { points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 9.0 }] };
        let out = rec.recognize(&stroke);
        assert_eq!(out.iter().filter(|c| c.label == "a").count(), 1);
    }

    #[test]
    fn classify_accepts_clear_winner() {
        let cands = vec![
            Candidate { label: "a".to_string(), score: 0.95 },
            Candidate { label: "o".to_string(), score: 0.40 },
        ];
        match classify(cands, REJECT, MARGIN) {
            Recognition::Letter { label, .. } => assert_eq!(label, "a"),
            _ => panic!("expected Letter"),
        }
    }

    #[test]
    fn classify_rejects_low_score() {
        let cands = vec![
            Candidate { label: "a".to_string(), score: 0.50 },
            Candidate { label: "o".to_string(), score: 0.10 },
        ];
        assert!(matches!(classify(cands, REJECT, MARGIN), Recognition::Unsure { .. }));
    }

    #[test]
    fn classify_rejects_near_tie() {
        // gap (0.85 - 0.845 = 0.005) is below MARGIN (0.01) -> ambiguous
        let cands = vec![
            Candidate { label: "a".to_string(), score: 0.85 },
            Candidate { label: "o".to_string(), score: 0.845 },
        ];
        assert!(matches!(classify(cands, REJECT, MARGIN), Recognition::Unsure { .. }));
    }
}
