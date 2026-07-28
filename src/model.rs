use crate::geom::Point;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// One finger contact straight off the HID parser (raw integer coords).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawContact {
    pub id: u8,
    pub x: u32,
    pub y: u32,
    pub tip: bool,
}

/// A normalized contact event (coords in 0.0..=1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactEvent {
    pub id: u8,
    pub x: f32,
    pub y: f32,
    pub phase: Phase,
}

/// One completed pen stroke (normalized points, in draw order).
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub points: Vec<Point>,
}

/// A multi-stroke character: one or more pen strokes drawn before a pause.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gesture {
    pub strokes: Vec<Stroke>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub label: String,
    pub score: f32,
}

pub trait Recognizer {
    fn recognize(&self, stroke: &Stroke) -> Vec<Candidate>;
}

/// Result of classifying a ranked candidate list.
#[derive(Clone, Debug, PartialEq)]
pub enum Recognition {
    Letter { label: String, candidates: Vec<Candidate> },
    Unsure { candidates: Vec<Candidate> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_event_is_copy() {
        let e = ContactEvent { id: 1, x: 0.5, y: 0.5, phase: Phase::Down };
        let e2 = e; // Copy
        assert_eq!(e, e2);
    }
}
