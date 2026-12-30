// SPDX-License-Identifier: GPL-3.0-only
//! The fuel used, the tyres and the units, from another library of the unit, AppSettingLib.dll. That it has them is a finding of
//! nis057489's Volvo Remote Access, from a 3.2. A 3.0 has them too (28 December 2026). What `fuel_average` is
//! an average of is not known: it was 97 when the car's display had 10.2 and 26.6.
//!
//! On another unit, asking may end the app. So it is asked only once the car's reading has gone well for a while, and not any more
//! after two starts at which it did not go well.

use alloc::{format, string::String};
use core::cell::Cell;

use crate::{telemetry::{now, source, Source}, unit};

extern "C" {
    fn ihu_x_settings_open() -> i32;
    fn ihu_x_settings_read(out: *mut i32);
}

pub const NAMES: [&str; 11] = ["fuel_average", "fuel_now", "fuel_unit", "speed_unit", "distance_unit", "temperature_unit", "temperature_driver", "tyre_0", "tyre_1", "tyre_2", "tyre_3"];
pub type Values = [i32; 11];
pub const NONE: i32 = i32::MIN;
const TRIES: &str = "set-tries.txt";
const BEGIN_MS: u32 = 20_000;
const WELL_MS: u32 = 8000;
const EVERY_MS: u32 = 5000;

#[derive(Clone, Copy)]
struct State { stage: u8, began: u32, looked: u32, values: Option<Values>, lines: u32 }
struct Shared(Cell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(Cell::new(State { stage: 0, began: 0, looked: 0, values: None, lines: 0 }));

pub fn values() -> Option<Values> { STATE.0.get().values }
/// The library answers, and has for a while.
pub fn well() -> bool { STATE.0.get().stage == 2 }

/// In the order of `tyres`. VehicleFunction.exe of a 3.0 keeps the four under these names, and QtArbiter.exe asks for them in this order.
pub const WHEELS: [&str; 4] = ["front left", "front right", "rear left", "rear right"];
/// In bar.
pub fn tyres(v: &Values) -> [Option<f64>; 4] {
    core::array::from_fn(|i| (40..=200).contains(&v[7 + i]).then(|| v[7 + i] as f64 * 0.025))
}
/// What the driver's side of the climate is set to: 8 was 19 degrees, 12 was 21 and 3 was LO, so 4 to 24 are 17 to 27. 25 was
/// HI. Only for a car that shows Celsius.
#[derive(Clone, Copy, PartialEq)]
pub enum Set { Low, Degrees(f64), High }
pub fn driver_set(v: &Values) -> Option<Set> {
    if v[5] != 0 { return None }
    match v[6] { 3 => Some(Set::Low), n @ 4..=24 => Some(Set::Degrees(15.0 + n as f64 / 2.0)), 25 => Some(Set::High), _ => None }
}
/// Litres per 100 km. It is a new number about once a kilometre, and 0 after the start until there is one.
pub fn last_km(v: &Values) -> Option<f64> { (v[2] == 0 && (1..=2000).contains(&v[1])).then(|| v[1] as f64 / 10.0) }

/// "name":number, with a comma between them
pub fn json(v: &Values) -> String {
    let mut s = String::new();
    for (name, n) in NAMES.iter().zip(v).filter(|(_, n)| **n != NONE) {
        if !s.is_empty() { s.push(',') }
        s.push_str(&format!("\"{name}\":{n}"));
    }
    s
}

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    let (mut s, t) = (STATE.0.get(), now());
    match s.stage {
        0 if source() == Source::Car && s.began == 0 => s.began = t.max(1),
        0 if source() == Source::Car && t.wrapping_sub(s.began) >= BEGIN_MS => {
            let version = env!("CARGO_PKG_VERSION");
            let tries = [2, 1].into_iter().find(|n| unit::read(TRIES).is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
            s.stage = 3;
            if tries == 2 { log("[set] left out: it did not go well twice") } else {
                unit::write(TRIES, format!("{version} {}", tries + 1).as_bytes());
                log("[set] asks AppSettingLib.dll"); // the last line, should it end the app
                if unsafe { ihu_x_settings_open() } == 1 { (s.stage, s.began, s.looked) = (1, t, t.wrapping_sub(EVERY_MS)) } else { unit::write(TRIES, b"none"); }
            }
        }
        1 if s.values.is_some() && t.wrapping_sub(s.began) >= WELL_MS => {
            unit::write(TRIES, b"well");
            log("[set] goes well");
            s.stage = 2;
        }
        _ => {}
    }
    if (1..=2).contains(&s.stage) && t.wrapping_sub(s.looked) >= EVERY_MS {
        s.looked = t;
        let mut v = [NONE; 11];
        unsafe { ihu_x_settings_read(v.as_mut_ptr()) }
        if s.values != Some(v) && s.lines < 1000 { s.lines += 1; log(&format!("[set] {}", json(&v))) }
        s.values = Some(v);
    }
    STATE.0.set(s);
}
