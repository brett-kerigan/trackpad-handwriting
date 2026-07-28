use crate::geom::{bounding_box, centroid, dist, Point};

fn path_length(pts: &[Point]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Resample a path to exactly `n` evenly-spaced points (canonical $1 resample).
pub fn resample(points: &[Point], n: usize) -> Vec<Point> {
    assert!(n >= 2, "n must be >= 2");
    if points.len() < 2 {
        let p = points.first().copied().unwrap_or(Point { x: 0.0, y: 0.0 });
        return vec![p; n];
    }
    let interval = path_length(points) / (n as f32 - 1.0);
    if interval <= f32::EPSILON {
        return vec![points[0]; n];
    }
    let mut work = points.to_vec();
    let mut out = Vec::with_capacity(n);
    out.push(work[0]);
    let mut accumulated = 0.0f32;
    let mut i = 1;
    while i < work.len() {
        let d = dist(work[i - 1], work[i]);
        if accumulated + d >= interval {
            let t = (interval - accumulated) / d;
            let q = Point {
                x: work[i - 1].x + t * (work[i].x - work[i - 1].x),
                y: work[i - 1].y + t * (work[i].y - work[i - 1].y),
            };
            out.push(q);
            work.insert(i, q); // resample continues from the new point
            accumulated = 0.0;
        } else {
            accumulated += d;
        }
        i += 1;
    }
    // floating-point slack: pad/trim to exactly n
    while out.len() < n {
        out.push(*work.last().unwrap());
    }
    out.truncate(n);
    out
}

pub fn translate_to_origin(points: &[Point]) -> Vec<Point> {
    let c = centroid(points);
    points.iter().map(|p| Point { x: p.x - c.x, y: p.y - c.y }).collect()
}

/// Uniform scale to fit `size` on the longest bounding-box side (preserves aspect).
pub fn scale_uniform(points: &[Point], size: f32) -> Vec<Point> {
    let (minx, miny, maxx, maxy) = bounding_box(points);
    let w = maxx - minx;
    let h = maxy - miny;
    let m = w.max(h).max(1e-6); // epsilon guard for pure horizontal/vertical
    let s = size / m;
    points.iter().map(|p| Point { x: p.x * s, y: p.y * s }).collect()
}

/// Rotate points about the origin by `theta_rad`.
pub fn rotate_by(points: &[Point], theta_rad: f32) -> Vec<Point> {
    let (sin, cos) = theta_rad.sin_cos();
    points
        .iter()
        .map(|p| Point { x: p.x * cos - p.y * sin, y: p.x * sin + p.y * cos })
        .collect()
}

/// Average per-point Euclidean distance between two equal-length paths.
pub fn path_distance(a: &[Point], b: &[Point]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return f32::INFINITY;
    }
    let sum: f32 = (0..n).map(|i| dist(a[i], b[i])).sum();
    sum / n as f32
}

fn distance_at_angle(points: &[Point], template: &[Point], theta: f32) -> f32 {
    let rotated = rotate_by(points, theta);
    path_distance(&rotated, template)
}

/// Golden-section search for the minimum path distance over [lo, hi] radians.
pub fn distance_at_best_angle(
    points: &[Point],
    template: &[Point],
    lo: f32,
    hi: f32,
    precision: f32,
) -> f32 {
    const PHI: f32 = 0.618_034; // (sqrt(5) - 1) / 2
    let (mut a, mut b) = (lo, hi);
    let mut x1 = PHI * a + (1.0 - PHI) * b;
    let mut f1 = distance_at_angle(points, template, x1);
    let mut x2 = (1.0 - PHI) * a + PHI * b;
    let mut f2 = distance_at_angle(points, template, x2);
    while (b - a).abs() > precision {
        if f1 < f2 {
            b = x2;
            x2 = x1;
            f2 = f1;
            x1 = PHI * a + (1.0 - PHI) * b;
            f1 = distance_at_angle(points, template, x1);
        } else {
            a = x1;
            x1 = x2;
            f1 = f2;
            x2 = (1.0 - PHI) * a + PHI * b;
            f2 = distance_at_angle(points, template, x2);
        }
    }
    f1.min(f2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn resample_returns_n_points() {
        let line = vec![Point { x: 0.0, y: 0.0 }, Point { x: 10.0, y: 0.0 }];
        let r = resample(&line, 64);
        assert_eq!(r.len(), 64);
        assert!(approx(r[0].x, 0.0));
        assert!(approx(r[63].x, 10.0));
    }

    #[test]
    fn resample_is_evenly_spaced_on_a_line() {
        let line = vec![Point { x: 0.0, y: 0.0 }, Point { x: 63.0, y: 0.0 }];
        let r = resample(&line, 64);
        // spacing should be ~1.0 between consecutive points
        for w in r.windows(2) {
            assert!(approx(dist(w[0], w[1]), 1.0));
        }
    }

    #[test]
    fn translate_to_origin_centers_centroid() {
        let pts = vec![Point { x: 2.0, y: 2.0 }, Point { x: 4.0, y: 4.0 }];
        let t = translate_to_origin(&pts);
        let c = centroid(&t);
        assert!(approx(c.x, 0.0) && approx(c.y, 0.0));
    }

    #[test]
    fn scale_uniform_preserves_aspect() {
        // a 2-wide, 1-tall shape scaled to size 250 -> width 250, height 125
        let pts = vec![Point { x: 0.0, y: 0.0 }, Point { x: 2.0, y: 1.0 }];
        let s = scale_uniform(&pts, 250.0);
        let (minx, miny, maxx, maxy) = bounding_box(&s);
        assert!(approx(maxx - minx, 250.0));
        assert!(approx(maxy - miny, 125.0));
    }

    #[test]
    fn rotate_by_90_degrees() {
        let pts = vec![Point { x: 1.0, y: 0.0 }];
        let r = rotate_by(&pts, std::f32::consts::FRAC_PI_2);
        assert!(approx(r[0].x, 0.0) && approx(r[0].y, 1.0));
    }

    #[test]
    fn path_distance_zero_for_identical() {
        let a = vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }];
        assert!(approx(path_distance(&a, &a), 0.0));
    }

    #[test]
    fn best_angle_finds_alignment() {
        // identical shapes -> best distance ~0 within the search window.
        // Use unit-magnitude points: path distance scales with coordinate
        // magnitude, so (10,0)/(0,10) would give d ≈ 0.034 and fail < 1e-2.
        let a = vec![Point { x: 1.0, y: 0.0 }, Point { x: 0.0, y: 1.0 }];
        let d = distance_at_best_angle(&a, &a, -0.26, 0.26, 0.035);
        assert!(d < 1e-2); // verified d ≈ 0.0034
    }
}
