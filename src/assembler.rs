use crate::geom::Point;
use crate::model::{ContactEvent, Phase, Stroke};

pub struct StrokeAssembler {
    pen: Option<u8>,
    points: Vec<Point>,
}

impl Default for StrokeAssembler {
    fn default() -> Self {
        Self::new()
    }
}

impl StrokeAssembler {
    pub fn new() -> Self {
        Self { pen: None, points: Vec::new() }
    }

    /// Feed one event. Returns Some(Stroke) when the pen finger lifts.
    pub fn feed(&mut self, ev: &ContactEvent) -> Option<Stroke> {
        match ev.phase {
            Phase::Down => {
                if self.pen.is_none() {
                    self.pen = Some(ev.id);
                    self.points.clear();
                    self.points.push(Point { x: ev.x, y: ev.y });
                }
                None
            }
            Phase::Move => {
                if self.pen == Some(ev.id) {
                    self.points.push(Point { x: ev.x, y: ev.y });
                }
                None
            }
            Phase::Up => {
                if self.pen == Some(ev.id) {
                    self.pen = None;
                    if self.points.len() >= 2 {
                        self.points.push(Point { x: ev.x, y: ev.y });
                        let pts = std::mem::take(&mut self.points);
                        return Some(Stroke { points: pts });
                    }
                    self.points.clear(); // too short — reset for next stroke
                }
                None
            }
        }
    }

    pub fn in_progress(&self) -> &[Point] {
        &self.points
    }

    /// Abandon the in-progress stroke without emitting it.
    pub fn reset(&mut self) {
        self.pen = None;
        self.points.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    #[test]
    fn single_finger_yields_one_stroke_on_lift() {
        let mut a = StrokeAssembler::new();
        assert!(a.feed(&ev(0, 0.0, 0.0, Phase::Down)).is_none());
        assert!(a.feed(&ev(0, 0.5, 0.5, Phase::Move)).is_none());
        let s = a.feed(&ev(0, 1.0, 1.0, Phase::Up)).expect("stroke on lift");
        assert_eq!(s.points.len(), 3);
        assert_eq!(s.points[2], Point { x: 1.0, y: 1.0 });
    }

    #[test]
    fn second_finger_is_ignored() {
        let mut a = StrokeAssembler::new();
        a.feed(&ev(0, 0.0, 0.0, Phase::Down));
        // a second finger touches mid-stroke -> ignored
        assert!(a.feed(&ev(1, 0.2, 0.2, Phase::Down)).is_none());
        assert!(a.feed(&ev(1, 0.3, 0.3, Phase::Move)).is_none());
        a.feed(&ev(0, 0.5, 0.5, Phase::Move));
        let s = a.feed(&ev(0, 0.6, 0.6, Phase::Up)).expect("pen-0 stroke");
        // only pen-0's points: down(0,0), move(0.5), up(0.6)
        assert_eq!(s.points.len(), 3);
        assert_eq!(s.points[1], Point { x: 0.5, y: 0.5 });
    }

    #[test]
    fn lifting_second_finger_does_not_emit() {
        let mut a = StrokeAssembler::new();
        a.feed(&ev(0, 0.0, 0.0, Phase::Down));
        a.feed(&ev(1, 0.2, 0.2, Phase::Down));
        assert!(a.feed(&ev(1, 0.2, 0.2, Phase::Up)).is_none());
    }

    #[test]
    fn too_short_stroke_is_dropped() {
        let mut a = StrokeAssembler::new();
        a.feed(&ev(0, 0.0, 0.0, Phase::Down));
        // immediate lift, only 1 point -> no stroke
        assert!(a.feed(&ev(0, 0.0, 0.0, Phase::Up)).is_none());
    }

    #[test]
    fn in_progress_exposes_live_points() {
        let mut a = StrokeAssembler::new();
        a.feed(&ev(0, 0.0, 0.0, Phase::Down));
        a.feed(&ev(0, 0.5, 0.5, Phase::Move));
        assert_eq!(a.in_progress().len(), 2);
    }

    #[test]
    fn reset_discards_in_progress_stroke() {
        let mut a = StrokeAssembler::new();
        a.feed(&ev(0, 0.0, 0.0, Phase::Down));
        a.feed(&ev(0, 0.5, 0.5, Phase::Move));
        assert_eq!(a.in_progress().len(), 2);
        a.reset();
        assert!(a.in_progress().is_empty());
        // after reset, the lift of the old pen emits nothing
        assert!(a.feed(&ev(0, 0.6, 0.6, Phase::Up)).is_none());
    }
}
