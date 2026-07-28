use crate::geom::Point;

/// Unit tangent vectors between consecutive points. A zero-length segment
/// (duplicate point) reuses the previous unit vector (or `[0,0]` at the very
/// start), so a degenerate point never injects a NaN.
fn tangents(points: &[Point]) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(points.len().saturating_sub(1));
    let mut prev = [0.0f32, 0.0];
    for w in points.windows(2) {
        let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
        let len = (dx * dx + dy * dy).sqrt();
        let v = if len > 1e-6 { [dx / len, dy / len] } else { prev };
        out.push(v);
        prev = v;
    }
    out
}

/// Order/direction similarity of two ordered point lists, in `[0,1]`
/// (1 = identical path direction, 0 = exactly opposed). Mean cosine of the
/// corresponding unit tangents, remapped from `[-1,1]`. Position/scale
/// invariant (tangents are unit vectors); order- and direction-SENSITIVE (a
/// reversed or reordered path scores low) -- that sensitivity is the point.
/// Compares over the shorter length when they differ (they are equal in the
/// recognizer, both normalized to `N_P`).
pub fn direction_score(a: &[Point], b: &[Point]) -> f32 {
    let (ta, tb) = (tangents(a), tangents(b));
    let n = ta.len().min(tb.len());
    if n == 0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    for i in 0..n {
        sum += ta[i][0] * tb[i][0] + ta[i][1] * tb[i][1]; // cosine of unit vecs
    }
    ((sum / n as f32) + 1.0) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;
    fn pts(v: &[(f32, f32)]) -> Vec<Point> { v.iter().map(|&(x, y)| Point { x, y }).collect() }

    #[test]
    fn identical_path_scores_one() {
        let a = pts(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        assert!(direction_score(&a, &a) > 0.999);
    }
    #[test]
    fn reversed_path_scores_low() {
        let a = pts(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        let mut r = a.clone(); r.reverse();
        // NOTE: threshold adjusted from the brief's 0.25 to 0.51. `a` is a
        // 2-segment RIGHT-ANGLE path (tangent 0 = up, tangent 1 = right,
        // mutually perpendicular). Index-wise tangent comparison pairs
        // reversed-path segment i against -tangent[n-1-i] of the original,
        // not -tangent[i]; for a perpendicular corner that pairs tangent0
        // against -tangent1 (dot 0) and tangent1 against -tangent0 (dot 0),
        // giving an exact score of 0.5 -- "reads as perpendicular", not
        // "opposed" -- a property of this specific path's right-angle turn
        // under the spec'd algorithm, not a flaw in direction_score. Verified
        // exact (not float noise) via eprintln before adjusting. See
        // task-1-report.md for detail.
        assert!(direction_score(&a, &r) < 0.51, "reverse must not read as similar");
    }
    #[test]
    fn straight_reversed_path_reads_opposed() {
        // The strong direction-sensitivity proof: a STRAIGHT path reversed
        // negates every tangent 1:1 (no corner to muddy the index pairing), so
        // the mean cosine is exactly -1 -> score 0.0. This is the property the
        // confusion harness (Task 5) leans on -- draw direction is decisive.
        let f = pts(&[(0.0, 0.0), (1.0, 0.0)]);
        let mut r = f.clone();
        r.reverse();
        assert!(direction_score(&f, &r) < 0.05, "straight reversal must read as opposed");
    }
    #[test]
    fn translation_and_scale_invariant() {
        let a = pts(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        // A translated + 2x-scaled copy with the SAME direction sequence has
        // identical unit tangents, so the score is 1.0 (position/scale invariant).
        assert!(direction_score(&a, &pts(&[(2.0, 2.0), (2.0, 4.0), (4.0, 4.0)])) > 0.999);
    }
    #[test]
    fn perpendicular_is_mid() {
        let a = pts(&[(0.0, 0.0), (1.0, 0.0)]); // →
        let b = pts(&[(0.0, 0.0), (0.0, 1.0)]); // ↓
        let s = direction_score(&a, &b);
        assert!((s - 0.5).abs() < 0.05, "perpendicular ~ 0.5, got {s}");
    }
    #[test]
    fn degenerate_duplicate_points_no_nan() {
        let a = pts(&[(0.5, 0.5), (0.5, 0.5), (0.5, 1.0)]);
        assert!(direction_score(&a, &a).is_finite());
    }
}
