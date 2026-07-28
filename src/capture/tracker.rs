use crate::model::{ContactEvent, Phase, RawContact};
use std::collections::HashMap;

pub struct ContactTracker {
    max_x: f32,
    max_y: f32,
    /// currently-down contact id -> last normalized (x, y)
    down: HashMap<u8, (f32, f32)>,
}

impl ContactTracker {
    pub fn new(max_x: u32, max_y: u32) -> Self {
        Self {
            max_x: max_x.max(1) as f32,
            max_y: max_y.max(1) as f32,
            down: HashMap::new(),
        }
    }

    /// Feed one report frame's contacts; emit Down/Move/Up events.
    pub fn update(&mut self, frame: &[RawContact]) -> Vec<ContactEvent> {
        let mut events = Vec::new();
        let mut present = std::collections::HashSet::new();

        for ct in frame {
            if !ct.tip {
                continue; // a contact with tip=false is treated as not-down this frame
            }
            present.insert(ct.id);
            let x = (ct.x as f32 / self.max_x).clamp(0.0, 1.0);
            let y = (ct.y as f32 / self.max_y).clamp(0.0, 1.0);
            let phase = if self.down.contains_key(&ct.id) {
                Phase::Move
            } else {
                Phase::Down
            };
            self.down.insert(ct.id, (x, y));
            events.push(ContactEvent { id: ct.id, x, y, phase });
        }

        // any previously-down id absent (or tip=false) this frame -> Up
        let lifted: Vec<u8> = self
            .down
            .keys()
            .copied()
            .filter(|id| !present.contains(id))
            .collect();
        for id in lifted {
            let (x, y) = self.down.remove(&id).unwrap();
            events.push(ContactEvent { id, x, y, phase: Phase::Up });
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: u8, x: u32, y: u32, tip: bool) -> RawContact {
        RawContact { id, x, y, tip }
    }

    #[test]
    fn first_touch_is_down_then_move_then_up() {
        let mut t = ContactTracker::new(100, 100);
        let d = t.update(&[c(0, 50, 50, true)]);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].phase, Phase::Down);
        assert!((d[0].x - 0.5).abs() < 1e-6 && (d[0].y - 0.5).abs() < 1e-6);

        let m = t.update(&[c(0, 60, 50, true)]);
        assert_eq!(m[0].phase, Phase::Move);

        // tip released (contact absent) -> Up at last position
        let u = t.update(&[]);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].phase, Phase::Up);
        assert!((u[0].x - 0.6).abs() < 1e-6);
    }

    #[test]
    fn tip_false_in_frame_counts_as_up() {
        let mut t = ContactTracker::new(100, 100);
        t.update(&[c(0, 50, 50, true)]);
        let u = t.update(&[c(0, 50, 50, false)]);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].phase, Phase::Up);
    }

    #[test]
    fn contact_id_reuse_produces_two_strokes() {
        let mut t = ContactTracker::new(100, 100);
        assert_eq!(t.update(&[c(0, 10, 10, true)])[0].phase, Phase::Down);
        assert_eq!(t.update(&[])[0].phase, Phase::Up);
        // same id reused for a new touch -> Down again, not Move
        assert_eq!(t.update(&[c(0, 90, 90, true)])[0].phase, Phase::Down);
    }

    #[test]
    fn coords_clamped_to_unit_range() {
        let mut t = ContactTracker::new(100, 100);
        let d = t.update(&[c(0, 250, 250, true)]); // beyond max
        assert!(d[0].x <= 1.0 && d[0].y <= 1.0);
    }
}
