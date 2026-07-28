use super::{sector_keys, Mapper};
use crate::config::GameConfig;
use crate::geom::Point;
use crate::model::{ContactEvent, Phase};
use std::collections::HashSet;

pub struct Joystick {
    cfg: GameConfig,
    primary: Option<u8>,
    origin: Option<Point>,
    sector: Option<u8>,
    out_of_dead_zone: bool,
    sprinting: bool,
}

impl Joystick {
    pub fn new(cfg: GameConfig) -> Self {
        Self { cfg, primary: None, origin: None, sector: None, out_of_dead_zone: false, sprinting: false }
    }
}

impl Mapper for Joystick {
    fn feed(&mut self, ev: &ContactEvent, _now_ms: u64) -> HashSet<u16> {
        match ev.phase {
            Phase::Down if self.primary.is_none() => {
                self.primary = Some(ev.id);
                self.origin = Some(Point { x: ev.x, y: ev.y });
                self.sector = None;
                self.out_of_dead_zone = false;
                self.sprinting = false;
            }
            Phase::Up if self.primary == Some(ev.id) => {
                return self.reset();
            }
            _ if self.primary != Some(ev.id) => return self.current_keys(),
            _ => {}
        }
        let (Some(origin), Some(_)) = (self.origin, self.primary) else {
            return HashSet::new();
        };
        let dx = ev.x - origin.x;
        let dy = ev.y - origin.y;
        let r = (dx * dx + dy * dy).sqrt();

        // dead zone with re-entry hysteresis
        let dz = self.cfg.dead_zone;
        if self.out_of_dead_zone {
            if r < dz * 0.7 {
                self.out_of_dead_zone = false;
                self.sector = None;
            }
        } else if r >= dz {
            self.out_of_dead_zone = true;
        }
        if !self.out_of_dead_zone {
            self.sprinting = false;
            return HashSet::new();
        }

        // 8-way sector with angular hysteresis
        let angle = (-dy).atan2(dx).to_degrees().rem_euclid(360.0);
        let raw_sector = ((((angle + 22.5) / 45.0).floor() as i32) % 8 + 8) % 8;
        let raw_sector = raw_sector as u8;
        self.sector = match self.sector {
            None => Some(raw_sector),
            Some(cur) => {
                let center = cur as f32 * 45.0;
                let mut delta = (angle - center).abs();
                if delta > 180.0 { delta = 360.0 - delta; }
                if delta > 22.5 + self.cfg.hysteresis_deg { Some(raw_sector) } else { Some(cur) }
            }
        };

        // sprint ring with hysteresis
        if self.cfg.sprint.enabled {
            let ring = self.cfg.sprint.ring_radius;
            if self.sprinting {
                if r < ring * 0.85 { self.sprinting = false; }
            } else if r >= ring {
                self.sprinting = true;
            }
        }
        self.current_keys()
    }

    fn reset(&mut self) -> HashSet<u16> {
        self.primary = None;
        self.origin = None;
        self.sector = None;
        self.out_of_dead_zone = false;
        self.sprinting = false;
        HashSet::new()
    }
}

impl Joystick {
    fn current_keys(&self) -> HashSet<u16> {
        let mut k = match self.sector {
            Some(s) if self.out_of_dead_zone => sector_keys(s, &self.cfg.bindings),
            _ => HashSet::new(),
        };
        if self.sprinting {
            k.insert(self.cfg.sprint.key);
        }
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: u8, x: f32, y: f32, phase: Phase) -> ContactEvent {
        ContactEvent { id, x, y, phase }
    }

    fn joy() -> Joystick {
        Joystick::new(GameConfig::default()) // dead_zone 0.08, hyst 10°, WASD, sprint off
    }

    fn keys(vks: &[u16]) -> HashSet<u16> {
        vks.iter().copied().collect()
    }

    const W: u16 = 0x57; const A: u16 = 0x41; const S: u16 = 0x53; const D: u16 = 0x44;

