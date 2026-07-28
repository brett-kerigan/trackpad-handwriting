//! Direction-weight calibration harness.
//!
//! `top1_confusions_weighted` runs leave-one-out classification over an
//! ARBITRARY template sample set at a given direction blend weight `w`. It
//! accepts any `&[TemplateSample]`, so the same routine is used both by the
//! constructed fixtures below and later on a real recorded
//! `user_templates.ron` (which naturally has multiple samples per label). `w
//! == 0.0` reduces to the pure-$P `recognize` (proved at the source by
//! `pdollar::tests::w_zero_matches_plain_recognize`).
//!
//! CAVEAT: leave-one-out is a no-op on a sample set with exactly one sample
//! per label -- removing sample `i` leaves NO same-label sibling to match
//! against, so the sample is skipped entirely. A degenerate set that shape
//! would make `top1_confusions_weighted` return `[]` for every `w`
//! regardless of the direction weight's actual effect -- see
//! `misclassifications_weighted` below for a metric that stays meaningful on
//! such a set (self-inclusive recognizer + jittered redraw queries, rather
//! than leave-one-out).
//!
//! The interesting evidence for the MECHANISM lives in the CONSTRUCTED
//! fixture set below: labels whose point clouds are (near-)identical but
//! whose stroke order/direction differ, so pure $P genuinely confuses them
//! and a rising `w` resolves them (`top1_confusions_weighted` works fine
//! here because each label has 3 jittered siblings).

use crate::model::Gesture;
use crate::recognizer::pdollar::DollarP;
use crate::recognizer::store::TemplateSample;

/// Leave-one-out top-1 confusions at direction blend weight `w`.
///
/// For each sample `i`: build a recognizer from every OTHER sample, classify
/// sample `i` with `recognize_weighted(_, w)`, and record `(true_label,
/// wrong_top1)` when the top candidate isn't `i`'s own label. Samples whose
/// label has no sibling left after removing `i` are skipped (leave-one-out
/// can't succeed without a same-label template to match) -- see the module
/// doc for why that makes this vacuous on a 1-sample-per-label set. Accepts
/// any sample set, so a recorded `user_templates.ron` (which naturally has
/// multiple samples per label) can be measured meaningfully with the same
/// code.
pub fn top1_confusions_weighted(samples: &[TemplateSample], w: f32) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        let pairs: Vec<_> = samples
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, o)| (o.label.clone(), o.gesture.clone()))
            .collect();
        // No sibling to match against -> leave-one-out is undefined for this
        // sample; skip it (same convention the plan specifies).
        if pairs.iter().all(|(l, _)| *l != s.label) {
            continue;
        }
        let rec = DollarP::from_samples(&pairs);
        if let Some(top) = rec.recognize_weighted(&s.gesture, w).first() {
            if top.label != s.label {
                bad.push((s.label.clone(), top.label.clone()));
            }
        }
    }
    bad
}

// ---- Deterministic "realistic redraw" jitter: small positional jitter +
// rotation (±10°) + independent x/y scale (~0.85-1.15). This is a DIFFERENT
// jitter shape than the constructed-set jitter in the tests below (which is
// positional-only, to keep stroke order/direction -- the signal under test
// there -- intact). Here the goal is the opposite: simulate what an actual
// redraw of the SAME glyph looks like, so that a safety check isn't just
// re-querying an exact copy of its own template (which trivially self-
// matches at 0 cloud-distance regardless of `w`, proving nothing).
fn redraw_next_u64(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state
}
fn redraw_next_f32(state: &mut u64) -> f32 {
    (redraw_next_u64(state) >> 32) as f32 / 4_294_967_296.0
}
fn redraw_next_range(state: &mut u64, lo: f32, hi: f32) -> f32 {
    lo + redraw_next_f32(state) * (hi - lo)
}
/// Deterministic seed for redraw `k` of `label`: same label+k always jitters
/// the same way, across runs and across `w` in a sweep, so counts are
/// directly comparable weight-to-weight.
fn redraw_seed(label: &str, k: usize) -> u64 {
    label
        .bytes()
        .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64))
        .wrapping_mul(2_654_435_761)
        .wrapping_add(1 + k as u64)
}

const REDRAW_JITTER: f32 = 0.04;
const REDRAW_ROT_DEG: f32 = 10.0;
const REDRAW_SCALE_LO: f32 = 0.85;
const REDRAW_SCALE_HI: f32 = 1.15;

