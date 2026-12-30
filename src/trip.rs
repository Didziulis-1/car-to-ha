// SPDX-License-Identifier: GPL-3.0-only
//! The trip: how far, how long, and when the car last came to stand. From the position and the time that comes with it, as
//! src/motion.rs does for the speed. Nothing of where it was is kept: only metres, seconds and the time of day.

use alloc::{format, string::String};

/// A pause up to this long belongs to the trip: a stop at a shop, or the app having been closed for a moment.
const SAME_TRIP_S: u32 = 600;
/// Standing this long is parking, or a long red light: then the next one overwrites it.
const PARKED_MS: u32 = 20_000;
/// km/h. A parked car's position wanders at up to 4.
const BEGINS: f32 = 8.0;
const GOES_ON: f32 = 5.0;
/// From where it stood to where it is found to move. More than this is no start, but a position that was wrong or old.
const CREPT_M: f64 = 150.0;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Report {
    pub metres: f64,
    pub seconds: f64,
    /// Unix time of the last movement; 0: no trip is known.
    pub moved: u32,
    /// Unix time at which it last came to stand, 0: not known.
    pub parked: u32,
}

impl Report {
    pub fn to_record(self) -> String { format!("{} {} {} {}", self.metres as u32, self.seconds as u32, self.moved, self.parked) }
    pub fn from_record(raw: &[u8]) -> Option<Report> {
        let mut n = core::str::from_utf8(raw).ok()?.split(' ').map(|w| w.parse::<u32>().ok());
        let mut next = || n.next().flatten();
        Some(Report { metres: next()? as f64, seconds: next()? as f64, moved: next()?, parked: next()? })
    }
}

#[derive(Clone, Copy)]
struct At { ms: u32, lat: f64, lon: f64 }

pub struct Trip { pub report: Report, from: Option<At>, rest: Option<At>, seen: u32, moved: u32 }

impl Trip {
    pub const fn new() -> Trip { Trip { report: Report { metres: 0.0, seconds: 0.0, moved: 0, parked: 0 }, from: None, rest: None, seen: 0, moved: 0 } }

    pub fn under_way(&self) -> bool { self.from.is_some() }

    /// A new position at this tick, with its Unix time and the speed. True: the car has just been found to stand.
    pub fn fix(&mut self, ms: u32, utc: u32, lat: f64, lon: f64, kmh: Option<f32>) -> bool {
        if utc == 0 { return false }
        let (now, kmh) = (At { ms, lat, lon }, kmh.unwrap_or(0.0));
        let past = ms.wrapping_sub(core::mem::replace(&mut self.seen, ms));
        let Some(from) = self.from else {
            if kmh >= BEGINS {
                if utc.saturating_sub(self.report.moved) > SAME_TRIP_S { self.report = Report { parked: self.report.parked, ..Report::default() } }
                // it was already on its way when it was found to move: that belongs to the trip, at each stop some twenty metres
                if let Some(way) = self.rest.take().map(|r| metres(r, now)).filter(|w| *w <= CREPT_M) { self.report.metres += way }
                self.report.moved = utc;
                self.moved = ms;
                self.from = Some(now);
            } else if self.rest.is_none() { self.rest = Some(now) }
            return false;
        };
        if kmh >= GOES_ON {
            if past <= 5000 { self.report.seconds += past as f64 / 1000.0 }
            self.report.moved = utc;
            self.moved = ms;
            let way = metres(from, now);
            // in steps, so that the wandering of single positions is not added up. A jump that no car can make does not count
            if way >= 8.0 {
                if way <= ms.wrapping_sub(from.ms) as f64 / 1000.0 * 85.0 { self.report.metres += way }
                self.from = Some(now);
            }
        } else if ms.wrapping_sub(self.moved) >= PARKED_MS {
            self.rest = self.from.take();
            self.report.parked = self.report.moved;
            return true;
        }
        false
    }
}

/// The way between two places in degrees, latitude first.
pub fn metres_between(a: (f64, f64), b: (f64, f64)) -> f64 { metres(At { ms: 0, lat: a.0, lon: a.1 }, At { ms: 0, lat: b.0, lon: b.1 }) }
fn metres(a: At, b: At) -> f64 {
    const PER_DEGREE: f64 = 111_195.0;
    let mut turn = b.lon - a.lon;
    if turn > 180.0 { turn -= 360.0 } else if turn < -180.0 { turn += 360.0 }
    let (x, y) = (turn * PER_DEGREE * libm::cos(a.lat.to_radians()), (b.lat - a.lat) * PER_DEGREE);
    libm::sqrt(x * x + y * y)
}

/// Unix time of six bytes: year since 2000, month, day, hour, minute, second. 0 if that is no time.
pub fn utc(b: &[u8]) -> u32 {
    let &[y, m, d, h, min, s] = b else { return 0 };
    if !(20..=99).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 { return 0 }
    // the days since 1 March 2000: so the leap day is the last of its year
    let (y, m) = if m > 2 { (y as u32, m as u32 - 3) } else { (y as u32 - 1, m as u32 + 9) };
    let days = 11_017 + 365 * y + y / 4 + (153 * m + 2) / 5 + d as u32 - 1;
    days * 86_400 + h as u32 * 3600 + min as u32 * 60 + s as u32
}

/// As Home Assistant wants a time. For 2000 to 2099.
pub fn iso(utc: u32) -> String {
    let (days, s) = ((utc / 86_400).saturating_sub(11_017), utc % 86_400);
    let y = (4 * days + 3) / 1461;
    let rest = days - (365 * y + y / 4);
    let m = (5 * rest + 2) / 153;
    let d = rest - (153 * m + 2) / 5 + 1;
    let (y, m) = if m < 10 { (2000 + y, m + 3) } else { (2001 + y, m - 9) };
    format!("{y}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00", s / 3600, s / 60 % 60, s % 60)
}
