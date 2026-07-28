use super::Mapper;
use crate::config::GameConfig;
use crate::model::{ContactEvent, Phase};
use std::collections::{HashMap, HashSet};

pub(crate) const AXIS_MARGIN: f32 = 0.06;
pub(crate) const SIGN_MARGIN: f32 = 0.03;
pub(crate) const TAP_MAX_MS: u64 = 250;
pub(crate) const TAP_MAX_MOVE: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Zone { Up, Down, Left, Right }

struct Contact {
    zone: Zone,
    down_ms: u64,
    start: (f32, f32),
    max_move: f32,
    sprint: bool,
}

pub struct Dpad {
    cfg: GameConfig,
    contacts: HashMap<u8, Contact>,
    last_tap: Option<(Zone, u64)>, // zone + Up time of the last completed tap
}

impl Dpad {
    pub fn new(cfg: GameConfig) -> Self {
        Self { cfg, contacts: HashMap::new(), last_tap: None }
    }

    fn zone_key(&self, z: Zone) -> u16 {
        let b = &self.cfg.bindings;
        match z {
            Zone::Up => b.up,
            Zone::Down => b.down,
            Zone::Left => b.left,
            Zone::Right => b.right,
        }
    }

    fn union(&self) -> HashSet<u16> {
        let mut k = HashSet::new();
        for c in self.contacts.values() {
            k.insert(self.zone_key(c.zone));
            if c.sprint {
                k.insert(self.cfg.sprint.key);
            }
        }
        k
    }
}

/// Quadrant of (x, y) with per-contact hysteresis against `prev`.
fn zone_of(x: f32, y: f32, prev: Option<Zone>) -> Zone {
    let dx = x - 0.5;
    let dy = y - 0.5;
    let (adx, ady) = (dx.abs(), dy.abs());
    let horizontal = |dx: f32| if dx > 0.0 { Zone::Right } else { Zone::Left };
    let vertical = |dy: f32| if dy < 0.0 { Zone::Up } else { Zone::Down };
    match prev {
        None => if adx >= ady { horizontal(dx) } else { vertical(dy) },
        Some(p @ (Zone::Left | Zone::Right)) => {
            if ady > adx + AXIS_MARGIN {
                vertical(dy)
            } else if p == Zone::Right && dx < -SIGN_MARGIN {
                Zone::Left
            } else if p == Zone::Left && dx > SIGN_MARGIN {
                Zone::Right
            } else {
                p
            }
        }
        Some(p @ (Zone::Up | Zone::Down)) => {
            if adx > ady + AXIS_MARGIN {
                horizontal(dx)
            } else if p == Zone::Up && dy > SIGN_MARGIN {
                Zone::Down
            } else if p == Zone::Down && dy < -SIGN_MARGIN {
                Zone::Up
            } else {
                p
            }
        }
    }
}

impl Mapper for Dpad {
    fn feed(&mut self, ev: &ContactEvent, now_ms: u64) -> HashSet<u16> {
        match ev.phase {
            Phase::Down => {
                let zone = zone_of(ev.x, ev.y, None);
                let sprint = self.cfg.sprint.enabled
                    && matches!(self.last_tap, Some((z, up)) if z == zone
                        && now_ms.saturating_sub(up) <= self.cfg.sprint.double_tap_ms);
                self.contacts.insert(ev.id, Contact {
                    zone,
                    down_ms: now_ms,
                    start: (ev.x, ev.y),
                    max_move: 0.0,
                    sprint,
                });
            }
            Phase::Move => {
                if let Some(c) = self.contacts.get_mut(&ev.id) {
                    c.zone = zone_of(ev.x, ev.y, Some(c.zone));
                    let dx = ev.x - c.start.0;
                    let dy = ev.y - c.start.1;
                    c.max_move = c.max_move.max((dx * dx + dy * dy).sqrt());
                }
            }
            Phase::Up => {
                if let Some(c) = self.contacts.remove(&ev.id) {
                    let held_ms = now_ms.saturating_sub(c.down_ms);
                    if held_ms <= TAP_MAX_MS && c.max_move < TAP_MAX_MOVE {
                        self.last_tap = Some((c.zone, now_ms));
                    }
                }
            }
        }
        self.union()
    }

