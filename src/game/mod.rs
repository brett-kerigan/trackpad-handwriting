pub mod joystick;
pub mod dpad;

use crate::config::{ControlStyle, DirectionKeys, GameConfig};
use crate::model::ContactEvent;
use std::collections::HashSet;

/// Turns the contact stream into the set of keys that must be held right now.
pub trait Mapper: Send {
    /// Feed one event; returns the complete required held-key set.
    fn feed(&mut self, ev: &ContactEvent, now_ms: u64) -> HashSet<u16>;
    /// Drop all state (mode exit); returns the empty set.
    fn reset(&mut self) -> HashSet<u16>;
}

pub fn make_mapper(cfg: &GameConfig) -> Box<dyn Mapper> {
    match cfg.style {
        ControlStyle::Joystick => Box::new(joystick::Joystick::new(cfg.clone())),
        ControlStyle::Dpad => Box::new(dpad::Dpad::new(cfg.clone())),
    }
}

/// 8-way sector -> held direction keys. 0 = right, counter-clockwise.
pub(crate) fn sector_keys(sector: u8, b: &DirectionKeys) -> HashSet<u16> {
    let mut k = HashSet::new();
    match sector {
        0 => { k.insert(b.right); }
        1 => { k.insert(b.up); k.insert(b.right); }
        2 => { k.insert(b.up); }
        3 => { k.insert(b.up); k.insert(b.left); }
        4 => { k.insert(b.left); }
        5 => { k.insert(b.down); k.insert(b.left); }
        6 => { k.insert(b.down); }
        7 => { k.insert(b.down); k.insert(b.right); }
        _ => {}
    }
    k
}
