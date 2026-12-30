// SPDX-License-Identifier: GPL-3.0-only
//! The oil level. The car sends it to the unit as one of its messages, number AF8B, one byte: twice the per cent. No library of the
//! unit keeps it, so the app has to be listening when it comes. It listens as the unit's own programs do, with an object of
//! NDeviceLib.dll's, which host/victoria.cpp makes. Nothing is asked of the car, and nothing is sent to it.
//!
//! The number and the byte were read out of VehicleFunction.exe of a 3.0; host/victoria.cpp opens the channel the same way the unit's
//! own programs do. 0.9.12 got no messages in the car because it did not open it; 0.9.13 does. Should opening it end the app, or should
//! no message come, it is left out after three starts.
//!
//! When to believe it, says Volvo's manual: on level ground, five minutes after the engine was switched off, and 30 km after oil was
//! filled in. So a reading that came after a stop of five minutes is kept, and is not replaced by one from the way.

use alloc::{format, string::String};
use core::cell::Cell;

use crate::{probe, telemetry::{self, now, source, Source}, trip::iso, unit};

extern "C" {
    fn ihu_x_messages_listen() -> i32;
    fn ihu_x_messages_oil(count: *mut u32) -> i32;
}

const TRIES: &str = "oil-tries.txt";
const MOST_TRIES: u8 = 3;
const BEGIN_MS: u32 = 5000;
/// So long after the first message all is well, and after so long without one there is no harm in it either.
const WELL_MS: u32 = 5000;
const QUIET_MS: u32 = 300_000;
/// How long the car has to stand before the oil has run down.
const SETTLES_S: u32 = 300;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Oil {
    /// As it came.
    pub raw: u8,
    /// The Unix time at which it came; 0: not known.
    pub utc: u32,
    /// How many seconds the car had been standing, if that is known. Whether the engine was off is not.
    pub stood: Option<u32>,
    /// The power mode and the movement sensor at that time, from src/probe.rs, as they are. What they mean is not known yet, so
    /// they decide nothing: they are kept beside the reading so that it can be found out.
    pub power: Option<i32>,
    pub movement: Option<[i32; 3]>,
}
impl Oil {
    /// The unit itself shows no more than 120. 0 and what is above that are taken for no reading.
    pub fn percent(&self) -> Option<f64> { (1..=240).contains(&self.raw).then(|| self.raw as f64 / 2.0) }
    pub fn settled(&self) -> bool { self.stood.is_some_and(|s| s >= SETTLES_S) }
    /// "name":value, with a comma between them
    pub fn json(&self) -> String {
        let came = if self.utc != 0 { format!("\"{}\"", iso(self.utc)) } else { "null".into() };
        let stood = self.stood.map_or("null".into(), |s| format!("{}", s / 60));
        format!("\"after_a_stop\":{},\"stood_min\":{stood},\"came\":{came},\"raw\":{},\"power_mode\":{},\"movement\":{}", self.settled(), self.raw,
            self.power.map_or("null".into(), |n| format!("{n}")), self.movement.map_or("null".into(), |m| format!("{m:?}")))
    }
}

#[derive(Clone, Copy)]
struct State { stage: u8, began: u32, heard: u32, last: i32, lines: u32, best: Option<Oil>, news: bool }
struct Shared(Cell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(Cell::new(State { stage: 0, began: 0, heard: 0, last: -1, lines: 0, best: None, news: false }));

pub fn value() -> Option<Oil> { STATE.0.get().best }
/// Whether the car's messages reach the app.
pub fn hears() -> bool { STATE.0.get().heard != 0 }
/// Once after there is a first one, or a new one from after a stop: worth telling soon.
pub fn news() -> bool {
    let mut s = STATE.0.get();
    let news = core::mem::take(&mut s.news);
    STATE.0.set(s);
    news
}

/// The one to keep: one from after a stop is better than one from the way.
fn better(old: Option<Oil>, new: Oil) -> bool {
    if new.percent().is_none() { return false }
    // the same one again is no news: it may come every second
    match old { None => true, Some(o) if o.settled() => new.settled() && new.raw != o.raw, Some(o) => new.settled() || new.raw != o.raw }
}

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    let (mut s, t) = (STATE.0.get(), now());
    let version = env!("CARGO_PKG_VERSION");
    match s.stage {
        0 if s.began == 0 => s.began = t.max(1),
        0 if t.wrapping_sub(s.began) >= BEGIN_MS => {
            let kept = unit::read(TRIES);
            let tries = (1..=MOST_TRIES).find(|n| kept.as_ref().is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
            s.stage = 3;
            if tries == MOST_TRIES { log("[oil] left out: three starts brought nothing, or it did not go well") } else {
                unit::write(TRIES, format!("{version} {}", tries + 1).as_bytes());
                log("[oil] listens for the car's messages"); // the last line, should it end the app
                if unsafe { ihu_x_messages_listen() } == 1 { (s.stage, s.began) = (1, t) } else { log("[oil] this unit does not have what it needs") }
            }
        }
        _ => {}
    }
    if (1..=2).contains(&s.stage) {
        let mut count = 0;
        let raw = unsafe { ihu_x_messages_oil(&mut count) };
        if count != 0 && s.heard == 0 { s.heard = t.max(1); log("[oil] the car's messages come") }
        if s.stage == 1 && (s.heard != 0 && t.wrapping_sub(s.heard) >= WELL_MS || t.wrapping_sub(s.began) >= QUIET_MS) {
            unit::write(TRIES, b"well");
            log(&format!("[oil] goes well, {count} messages"));
            s.stage = 2;
        }
        if raw >= 0 {
            // bit 8 and up count the oil messages, so that the same number again is noticed as well
            if raw != s.last {
                s.last = raw;
                let utc = telemetry::time_now();
                let unit = probe::values();
                let new = Oil { raw: raw as u8, utc, stood: telemetry::stood(utc), power: unit.power, movement: unit.movement };
                if s.lines < 200 && s.best.is_none_or(|o| o.raw != new.raw) { s.lines += 1; log(&format!("[oil] {} is {:?} per cent, stood {:?} s", new.raw, new.percent(), new.stood)) }
                if better(s.best, new) { (s.best, s.news) = (Some(new), s.best.is_none() || new.settled()) }
            }
        }
    }
    STATE.0.set(s);
}