    fn reset(&mut self) -> HashSet<u16> {
        self.contacts.clear();
        self.last_tap = None;
        HashSet::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    fn keys(vks: &[u16]) -> HashSet<u16> {
        vks.iter().copied().collect()
    }

    const W: u16 = 0x57; const A: u16 = 0x41; const S: u16 = 0x53; const D: u16 = 0x44;

    #[test]
    fn quadrants_map_to_wasd() {
        let mut d = Dpad::new(GameConfig::default());
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0), keys(&[W])); // top
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Up), 0), keys(&[]));
        assert_eq!(d.feed(&ev(0, 0.8, 0.5, Phase::Down), 0), keys(&[D])); // right
        d.feed(&ev(0, 0.8, 0.5, Phase::Up), 0);
        assert_eq!(d.feed(&ev(0, 0.5, 0.8, Phase::Down), 0), keys(&[S])); // bottom
        d.feed(&ev(0, 0.5, 0.8, Phase::Up), 0);
        assert_eq!(d.feed(&ev(0, 0.2, 0.5, Phase::Down), 0), keys(&[A])); // left
    }

    #[test]
    fn two_fingers_chord_two_keys() {
        let mut d = Dpad::new(GameConfig::default());
        d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0);           // top -> W
        assert_eq!(d.feed(&ev(1, 0.8, 0.5, Phase::Down), 0), keys(&[W, D]));
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Up), 0), keys(&[D])); // W finger lifts
        assert_eq!(d.feed(&ev(1, 0.8, 0.5, Phase::Up), 0), keys(&[]));
    }

    #[test]
    fn sliding_across_diagonal_switches_with_hysteresis() {
        let mut d = Dpad::new(GameConfig::default());
        // start clearly in top: dx=0.10, dy=-0.22 -> Up
        assert_eq!(d.feed(&ev(0, 0.60, 0.28, Phase::Down), 0), keys(&[W]));
        // dx=0.18 vs ady=0.15: 0.18 < 0.15+0.06 -> hysteresis keeps Up
        assert_eq!(d.feed(&ev(0, 0.68, 0.35, Phase::Move), 0), keys(&[W]));
        // dx=0.25 vs ady=0.10: 0.25 > 0.16 -> switches Right
        assert_eq!(d.feed(&ev(0, 0.75, 0.40, Phase::Move), 0), keys(&[D]));
    }

    #[test]
    fn double_tap_hold_sprints_when_enabled() {
        let mut cfg = GameConfig::default();
        cfg.sprint.enabled = true; // key 0x10, double_tap_ms 300
        let mut d = Dpad::new(cfg);
        d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0);
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Up), 120), keys(&[])); // tap done
        // re-press same quadrant 180ms later (<= 300) -> sprint hold
        assert_eq!(d.feed(&ev(0, 0.5, 0.25, Phase::Down), 300), keys(&[W, 0x10]));
        assert_eq!(d.feed(&ev(0, 0.5, 0.25, Phase::Up), 900), keys(&[]));
        // too late for another double-tap -> plain W
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Down), 5000), keys(&[W]));
    }

    #[test]
    fn double_tap_does_nothing_when_sprint_disabled() {
        let mut d = Dpad::new(GameConfig::default()); // sprint disabled
        d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0);
        d.feed(&ev(0, 0.5, 0.2, Phase::Up), 100);
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Down), 200), keys(&[W]));
    }

    #[test]
    fn long_press_is_not_a_tap() {
        let mut cfg = GameConfig::default();
        cfg.sprint.enabled = true;
        let mut d = Dpad::new(cfg);
        d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0);
        d.feed(&ev(0, 0.5, 0.2, Phase::Up), 800); // 800ms hold: not a tap
        assert_eq!(d.feed(&ev(0, 0.5, 0.2, Phase::Down), 900), keys(&[W])); // no sprint
    }

    #[test]
    fn reset_releases_everything() {
        let mut d = Dpad::new(GameConfig::default());
        d.feed(&ev(0, 0.5, 0.2, Phase::Down), 0);
        d.feed(&ev(1, 0.8, 0.5, Phase::Down), 0);
        assert_eq!(d.reset(), keys(&[]));
        assert_eq!(d.union(), keys(&[]));
    }
}
