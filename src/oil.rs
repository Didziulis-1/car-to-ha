// SPDX-License-Identifier: GPL-3.0-only
//! The oil level, and the warning that there is little fuel. The car tells both to the unit's own VehicleFunction.exe and to no other
//! program, and no library hands them on. That program keeps them in its memory, and there src/peek.rs looks; host/victoria.cpp says where.
//!
//! Untried in a car. Whether the unit lets this app look is to be found out.
//!
//! When to believe the oil level, says Volvo's manual: on level ground, five minutes after the engine was switched off, and 30 km after
//! oil was filled in. What is found at the first look may be of any age: only of a number that changes later is it known when it came.

use alloc::{format, string::String};
use core::cell::Cell;

use crate::{peek::{Look, Peek, READ}, telemetry, trip::iso};

extern "C" { fn ihu_x_vehicle_read(oil: *mut i32, low_fuel: *mut i32, error: *mut u32) -> i32; }

static PEEK: Peek = Peek::new("oil", "vehicle-tries.txt", 10_000, ihu_x_vehicle_read);
/// How long the car has to stand before the oil has run down.
const SETTLES_S: u32 = 300;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Oil {
    pub percent: u8,
    /// The Unix time at which it was first seen; 0: it was there at the first look, or the time is not known.
    utc: u32,
    /// How many seconds the car had been standing then, if that is known. Whether the engine was off is not.
    stood: Option<u32>,
}
impl Oil {
    /// Whether it came after a stop that was long enough. None: not known when it came.
    pub fn settled(&self) -> Option<bool> { (self.utc != 0).then(|| self.stood.is_some_and(|s| s >= SETTLES_S)) }
    /// "name":value, with a comma between them
    pub fn json(&self) -> String {
        let came = if self.utc != 0 { format!("\"{}\"", iso(self.utc)) } else { "null".into() };
        let stood = self.stood.map_or("null".into(), |s| format!("{}", s / 60));
        format!("\"after_a_stop\":{},\"stood_min\":{stood},\"came\":{came}", self.settled().map_or("null".into(), |s| format!("{s}")))
    }
}

#[derive(Clone, Copy)]
struct State { oil: Option<Oil>, low_fuel: Option<bool>, news: bool }
struct Shared(Cell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(Cell::new(State { oil: None, low_fuel: None, news: false }));

pub fn value() -> Option<Oil> { STATE.0.get().oil }
pub fn low_fuel() -> Option<bool> { STATE.0.get().low_fuel }
/// Once after one of them is there, or is another one: worth telling soon.
pub fn news() -> bool {
    let mut s = STATE.0.get();
    let news = core::mem::take(&mut s.news);
    STATE.0.set(s);
    news
}

/// The program caps the level at 120, and that is also what it makes of the car's "none". It has -1 before one came.
fn percent(n: i32) -> Option<u8> { (1..120).contains(&n).then_some(n as u8) }

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    let Some((look, before)) = PEEK.beat(log) else { return };
    let ((_, oil, low, _), mut s): (Look, State) = (look, STATE.0.get());
    if let Some(percent) = percent(oil).filter(|n| s.oil.is_none_or(|o| o.percent != *n)) {
        // it came between the last look and this one, if that last one saw the numbers too
        let utc = if before.is_some_and(|b| b.0 == READ) { telemetry::time_now() } else { 0 };
        s.oil = Some(Oil { percent, utc, stood: telemetry::stood(utc) });
        s.news = true;
    }
    // the program has 0 from its start on, so 0 says something only when the car has told it anything at all
    let low = match low { 1 => Some(true), 0 if oil != -1 => Some(false), _ => s.low_fuel };
    if low != s.low_fuel { (s.low_fuel, s.news) = (low, true) }
    STATE.0.set(s);
}