fn redraw_jitter(g: &Gesture, state: &mut u64) -> Gesture {
    use crate::geom::{bounding_box, centroid, Point};
    use crate::model::Stroke;
    let flat: Vec<Point> = g.strokes.iter().flat_map(|s| s.points.iter().copied()).collect();
    if flat.is_empty() {
        return g.clone();
    }
    let c = centroid(&flat);
    let (minx, miny, maxx, maxy) = bounding_box(&flat);
    let side = (maxx - minx).max(maxy - miny).max(1e-6);
    let jitter_amp = REDRAW_JITTER * side;
    let rot_rad = redraw_next_range(
        state,
        -REDRAW_ROT_DEG * std::f32::consts::PI / 180.0,
        REDRAW_ROT_DEG * std::f32::consts::PI / 180.0,
    );
    let (cos_r, sin_r) = (rot_rad.cos(), rot_rad.sin());
    let sx = redraw_next_range(state, REDRAW_SCALE_LO, REDRAW_SCALE_HI);
    let sy = redraw_next_range(state, REDRAW_SCALE_LO, REDRAW_SCALE_HI);
    Gesture {
        strokes: g
            .strokes
            .iter()
            .map(|s| Stroke {
                points: s
                    .points
                    .iter()
                    .map(|p| {
                        let jx = redraw_next_range(state, -jitter_amp, jitter_amp);
                        let jy = redraw_next_range(state, -jitter_amp, jitter_amp);
                        let px = p.x + jx - c.x;
                        let py = p.y + jy - c.y;
                        let rx = px * cos_r - py * sin_r;
                        let ry = px * sin_r + py * cos_r;
                        Point { x: c.x + rx * sx, y: c.y + ry * sy }
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Top-1 misclassifications under REALISTIC (jittered) queries at weight
/// `w`: build ONE recognizer from all `samples` (self-inclusive), then for
/// each sample generate `k` deterministically-jittered redraws and classify
/// each via `recognize_weighted(_, w)`; count how many do NOT rank their own
/// label top-1.
///
/// (Leave-one-out is a no-op on single-sample-per-label sets -- see the
/// module doc -- and an exact-copy query against a self-inclusive set
/// trivially self-matches, so jitter is required to make this
/// non-tautological and to model a real redraw.)
pub fn misclassifications_weighted(samples: &[TemplateSample], w: f32, k: usize) -> usize {
    let pairs: Vec<_> = samples.iter().map(|s| (s.label.clone(), s.gesture.clone())).collect();
    let rec = DollarP::from_samples(&pairs);
    let mut bad = 0usize;
    for s in samples {
        for draw in 0..k {
            let mut state = redraw_seed(&s.label, draw);
            let query = redraw_jitter(&s.gesture, &mut state);
            if let Some(top) = rec.recognize_weighted(&query, w).first() {
                if top.label != s.label {
                    bad += 1;
                }
            }
        }
    }
    bad
}

/// Like `misclassifications_weighted`, but returns the tallied confusion
/// PAIRS `((true_label, wrong_top1), count)` sorted most-frequent-first,
/// rather than just a total count -- so a human (or the `measure_hand` bin)
/// can read WHICH glyphs collide, not just how many. Same self-inclusive
/// recognizer + `k` deterministically-jittered redraws per sample, so it
/// stays meaningful even on a 1-sample-per-label set (unlike leave-one-out).
pub fn confusion_pairs_weighted(
    samples: &[TemplateSample],
    w: f32,
    k: usize,
) -> Vec<((String, String), usize)> {
    let pairs: Vec<_> = samples.iter().map(|s| (s.label.clone(), s.gesture.clone())).collect();
    let rec = DollarP::from_samples(&pairs);
    let mut tally: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for s in samples {
        for draw in 0..k {
            let mut state = redraw_seed(&s.label, draw);
            let query = redraw_jitter(&s.gesture, &mut state);
            if let Some(top) = rec.recognize_weighted(&query, w).first() {
                if top.label != s.label {
                    *tally.entry((s.label.clone(), top.label.clone())).or_insert(0) += 1;
                }
            }
        }
    }
    let mut out: Vec<_> = tally.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// Reject/misclassification counts under the FULL live gating pipeline at
/// direction blend weight `w` -- NOT just ranking.
///
/// `misclassifications_weighted` above only checks whether the top-1
/// candidate's label matches after `recognize_weighted`; it never runs the
/// result through `classify`. But the live path DOES: `reject_p`/`margin_p`
/// are applied to whatever score comes out of the blend, and a blended score
/// `(1-w)*p + w*dir` has a different distribution than pure `p`. A genuine
/// redraw can rank top-1 correctly yet still land below `reject` once
/// blended, newly emitting `Unsure` where pure $P would have accepted it --
/// an effect ranking-only metrics can't see.
///
/// Same construction as `misclassifications_weighted` (one self-inclusive
/// recognizer, `k` deterministically-jittered redraws per sample via the
/// SAME `redraw_seed`/`redraw_jitter` helpers so weight-to-weight and
/// function-to-function counts are directly comparable), but each query is
/// run through `recognize_weighted(_, w)` -> `classify(_, reject, margin)`
/// -- the exact call sequence the live app makes. Returns
/// `(rejected_as_unsure, misclassified_as_wrong_letter)`.
pub fn reject_rate_weighted(
    samples: &[TemplateSample],
    w: f32,
    reject: f32,
    margin: f32,
    k: usize,
) -> (usize, usize) {
    let pairs: Vec<_> = samples.iter().map(|s| (s.label.clone(), s.gesture.clone())).collect();
    let rec = DollarP::from_samples(&pairs);
    let mut rejected = 0usize;
    let mut misclassified = 0usize;
    for s in samples {
        for draw in 0..k {
            let mut state = redraw_seed(&s.label, draw);
            let query = redraw_jitter(&s.gesture, &mut state);
            let candidates = rec.recognize_weighted(&query, w);
            match crate::recognizer::classify(candidates, reject, margin) {
                crate::model::Recognition::Unsure { .. } => rejected += 1,
                crate::model::Recognition::Letter { label, .. } => {
                    if label != s.label {
                        misclassified += 1;
                    }
                }
            }
        }
    }
    (rejected, misclassified)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;
    use crate::geom::Point;
    use crate::model::{Gesture, Stroke};
    use crate::recognizer::store::SampleSource;

    // ---- Deterministic per-label LCG jitter so leave-one-out has
    // non-identical siblings to match (an exact self-copy would trivially
    // score 1.0), while the clouds stay near-identical enough that pure $P
    // still confuses the direction-distinct pairs. Positional jitter only --
    // no rotation/scale -- to keep the constructed stroke ORDER/DIRECTION
    // intact (that is the signal under test).
    fn next_u64(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *state
    }
    fn next_f32(state: &mut u64) -> f32 {
        (next_u64(state) >> 32) as f32 / 4_294_967_296.0
    }
    fn next_range(state: &mut u64, lo: f32, hi: f32) -> f32 {
        lo + next_f32(state) * (hi - lo)
    }
    fn seed_for(label: &str, k: usize) -> u64 {
        label
            .bytes()
            .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64))
            .wrapping_mul(2_654_435_761)
            .wrapping_add(1 + k as u64)
    }

    const JITTER: f32 = 0.02; // small: clouds stay near-identical

    fn jittered(strokes: &[&[(f32, f32)]], state: &mut u64) -> Gesture {
        Gesture {
            strokes: strokes
                .iter()
                .map(|s| Stroke {
                    points: s
                        .iter()
                        .map(|&(x, y)| Point {
                            x: x + next_range(state, -JITTER, JITTER),
                            y: y + next_range(state, -JITTER, JITTER),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn sample(label: &str, strokes: &[&[(f32, f32)]], state: &mut u64) -> TemplateSample {
        TemplateSample {
            label: label.to_string(),
            action: Action::Text(label.to_string()),
            gesture: jittered(strokes, state),
            source: SampleSource::User,
        }
    }

    /// A CONSTRUCTED cloud-ambiguous, direction-distinct fixture set. Each pair
    /// shares a (near-)identical point cloud but differs in stroke order and/or
    /// direction, so pure $P (w=0) genuinely confuses the members and a rising
    /// `w` resolves them. Three deterministically-jittered samples per label so
    /// leave-one-out always has a same-label sibling to match.
    ///
    /// Pairs:
    /// - `fwd`/`rev`  -- one straight diagonal drawn opposite ways (cloud-identical).
    /// - `cw`/`ccw`   -- one loop drawn clockwise vs counter-clockwise (same cloud, opposite winding).
    /// - `ab`/`ba`    -- a 2-stroke glyph drawn in swapped stroke order (same cloud, different order).
    fn constructed_set() -> Vec<TemplateSample> {
        // Diagonal, forward then reverse -- same cloud, opposite direction.
        let diag_fwd: &[(f32, f32)] = &[(0.1, 0.1), (0.3, 0.3), (0.5, 0.5), (0.7, 0.7), (0.9, 0.9)];
        let diag_rev: &[(f32, f32)] = &[(0.9, 0.9), (0.7, 0.7), (0.5, 0.5), (0.3, 0.3), (0.1, 0.1)];
        // Loop, clockwise then counter-clockwise from the same top point --
        // same cloud, opposite winding.
        let loop_cw: &[(f32, f32)] =
            &[(0.5, 0.1), (0.9, 0.5), (0.5, 0.9), (0.1, 0.5), (0.5, 0.1)];
        let loop_ccw: &[(f32, f32)] =
            &[(0.5, 0.1), (0.1, 0.5), (0.5, 0.9), (0.9, 0.5), (0.5, 0.1)];
        // Two strokes (horizontal bar + vertical bar) drawn in swapped order --
        // same union cloud, different concatenated path order.
        let horiz: &[(f32, f32)] = &[(0.1, 0.5), (0.5, 0.5), (0.9, 0.5)];
        let vert: &[(f32, f32)] = &[(0.5, 0.1), (0.5, 0.5), (0.5, 0.9)];

        let mut out = Vec::new();
        for k in 0..3 {
            let mut s = seed_for("fwd", k);
            out.push(sample("fwd", &[diag_fwd], &mut s));
            let mut s = seed_for("rev", k);
            out.push(sample("rev", &[diag_rev], &mut s));
            let mut s = seed_for("cw", k);
            out.push(sample("cw", &[loop_cw], &mut s));
            let mut s = seed_for("ccw", k);
            out.push(sample("ccw", &[loop_ccw], &mut s));
            let mut s = seed_for("ab", k);
            out.push(sample("ab", &[horiz, vert], &mut s));
            let mut s = seed_for("ba", k);
            out.push(sample("ba", &[vert, horiz], &mut s));
        }
        out
    }

    /// How many jittered redraws `misclassifications_weighted`/
    /// `reject_rate_weighted` exercise per label in the tests below; big
    /// enough to be a stable measurement, small enough to keep the
    /// (non-ignored) default tests fast.
    const REDRAW_COUNT: usize = 16;

    #[test]
    fn direction_weight_resolves_constructed_collisions() {
        let set = constructed_set();
        let bad0 = top1_confusions_weighted(&set, 0.0);
        let badw = top1_confusions_weighted(&set, 0.4);
        // The load-bearing assertion: pure $P MUST confuse these (else the
        // fixture is vacuous and proves nothing about the direction weight).
        assert!(
            !bad0.is_empty(),
            "constructed set must collide under pure $P (w=0); got none -> fixture is not cloud-ambiguous"
        );
        // And a moderate direction weight must resolve them completely (or at
        // least strictly fewer). We assert the stronger claim: zero at w=0.4.
        assert!(
            badw.len() < bad0.len(),
            "direction weight must reduce constructed confusions ({} !< {})",
            badw.len(),
            bad0.len()
        );
        assert!(
            badw.is_empty(),
            "moderate direction weight (0.4) must fully resolve the constructed collisions; still-confused: {badw:?}"
        );
    }

    #[test]
    fn shipped_default_resolves_constructed_collisions() {
        // Guards the calibrated default itself (not just an arbitrary sweep
        // value like `direction_weight_resolves_constructed_collisions`
        // above): the shipped `direction_weight` must drive the constructed
        // collisions to zero.
        let w = crate::config::RecognitionConfig::default().direction_weight;
        assert!(w > 0.0, "ships a calibrated non-zero direction weight");

        let constructed = top1_confusions_weighted(&constructed_set(), w);
        assert!(
            constructed.is_empty(),
            "shipped default w={w} must resolve the constructed collisions; still-confused: {constructed:?}"
        );
    }

    /// Exercises the two harness fns that are otherwise only used later on a
    /// real captured `user_templates.ron` (`misclassifications_weighted`,
    /// `reject_rate_weighted`), against the CONSTRUCTED set, so they aren't
    /// left with zero coverage: the shipped default must not INCREASE
    /// jittered-redraw misclassifications, or the live-pipeline
    /// misclassification count, relative to pure $P on the same set.
    #[test]
    fn shipped_default_does_not_regress_jittered_redraws() {
        let cfg = crate::config::RecognitionConfig::default();
        let set = constructed_set();

        let bad_0 = misclassifications_weighted(&set, 0.0, REDRAW_COUNT);
        let bad_w = misclassifications_weighted(&set, cfg.direction_weight, REDRAW_COUNT);
        assert!(
            bad_w <= bad_0,
            "shipped default w={} worsened jittered-redraw misclassifications on the constructed \
             set ({bad_w} > {bad_0}, k={REDRAW_COUNT})",
            cfg.direction_weight
        );

        let (_, misclassified_0) =
            reject_rate_weighted(&set, 0.0, cfg.reject_p, cfg.margin_p, REDRAW_COUNT);
        let (_, misclassified_w) = reject_rate_weighted(
            &set,
            cfg.direction_weight,
            cfg.reject_p,
            cfg.margin_p,
            REDRAW_COUNT,
        );
        assert!(
            misclassified_w <= misclassified_0,
            "shipped default w={} increased live misclassifications under the full gating \
             pipeline on the constructed set ({misclassified_w} > {misclassified_0}, k={REDRAW_COUNT})",
            cfg.direction_weight
        );
    }
}
