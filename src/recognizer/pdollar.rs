use crate::geom::{bounding_box, centroid, dist, Point};
use crate::model::{Candidate, Gesture};

pub const N_P: usize = 32;

fn path_len(pts: &[Point]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Resample a multi-stroke gesture to `n` points total, allocating along the
/// concatenated within-stroke path length, WITHOUT bridging pen-up gaps.
fn resample_gesture(g: &Gesture, n: usize) -> Vec<Point> {
    let total: f32 = g.strokes.iter().map(|s| path_len(&s.points)).sum();
    let flat: Vec<Point> = g.strokes.iter().flat_map(|s| s.points.iter().copied()).collect();
    if flat.is_empty() {
        return vec![Point { x: 0.0, y: 0.0 }; n.max(1)];
    }
    if total <= f32::EPSILON || n < 2 {
        let mut pts = flat;
        while pts.len() < n { pts.push(*pts.last().unwrap()); }
        pts.truncate(n);
        return pts;
    }
    let interval = total / (n as f32 - 1.0);
    let mut out: Vec<Point> = Vec::with_capacity(n);
    out.push(flat[0]);
    let mut dacc = 0.0f32;
    for s in &g.strokes {
        if s.points.len() < 2 {
            continue;
        }
        let mut pts = s.points.clone();
        let mut i = 1;
        while i < pts.len() {
            let d = dist(pts[i - 1], pts[i]);
            if dacc + d >= interval {
                let t = (interval - dacc) / d;
                let q = Point {
                    x: pts[i - 1].x + t * (pts[i].x - pts[i - 1].x),
                    y: pts[i - 1].y + t * (pts[i].y - pts[i - 1].y),
                };
                out.push(q);
                pts.insert(i, q);
                dacc = 0.0;
            } else {
                dacc += d;
            }
            i += 1;
        }
        dacc = 0.0; // stroke boundary: do not bridge the gap
    }
    while out.len() < n { out.push(*out.last().unwrap()); }
    out.truncate(n);
    out
}

fn scale_uniform(pts: &[Point]) -> Vec<Point> {
    let (minx, miny, maxx, maxy) = bounding_box(pts);
    let m = (maxx - minx).max(maxy - miny).max(1e-6);
    pts.iter().map(|p| Point { x: p.x / m, y: p.y / m }).collect()
}

fn translate_to_origin(pts: &[Point]) -> Vec<Point> {
    let c = centroid(pts);
    pts.iter().map(|p| Point { x: p.x - c.x, y: p.y - c.y }).collect()
}

fn normalize(g: &Gesture, n: usize) -> Vec<Point> {
    translate_to_origin(&scale_uniform(&resample_gesture(g, n)))
}

/// Greedy weighted matching cost from `pts` onto `tmpl` starting at `start`.
fn cloud_distance(pts: &[Point], tmpl: &[Point], start: usize) -> f32 {
    let n = pts.len();
    let mut matched = vec![false; n];
    let mut sum = 0.0f32;
    let mut i = start;
    loop {
        let mut min = f32::INFINITY;
        let mut index = 0usize;
        for j in 0..n {
            if !matched[j] {
                let d = dist(pts[i], tmpl[j]);
                if d < min {
                    min = d;
                    index = j;
                }
            }
        }
        matched[index] = true;
        let weight = 1.0 - (((i + n - start) % n) as f32) / (n as f32);
        sum += weight * min;
        i = (i + 1) % n;
        if i == start {
            break;
        }
    }
    sum
}

fn greedy_cloud_match(a: &[Point], b: &[Point]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return f32::INFINITY;
    }
    let step = (n as f32).sqrt().floor().max(1.0) as usize;
    let mut min = f32::INFINITY;
    let mut i = 0;
    while i < n {
        min = min.min(cloud_distance(a, b, i)).min(cloud_distance(b, a, i));
        i += step;
    }
    min
}

struct PTemplate {
    label: String,
    points: Vec<Point>,
}

/// A normalized cloud for the first `k` strokes of some multi-stroke
/// template, so a still-in-progress gesture with `k` strokes so far can be
/// compared against "things that plausibly keep going" instead of only
/// against complete templates. Only built for templates with more than one
/// stroke (a 1-stroke template has no shorter prefix to wait for).
struct PrefixCloud {
    k: usize,
    points: Vec<Point>,
}

#[derive(Default)]
pub struct DollarP {
    templates: Vec<PTemplate>,
    prefixes: Vec<PrefixCloud>,
}

impl DollarP {
    pub fn new() -> Self {
        Self { templates: Vec::new(), prefixes: Vec::new() }
    }

    pub fn add(&mut self, label: String, gesture: &Gesture) {
        let n = gesture.strokes.len();
        self.templates.push(PTemplate { label, points: normalize(gesture, N_P) });
        // Every prefix length shorter than the full template is a point at
        // which the pen could plausibly still be mid-letter -- e.g. for a
        // 2-stroke "i", k=1 is "just the bar, dot still to come".
        for k in 1..n {
            let partial = Gesture { strokes: gesture.strokes[..k].to_vec() };
            self.prefixes.push(PrefixCloud { k, points: normalize(&partial, N_P) });
        }
    }

