#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub fn dist(a: Point, b: Point) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

pub fn centroid(pts: &[Point]) -> Point {
    let n = pts.len().max(1) as f32;
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |(ax, ay), p| (ax + p.x, ay + p.y));
    Point { x: sx / n, y: sy / n }
}

pub fn bounding_box(pts: &[Point]) -> (f32, f32, f32, f32) {
    let mut minx = f32::INFINITY;
    let mut miny = f32::INFINITY;
    let mut maxx = f32::NEG_INFINITY;
    let mut maxy = f32::NEG_INFINITY;
    for p in pts {
        minx = minx.min(p.x);
        miny = miny.min(p.y);
        maxx = maxx.max(p.x);
        maxy = maxy.max(p.y);
    }
    (minx, miny, maxx, maxy)
}

/// Largest rect of `aspect` (w/h) fitting inside (cw, ch), centered.
/// Returns (x, y, w, h) with x/y the top-left offset.
pub fn letterbox(cw: f32, ch: f32, aspect: f32) -> (f32, f32, f32, f32) {
    let mut w = cw;
    let mut h = cw / aspect;
    if h > ch {
        h = ch;
        w = ch * aspect;
    }
    let x = (cw - w) / 2.0;
    let y = (ch - h) / 2.0;
    (x, y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dist_pythagorean() {
        let d = dist(Point { x: 0.0, y: 0.0 }, Point { x: 3.0, y: 4.0 });
        assert!((d - 5.0).abs() < 1e-6);
    }

    #[test]
    fn centroid_of_square() {
        let pts = [
            Point { x: 0.0, y: 0.0 },
            Point { x: 2.0, y: 0.0 },
            Point { x: 2.0, y: 2.0 },
            Point { x: 0.0, y: 2.0 },
        ];
        assert_eq!(centroid(&pts), Point { x: 1.0, y: 1.0 });
    }

    #[test]
    fn bounding_box_spans_extremes() {
        let pts = [Point { x: -1.0, y: 5.0 }, Point { x: 3.0, y: -2.0 }];
        assert_eq!(bounding_box(&pts), (-1.0, -2.0, 3.0, 5.0));
    }

    #[test]
    fn letterbox_wide_canvas_is_height_bound() {
        // canvas 100x100, content aspect 2.0 (wide) -> width 100, height 50, centered
        let (x, y, w, h) = letterbox(100.0, 100.0, 2.0);
        assert!((w - 100.0).abs() < 1e-3);
        assert!((h - 50.0).abs() < 1e-3);
        assert!((x - 0.0).abs() < 1e-3);
        assert!((y - 25.0).abs() < 1e-3);
    }
}
