// SPDX-License-Identifier: GPL-3.0-only
//! Speed and heading, worked out from how the position changes. What the car's library has for them is not known: the
//! numbers that were taken for them showed 33 and 256 km/h in a parked car (IHU 3.0, 27 December 2026). The car's own speed, which
//! goes before this one where only a speed is shown or sent, comes with the navigation's mileage (src/probe.rs).

use alloc::vec::Vec;

#[derive(Clone, Copy)]
struct Fix { ms: u32, lat: f64, lon: f64 }

/// Metres to the east and to the north.
fn between(a: Fix, b: Fix) -> (f64, f64) {
    const PER_DEGREE: f64 = 111_195.0;
    let mut turn = b.lon - a.lon;
    if turn > 180.0 { turn -= 360.0 } else if turn < -180.0 { turn += 360.0 }
    (turn * PER_DEGREE * libm::cos(a.lat.to_radians()), (b.lat - a.lat) * PER_DEGREE)
}
fn length((x, y): (f64, f64)) -> f64 { libm::sqrt(x * x + y * y) }

pub struct Motion { fixes: Vec<Fix>, from: Option<Fix>, speed: Option<f32>, heading: Option<f32> }

impl Motion {
    pub const fn new() -> Motion { Motion { fixes: Vec::new(), from: None, speed: None, heading: None } }

    /// A new position, at this tick.
    pub fn fix(&mut self, ms: u32, lat: f64, lon: f64) {
        let now = Fix { ms, lat, lon };
        if self.fixes.last().is_some_and(|l| ms.wrapping_sub(l.ms) > 5000) { *self = Motion { heading: self.heading, ..Motion::new() } }
        self.fixes.retain(|f| ms.wrapping_sub(f.ms) <= 3500); // over three seconds: one alone is a few metres off now and then
        if let Some(old) = self.fixes.first() {
            let past = ms.wrapping_sub(old.ms);
            if past >= 1900 {
                let kmh = length(between(*old, now)) / past as f64 * 3600.0;
                self.speed = (kmh <= 300.0).then_some(if kmh < 2.0 { 0.0 } else { kmh as f32 });
            }
        }
        self.fixes.push(now);
        // the direction of the last five metres; a parked car keeps the one it came with
        match (self.from, self.speed) {
            (Some(from), Some(v)) if v >= 3.0 => {
                let way = between(from, now);
                if length(way) >= 5.0 {
                    let deg = libm::atan2(way.0, way.1).to_degrees() as f32;
                    self.heading = Some(if deg < 0.0 { deg + 360.0 } else { deg });
                    self.from = Some(now);
                }
            }
            _ => self.from = Some(now),
        }
    }

    /// None when positions have stopped coming.
    pub fn speed(&self, ms: u32) -> Option<f32> { self.speed.filter(|_| self.fixes.last().is_some_and(|l| ms.wrapping_sub(l.ms) < 5000)) }
    pub fn heading(&self) -> Option<f32> { self.heading.filter(|h| *h < 359.5).or(self.heading.map(|_| 0.0)) }
}
