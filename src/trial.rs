// SPDX-License-Identifier: GPL-3.0-only
//! Two tests that write: whether a number that is set in AppSettingLib.dll reaches the climate, or is only what is stored. This is the
//! only part of the app that changes anything in the unit. The fan one level higher, or the driver's temperature half a degree, for ten
//! seconds, and then as it was.
//!
//! Never by itself, and not from Home Assistant: only by two taps, after a switch that is off at each start, in a car that stands with
//! the ignition on. The same functions are called by the unit's own VehicleFunction.exe. Whether they end the app is not known: a
//! test during which it ended is not offered again by the same version.

use alloc::{format, string::{String, ToString}, vec::Vec};
use core::cell::RefCell;

use crate::{choices, telemetry::{self, now, Source}, unit};

extern "C" {
    fn ihu_x_settings_function(name: *const u8) -> *mut core::ffi::c_void;
    fn ihu_x_settings_ask(functions: *const *mut core::ffi::c_void, n: i32, out: *mut u32);
    fn ihu_x_settings_set(function: *mut core::ffi::c_void, value: i32) -> i32;
}

struct Kind { name: &'static str, short: &'static str, get: &'static str, set: &'static str, file: &'static str }
const ALL: [Kind; 2] = [
    Kind { name: "Fan +1", short: "fan", get: "?GetFanLevelFrontSetting@APS_UserDataSetting@@QAAEXZ\0", set: "?SetFanLevelFrontSetting@APS_UserDataEditor@@QAAXE@Z\0", file: "trial-fan.txt" },
    Kind { name: "Temperature +0.5", short: "temperature", get: "?GetTempDriver@APS_UserDataSetting@@QAAFXZ\0", set: "?SetTempDriver@APS_UserDataEditor@@QAAXF@Z\0", file: "trial-temperature.txt" },
];
const FAN: usize = 0;
const LASTS_MS: u32 = 10_000;
/// Then it is looked at a little longer, whether it is as before.
const AFTER_MS: u32 = 3000;
const ASKED_MS: u32 = 5000;
const BOUNCE_MS: u32 = 500; // as in src/buttons.rs

struct Run { which: usize, old: i32, new: i32, began: u32, seen: i32, took: bool, back: Option<(u32, bool)> }
enum State { Idle, Asked(usize, u32), Running(Run), Told(usize, bool, String) }
/// `ended`: what the number was before a test during which the app ended.
struct Shared(RefCell<(State, [Option<i32>; 2])>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new((State::Idle, [None; 2])));

fn words(which: usize, n: i32) -> String { if which == FAN { format!("level {n}") } else { format!("{:.1} °C", 15.0 + n as f64 / 2.0) } }
fn read(which: usize) -> Option<i32> {
    let f = unsafe { ihu_x_settings_function(ALL[which].get.as_ptr()) };
    if f.is_null() { return None }
    let mut out = 0u32;
    unsafe { ihu_x_settings_ask(&f, 1, &mut out) }
    Some(if which == FAN { (out & 0xFF) as i32 } else { out as i16 as i32 })
}
fn write(which: usize, n: i32) -> bool { unsafe { ihu_x_settings_set(ihu_x_settings_function(ALL[which].set.as_ptr()), n) == 1 } }

/// Once, at the start.
pub fn load(log: &dyn Fn(&str)) {
    for (i, k) in ALL.iter().enumerate() {
        let old = unit::read(k.file).and_then(|b| String::from_utf8(b).ok()).and_then(|s| s.strip_prefix(concat!(env!("CARGO_PKG_VERSION"), " "))?.parse().ok());
        if let Some(n) = old { log(&format!("[trial] {}: the app ended during it, and it was {n} before", k.short)) }
        IT.0.borrow_mut().1[i] = old;
    }
}

/// What it is now and what to set, or why not.
fn may(which: usize) -> Result<(i32, i32), String> {
    let no = |s: &str| Err(s.to_string());
    if let Some(n) = IT.0.borrow().1[which] { return Err(format!("The app ended during this test, so it is left out. Before it: {}", words(which, n))) }
    if telemetry::source() != Source::Car || !choices::well() { return no("Not ready: wait a minute after the start. This needs the car's data") }
    let t = telemetry::sample();
    if t.ignition != Some(true) { return no("Only with the ignition on") }
    match t.speed_kmh { None => return no("Not known whether the car stands: it needs the position"), Some(v) if v > 0.0 => return no("Only while the car stands"), _ => {} }
    let Some(n) = read(which) else { return no("This unit does not have it") };
    if which == FAN {
        if t.climate != Some(true) { return no("Switch the climate on, and shut the doors") }
        if !(1..=4).contains(&n) { return no("Set the fan to a level from 1 to 4 first") }
    } else {
        if t.settings.as_ref().is_none_or(|v| v[5] != 0) { return no("Only for a car that shows Celsius") }
        if !(4..=23).contains(&n) { return no("Set the driver's side to 17 to 26.5 °C first") }
    }
    Ok((n, n + 1))
}

pub fn tap(which: usize, log: &dyn Fn(&str)) {
    if which >= ALL.len() { return }
    let t = now();
    let sure = match &IT.0.borrow().0 {
        State::Running(_) => return,
        State::Asked(i, at) if *i == which && t.wrapping_sub(*at) < BOUNCE_MS => return,
        State::Asked(i, at) => *i == which && t.wrapping_sub(*at) < ASKED_MS,
        _ => false,
    };
    let k = &ALL[which];
    let next = match may(which) {
        Err(why) => { log(&format!("[trial] {}: no. {why}", k.short)); State::Told(which, false, why) }
        Ok(_) if !sure => State::Asked(which, t),
        Ok((old, new)) => {
            // both before the call, should it end the app
            if !unit::write(k.file, format!("{} {old}", env!("CARGO_PKG_VERSION")).as_bytes()) { State::Told(which, false, "Not begun: nothing can be saved".into()) } else {
                log(&format!("[trial] {}: is {old}, sets {new}. Air {:?}", k.short, telemetry::sample().vent_air));
                if write(which, new) { State::Running(Run { which, old, new, began: t, seen: old, took: false, back: None }) } else {
                    unit::write(k.file, b"none");
                    log(&format!("[trial] {}: the unit does not have it", k.short));
                    State::Told(which, false, "This unit does not have it".into())
                }
            }
        }
    };
    IT.0.borrow_mut().0 = next;
}

/// Call on every beat, also while the tile is closed.
pub fn beat(log: &dyn Fn(&str)) {
    let it = &mut IT.0.borrow_mut().0;
    if matches!(it, State::Asked(_, at) if now().wrapping_sub(*at) >= ASKED_MS) { *it = State::Idle }
    let State::Running(r) = it else { return };
    let (t, k) = (now(), &ALL[r.which]);
    let n = read(r.which).unwrap_or(r.seen);
    if n != r.seen { log(&format!("[trial] {}: reads {n} after {} ms", k.short, t.wrapping_sub(r.began))) }
    r.seen = n;
    match r.back {
        None => {
            r.took |= n == r.new;
            let drives = telemetry::speed_now().is_some_and(|v| v > 0.0);
            if !drives && t.wrapping_sub(r.began) < LASTS_MS { return }
            // only what the test itself has set: another number is from the car, or from the driver
            let ours = n == r.new;
            log(&format!("[trial] {}: is {n}, {}. Air {:?}", k.short, if ours { format!("sets {} back", r.old) } else { "left as it is".into() }, telemetry::sample().vent_air));
            if ours { write(r.which, r.old); }
            r.back = Some((t, ours));
        }
        Some((at, _)) if t.wrapping_sub(at) < AFTER_MS => {}
        Some((_, ours)) => {
            unit::write(k.file, b"none");
            let what = if r.which == FAN { "the fan" } else { "the temperature on the climate screen" };
            let (well, text) = match (ours, r.took) {
                (true, _) if n == r.new => (false, format!("It did not go back: set {what} to {} by hand", words(r.which, r.old))),
                (true, _) => (true, format!("The number went to {} and is {} again. Did {what} change too?", words(r.which, r.new), words(r.which, n))),
                (false, true) => (true, format!("The number went to {}, and then something else set it to {}", words(r.which, r.new), words(r.which, n))),
                (false, false) => (true, format!("The number did not change: it is {}", words(r.which, n))),
            };
            log(&format!("[trial] {}: ended. {text}", k.short));
            *it = State::Told(r.which, well, text);
        }
    }
}

/// As `buttons::shown`, and what stands below them.
pub fn shown() -> (Vec<(String, &'static str, i32)>, String) {
    let it = &IT.0.borrow().0;
    let all = ALL.iter().enumerate().map(|(i, k)| {
        let (note, how) = match it {
            State::Asked(j, _) if i == *j => ("Tap again to confirm", 1),
            State::Running(r) if i == r.which => ("Testing…", 2),
            State::Told(j, true, _) if i == *j => ("Ended", 3),
            State::Told(j, false, _) if i == *j => ("Look below", 4),
            _ => ("For 10 seconds", 0),
        };
        (k.name.into(), note, how)
    }).collect();
    (all, match it { State::Told(_, _, text) => text.clone(), State::Running(r) => format!("{} now, {} again after ten seconds", words(r.which, r.new), words(r.which, r.old)), _ => String::new() })
}