    pub fn len(&self) -> usize {
        self.templates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Distinct labels, in first-seen order.
    pub fn labels(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.templates
            .iter()
            .filter(|t| seen.insert(t.label.clone()))
            .map(|t| t.label.clone())
            .collect()
    }

    pub fn from_samples(samples: &[(String, Gesture)]) -> Self {
        let mut rec = Self::new();
        for (label, g) in samples {
            rec.add(label.clone(), g);
        }
        rec
    }

    pub fn recognize(&self, gesture: &Gesture) -> Vec<Candidate> {
        self.recognize_weighted(gesture, 0.0)
    }

    /// Like `recognize`, but blends the $P cloud score with the ordered
    /// `direction_score` at weight `w` in [0,1]: `final = (1-w)*p + w*dir`.
    /// `w == 0.0` short-circuits to the exact pure-$P score (the no-regression
    /// guarantee); higher `w` makes stroke order/direction increasingly decisive.
    pub fn recognize_weighted(&self, gesture: &Gesture, direction_weight: f32) -> Vec<Candidate> {
        if self.templates.is_empty() {
            return vec![];
        }
        let cand = normalize(gesture, N_P);
        let w = direction_weight.clamp(0.0, 1.0);
        let mut scored: Vec<Candidate> = self
            .templates
            .iter()
            .map(|t| {
                let p = 1.0 / (1.0 + greedy_cloud_match(&cand, &t.points));
                let score = if w == 0.0 {
                    p
                } else {
                    let dir = crate::recognizer::direction::direction_score(&cand, &t.points);
                    (1.0 - w) * p + w * dir
                };
                Candidate { label: t.label.clone(), score }
            })
            .collect();
        scored.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut seen = std::collections::HashSet::new();
        scored.retain(|c| seen.insert(c.label.clone()));
        scored
    }

    /// Whether `partial` (the strokes of an in-progress character, drawn so
    /// far) plausibly begins some trained template with more strokes than
    /// it currently has -- i.e. whether the pen should be given extra time
    /// before finalizing instead of cutting the letter short. Scores
    /// `partial` against every prefix cloud recorded at the same stroke
    /// count via the identical normalize/greedy-cloud-match/score path
    /// `recognize` uses, so "plausible" means the same thing here as
    /// "a good candidate" does there. Returns `false` when no template has
    /// a prefix at this stroke count (including when `partial` is empty).
    pub fn prefix_plausible(&self, partial: &Gesture, min_score: f32) -> bool {
        let k = partial.strokes.len();
        let cand = normalize(partial, N_P);
        self.prefixes
            .iter()
            .filter(|p| p.k == k)
            .map(|p| {
                let d = greedy_cloud_match(&cand, &p.points);
                1.0 / (1.0 + d) // same score formula as recognize()
            })
            .fold(f32::NEG_INFINITY, f32::max)
            >= min_score
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Stroke;

    fn stroke(pts: &[(f32, f32)]) -> Stroke {
        Stroke { points: pts.iter().map(|&(x, y)| Point { x, y }).collect() }
    }

    #[test]
    fn recognizes_its_own_template_best() {
        // 't' as two strokes: vertical bar + horizontal cross
        let t = Gesture { strokes: vec![
            stroke(&[(0.5, 0.0), (0.5, 1.0)]),
            stroke(&[(0.2, 0.3), (0.8, 0.3)]),
        ]};
        // 'o' as one loop
        let o = Gesture { strokes: vec![
            stroke(&[(0.5,0.0),(0.9,0.5),(0.5,1.0),(0.1,0.5),(0.5,0.0)]),
        ]};
        let mut rec = DollarP::new();
        rec.add("t".to_string(), &t);
        rec.add("o".to_string(), &o);
        // a noisy redraw of t should rank 't' first
        let t2 = Gesture { strokes: vec![
            stroke(&[(0.52, 0.02), (0.49, 1.01)]),
            stroke(&[(0.18, 0.32), (0.83, 0.29)]),
        ]};
        let out = rec.recognize(&t2);
        assert_eq!(out[0].label, "t");
    }

    #[test]
    fn stroke_order_independent() {
        // same 't' but cross drawn BEFORE the bar
        let t = Gesture { strokes: vec![
            stroke(&[(0.5, 0.0), (0.5, 1.0)]),
            stroke(&[(0.2, 0.3), (0.8, 0.3)]),
        ]};
        let mut rec = DollarP::new();
        rec.add("t".to_string(), &t);
        rec.add("o".to_string(), &Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.9,0.5),(0.5,1.0),(0.1,0.5),(0.5,0.0)])] });
        let t_reordered = Gesture { strokes: vec![
            stroke(&[(0.2, 0.3), (0.8, 0.3)]),   // cross first
            stroke(&[(0.5, 0.0), (0.5, 1.0)]),   // bar second
        ]};
        assert_eq!(rec.recognize(&t_reordered)[0].label, "t");
    }

    #[test]
    fn empty_recognizer_returns_empty() {
        let rec = DollarP::new();
        assert!(rec.recognize(&Gesture { strokes: vec![stroke(&[(0.0,0.0),(1.0,1.0)])] }).is_empty());
    }

    #[test]
    fn dedupes_to_one_candidate_per_label() {
        let g = Gesture { strokes: vec![stroke(&[(0.0,0.0),(0.0,1.0)])] };
        let mut rec = DollarP::new();
        rec.add("l".to_string(), &g);
        rec.add("l".to_string(), &Gesture { strokes: vec![stroke(&[(0.01,0.0),(0.0,1.0)])] }); // 2nd sample
        let out = rec.recognize(&g);
        assert_eq!(out.iter().filter(|c| c.label == "l").count(), 1);
        assert_eq!(rec.labels(), vec!["l".to_string()]);
    }

    // Recognizer used by the prefix_plausible tests below: a 1-stroke
    // vertical bar labelled "l", and a 2-stroke "i" (the same vertical bar
    // as its first stroke, plus a short separate dot stroke above it).
    fn rec_l_and_i() -> DollarP {
        let l = Gesture { strokes: vec![stroke(&[(0.5, 0.3), (0.5, 1.0)])] };
        let i = Gesture { strokes: vec![
            stroke(&[(0.5, 0.3), (0.5, 1.0)]),   // bar (same shape as "l")
            stroke(&[(0.5, 0.0), (0.51, 0.02)]), // dot, short stroke above the bar
        ]};
        let mut rec = DollarP::new();
        rec.add("l".to_string(), &l);
        rec.add("i".to_string(), &i);
        rec
    }

    #[test]
    fn prefix_plausible_true_when_partial_begins_a_longer_template() {
        let rec = rec_l_and_i();
        // A lone vertical-bar partial: matches the first stroke of the
        // 2-stroke "i" almost exactly, so it plausibly begins that letter.
        let partial = Gesture { strokes: vec![stroke(&[(0.5, 0.3), (0.5, 1.0)])] };
        assert!(rec.prefix_plausible(&partial, 0.75));
    }

    #[test]
    fn prefix_plausible_false_for_dissimilar_partial() {
        let rec = rec_l_and_i();
        // A horizontal zigzag ("m"-like) is nothing like the vertical-bar
        // prefix of "i" -- should not plausibly continue into it.
        let zigzag = Gesture { strokes: vec![
            stroke(&[(0.0, 0.5), (0.25, 0.0), (0.5, 0.5), (0.75, 0.0), (1.0, 0.5)]),
        ]};
        assert!(!rec.prefix_plausible(&zigzag, 0.75));
    }

    #[test]
    fn prefix_plausible_false_when_no_template_has_more_strokes() {
        let rec = rec_l_and_i();
        // The full 2-stroke "i" itself as the "partial": no template has 3+
        // strokes, so there is no k=2 prefix cloud to match against.
        let full_i = Gesture { strokes: vec![
            stroke(&[(0.5, 0.3), (0.5, 1.0)]),
            stroke(&[(0.5, 0.0), (0.51, 0.02)]),
        ]};
        assert!(!rec.prefix_plausible(&full_i, 0.75));
    }

    #[test]
    fn w_zero_matches_plain_recognize() {
        // The safety guarantee: blend at w=0 is byte-identical to recognize().
        let mut rec = DollarP::new();
        rec.add("t".into(), &Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.5,1.0)]), stroke(&[(0.2,0.3),(0.8,0.3)])] });
        rec.add("o".into(), &Gesture { strokes: vec![stroke(&[(0.5,0.0),(0.9,0.5),(0.5,1.0),(0.1,0.5),(0.5,0.0)])] });
        let q = Gesture { strokes: vec![stroke(&[(0.52,0.02),(0.49,1.01)]), stroke(&[(0.18,0.32),(0.83,0.29)])] };
        assert_eq!(rec.recognize(&q), rec.recognize_weighted(&q, 0.0));
    }

    #[test]
    fn direction_weight_separates_a_reversed_path() {
        // Two labels with the SAME point cloud but opposite draw direction: at w>0
        // the query (drawn in x's direction) must prefer x over its reverse y.
        let fwd = Gesture { strokes: vec![stroke(&[(0.1,0.1),(0.9,0.9)])] };
        let rev = Gesture { strokes: vec![stroke(&[(0.9,0.9),(0.1,0.1)])] };
        let mut rec = DollarP::new();
        rec.add("fwd".into(), &fwd);
        rec.add("rev".into(), &rev);
        // Pure $P: cloud-identical -> tie/ambiguous. With direction weight: fwd wins.
        let out = rec.recognize_weighted(&fwd, 0.6);
        assert_eq!(out[0].label, "fwd", "direction weight must break the tie toward the same-direction template");
    }
}