    #[test]
    fn inside_dead_zone_holds_nothing() {
        let mut j = joy();
        assert!(j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0).is_empty());
        assert!(j.feed(&ev(0, 0.52, 0.5, Phase::Move), 0).is_empty()); // r=0.02 < 0.08
    }

    #[test]
    fn drag_up_holds_w_and_lift_releases() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        assert_eq!(j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0), keys(&[W])); // up = -y
        assert!(j.feed(&ev(0, 0.5, 0.3, Phase::Up), 0).is_empty());
    }

    #[test]
    fn diagonal_holds_two_keys() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        assert_eq!(j.feed(&ev(0, 0.65, 0.35, Phase::Move), 0), keys(&[W, D])); // up-right
    }

    #[test]
    fn circle_walks_the_sectors_without_lifting() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        assert_eq!(j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0), keys(&[W]));
        assert_eq!(j.feed(&ev(0, 0.7, 0.5, Phase::Move), 0), keys(&[D]));
        assert_eq!(j.feed(&ev(0, 0.5, 0.7, Phase::Move), 0), keys(&[S]));
        assert_eq!(j.feed(&ev(0, 0.3, 0.5, Phase::Move), 0), keys(&[A]));
    }

    #[test]
    fn sector_boundary_needs_hysteresis_to_switch() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0); // squarely W (90°)
        // 60° is inside the W+D sector (22.5..67.5), but only 30° from W's
        // center (90°): 30 < 22.5 + 10 hysteresis -> stays W
        let x = 0.5 + 0.2 * (60f32.to_radians()).cos();
        let y = 0.5 - 0.2 * (60f32.to_radians()).sin();
        assert_eq!(j.feed(&ev(0, x, y, Phase::Move), 0), keys(&[W]));
        // 55° is 35° from W's center: 35 > 32.5 -> switches to W+D
        let x = 0.5 + 0.2 * (55f32.to_radians()).cos();
        let y = 0.5 - 0.2 * (55f32.to_radians()).sin();
        assert_eq!(j.feed(&ev(0, x, y, Phase::Move), 0), keys(&[W, D]));
    }

    #[test]
    fn dead_zone_reentry_uses_inner_radius() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0); // out (r=0.2)
        // r=0.07 is < dead_zone 0.08 but > 0.7*0.08=0.056 -> still held (hysteresis)
        assert_eq!(j.feed(&ev(0, 0.5, 0.43, Phase::Move), 0), keys(&[W]));
        // r=0.03 < 0.056 -> neutral
        assert!(j.feed(&ev(0, 0.5, 0.47, Phase::Move), 0).is_empty());
    }

    #[test]
    fn sprint_ring_adds_shift_when_enabled() {
        let mut cfg = GameConfig::default();
        cfg.sprint.enabled = true; // key 0x10, ring 0.35
        let mut j = Joystick::new(cfg);
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        assert_eq!(j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0), keys(&[W])); // r=0.2 < ring
        assert_eq!(j.feed(&ev(0, 0.5, 0.1, Phase::Move), 0), keys(&[W, 0x10])); // r=0.4
        // hysteresis: r=0.32 > 0.85*0.35=0.2975 -> sprint stays
        assert_eq!(j.feed(&ev(0, 0.5, 0.18, Phase::Move), 0), keys(&[W, 0x10]));
        assert_eq!(j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0), keys(&[W])); // r=0.2 -> off
    }

    #[test]
    fn second_contact_is_ignored() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0);
        assert_eq!(j.feed(&ev(1, 0.9, 0.9, Phase::Down), 0), keys(&[W])); // no change
        assert_eq!(j.feed(&ev(1, 0.9, 0.2, Phase::Move), 0), keys(&[W]));
        assert_eq!(j.feed(&ev(1, 0.9, 0.2, Phase::Up), 0), keys(&[W]));
        assert!(j.feed(&ev(0, 0.5, 0.3, Phase::Up), 0).is_empty()); // primary lift releases
    }

    #[test]
    fn reset_releases_everything() {
        let mut j = joy();
        j.feed(&ev(0, 0.5, 0.5, Phase::Down), 0);
        j.feed(&ev(0, 0.5, 0.3, Phase::Move), 0);
        assert!(j.reset().is_empty());
        // and the next down starts fresh
        assert!(j.feed(&ev(0, 0.2, 0.2, Phase::Down), 0).is_empty());
    }
}
