// SPDX-License-Identifier: GPL-3.0-only
//! "Climate": what src/controls.rs showed to work in a car (31 December 2026), as buttons that do it at one tap, and from Home Assistant
//! (src/say.rs). host/victoria.cpp has the commands. Never by itself, but for switching a heating off.
//!
//! The unit's own program does not keep what is sent here, so the readings that the app gets from it stay as they were. What is set is
//! therefore what the app sent last, until the reading changes: then somebody used the car's own button, and the reading counts.
//! The heatings have no reading. The car tells the unit's program when one is on or has ended, but not this app, which so switches it
//! off itself after a while: once more does no harm.

use alloc::{format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::{choices, controls, telemetry::{now, source, Source}};

extern "C" { fn ihu_x_control(which: i32, value: i32) -> i32; }

pub const N: usize = 9;
/// In the order of the screen: its name, that of what it switches in the log, and the number of that in `ihu_x_control`. The first three are the heatings.
const ALL: [(&str, &str, i32); N] = [
    ("Rear window", "Rear window", 0), ("Mirrors", "Mirrors", 4), ("Windscreen", "Windscreen", 3),
    ("Fan -", "Fan", 5), ("Fan +", "Fan", 5), ("Recirculation", "Recirculation", 9),
    ("Air: floor", "Air", 7), ("Air: vents", "Air", 7), ("Air: windscreen", "Air", 7),
];
/// Their names in Home Assistant.
pub const KEYS: [&str; N] = ["rear_window", "mirrors", "windscreen", "fan_down", "fan_up", "recirculation", "air_floor", "air_vents", "air_windscreen"];
const HEATINGS: usize = 3;
const FAN_DOWN: usize = 3;
const FAN_UP: usize = 4;
const RECIRCULATION: usize = 5;
const FLOOR: usize = 6;

const HEATS_MS: u32 = 600_000;
const BOUNCE_MS: u32 = 500; // these three as in src/controls.rs
const AGAIN_MS: u32 = 1000;
const MOST_OFF: u8 = 5;

const UNKNOWN: &str = "What is set now cannot be read yet. Try again in a minute";
const STILL_ON: &str = "The unit did not take the command to switch it off. Use the car's own button";

/// What can be read, as places in `Climate::sent`.
const FAN: usize = 0;
const RECIRCULATES: usize = 1;
const AIR: usize = 2;

/// `since`: when it was switched on. `offs`: how often it was to be switched off since, the last time at `tried`.
#[derive(Clone, Copy)]
struct Heating { since: u32, offs: u8, tried: u32 }
impl Heating {
    fn minutes_left(&self) -> u32 { HEATS_MS.saturating_sub(now().wrapping_sub(self.since)).div_ceil(60_000) }
}
struct Climate {
    heatings: [Option<Heating>; HEATINGS],
    /// What the app sent last, and what the car's reading was then.
    sent: [Option<(i32, i32)>; 3],
    /// The directions of the air before the app changed them.
    before: Option<i32>,
    /// When each button sent something last.
    last: [Option<u32>; N],
    /// The button that did not do it, and why.
    told: Option<(usize, &'static str)>,
    /// What was on at the last beat, and the fan.
    was: Option<([Option<bool>; N], Option<i32>)>,
    news: bool,
}
struct Shared(RefCell<Climate>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(Climate { heatings: [None; HEATINGS], sent: [None; 3], before: None, last: [None; N], told: None, was: None, news: false }));
/// As in src/say.rs: no log and nothing of the unit goes into `f`.
fn with<R>(f: impl FnOnce(&mut Climate) -> R) -> R { f(&mut IT.0.borrow_mut()) }

/// The car's readings: the fan's 0 to 6, 0 or 1, and the sum of 1 the floor, 2 the vents and 4 the windscreen, 0 for automatic.
fn readings() -> [Option<i32>; 3] {
    let v = choices::values();
    let get = |key| choices::get(&v, key);
    let on = |key| get(key).map(|n| i32::from(n != 0));
    [
        get("fan_level").filter(|n| (0..=6).contains(n)),
        get("recirculation").filter(|n| (0..=1).contains(n)),
        // as VehicleFunction.exe adds them up
        on("air_floor").zip(on("air_vents")).zip(on("air_windscreen")).map(|((floor, vents), windscreen)| floor + 2 * vents + 4 * windscreen),
    ]
}
/// What is set now, as far as that is known.
fn set_now() -> [Option<i32>; 3] {
    let read = readings();
    with(|s| core::array::from_fn(|i| {
        // for good: when it is changed back, that is the car's button too
        if s.sent[i].is_some_and(|(_, then)| read[i].is_some_and(|n| n != then)) { s.sent[i] = None; if i == AIR { s.before = None } }
        s.sent[i].map(|(value, _)| value).or(read[i])
    }))
}
/// The number of a button for the air.
fn direction(which: usize) -> i32 { 1 << (which - FLOOR) }
/// Whether each is on; None for the fan's, and as long as it is not known.
fn on() -> ([Option<bool>; N], Option<i32>) {
    let [fan, recirculates, air] = set_now();
    (with(|s| core::array::from_fn(|i| match i {
        0..HEATINGS => Some(s.heatings[i].is_some()),
        FAN_DOWN | FAN_UP => None,
        RECIRCULATION => recirculates.map(|n| n != 0),
        _ => air.map(|n| n == direction(i)),
    })), fan)
}

/// Noted before it is sent, so that nothing that comes in between sends it twice.
fn send(which: usize, value: i32, log: &dyn Fn(&str)) -> i32 {
    with(|s| s.last[which] = Some(now()));
    let (_, name, number) = ALL[which];
    let said = unsafe { ihu_x_control(number, value) };
    log(&format!("[climate] {name}: sends {value}: {said}"));
    said
}
fn taken(said: i32) -> Result<(), &'static str> {
    match said { 0 => Ok(()), -1 => Err("This unit does not have what it needs. Nothing was sent"), _ => Err("The unit did not take the command") }
}
/// One of those that can be read.
fn change(which: usize, what: usize, value: i32, log: &dyn Fn(&str)) -> Result<(), &'static str> {
    let read = readings()[what].ok_or(UNKNOWN)?;
    taken(send(which, value, log))?;
    with(|s| s.sent[what] = Some((value, read)));
    Ok(())
}

/// One tap does it. Switching off and going back need no standing car.
pub fn press(which: usize, log: &dyn Fn(&str)) -> Result<(), &'static str> {
    let Some((name, ..)) = ALL.get(which) else { return Err("There is no such button") };
    if with(|s| s.last[which]).is_some_and(|at| now().wrapping_sub(at) < BOUNCE_MS) { return Err("It has only just sent something") }
    let how = go(which, log);
    if let Err(why) = how { log(&format!("[climate] {name}: no. {why}")) }
    with(|s| s.told = how.err().map(|why| (which, why)));
    how
}
fn go(which: usize, log: &dyn Fn(&str)) -> Result<(), &'static str> {
    if source() != Source::Car { return Err("This needs the car") }
    let [fan, recirculates, air] = set_now();
    if which < HEATINGS {
        if with(|s| s.heatings[which].as_mut().map(|h| if h.offs >= MOST_OFF { h.offs = 0 }).is_some()) { return switch_off(which, log) }
        controls::stands()?;
        taken(send(which, 1, log))?;
        with(|s| s.heatings[which] = Some(Heating { since: now(), offs: 0, tried: 0 }));
        return Ok(());
    }
    if which == RECIRCULATION {
        let on = recirculates.ok_or(UNKNOWN)?;
        if on == 0 { controls::stands()? }
        return change(which, RECIRCULATES, 1 - on, log);
    }
    if controls::tries_air() { return Err("It has to wait: Automatic air is under way") } // that sets the air too, and ends a defrosting that has the fan
    if which == FAN_DOWN || which == FAN_UP {
        controls::stands()?;
        let to = match (fan.ok_or(UNKNOWN)?, which) {
            (0, _) => return Err("The fan is off. Switch the climate on first"),
            (1, FAN_DOWN) => return Err("The fan is at its lowest. It is not switched off here"),
            (6, FAN_UP) => return Err("The fan is at its highest"),
            (n, FAN_DOWN) => n - 1,
            (n, _) => n + 1,
        };
        return change(which, FAN, to, log);
    }
    let (is, to) = (air.ok_or(UNKNOWN)?, direction(which));
    if is == to {
        change(which, AIR, with(|s| s.before).unwrap_or(0), log)?;
        with(|s| s.before = None);
    } else {
        controls::stands()?;
        change(which, AIR, to, log)?;
        with(|s| { s.before.get_or_insert(is); });
    }
    Ok(())
}

/// src/controls.rs sent what the last tap on a lit direction sends.
pub fn air_is_automatic() {
    let read = readings()[AIR];
    with(|s| { s.before = None; if let Some(read) = read { s.sent[AIR] = Some((0, read)) } });
}

/// If the unit does not take it, `beat` tries again.
fn switch_off(which: usize, log: &dyn Fn(&str)) -> Result<(), &'static str> {
    let t = now();
    let offs = with(|s| s.heatings[which].as_mut().map_or(0, |h| { (h.offs, h.tried) = (h.offs + 1, t); h.offs }));
    if send(which, 0, log) == 0 { with(|s| s.heatings[which] = None); return Ok(()) }
    if offs < MOST_OFF { Ok(()) } else { Err(STILL_ON) }
}

/// Call on every beat, also while the tile is closed: the heatings are to be switched off.
pub fn beat(log: &dyn Fn(&str)) {
    for which in 0..HEATINGS {
        let Some(h) = with(|s| s.heatings[which]) else { continue };
        let t = now();
        if h.offs >= MOST_OFF || if h.offs == 0 { t.wrapping_sub(h.since) < HEATS_MS } else { t.wrapping_sub(h.tried) < AGAIN_MS } { continue }
        let name = ALL[which].0;
        if h.offs == 0 { log(&format!("[climate] {name}: off after 10 minutes")) }
        if let Err(why) = switch_off(which, log) { log(&format!("[climate] {name}: no. {why}")); with(|s| s.told = Some((which, why))) }
    }
    let is = Some(on()); // also sees a reading that is changed back before the next tap
    with(|s| if s.was != is { (s.was, s.news) = (is, true) });
}

/// Once after something was switched: worth telling soon.
pub fn news() -> bool { with(|s| core::mem::take(&mut s.news)) }
/// How many are on.
pub fn count_on() -> usize { on().0.iter().filter(|on| **on == Some(true)).count() }
/// "name":"on", with a comma between them; null for what is not known. "minutes_left" has a number for each heating that is on.
pub fn json() -> String {
    let (on, fan) = on();
    let mut s = String::new();
    for (i, key) in KEYS.iter().enumerate().filter(|(i, _)| *i != FAN_DOWN && *i != FAN_UP) {
        s.push_str(&format!("\"{key}\":{},", match on[i] { None => "null", Some(true) => "\"on\"", Some(false) => "\"off\"" }));
    }
    let left: Vec<String> = with(|s| s.heatings).iter().zip(KEYS).filter_map(|(h, key)| Some(format!("\"{key}\":{}", h.as_ref()?.minutes_left()))).collect();
    s + &format!("\"fan\":{},\"minutes_left\":{{{}}}", fan.map_or("null".into(), |n| format!("{n}")), left.join(","))
}

/// As `controls::shown`. The third is 0 as usual, 4 not done, 5 on.
pub fn shown() -> (Vec<(&'static str, String, i32)>, String) {
    let (on, fan) = on();
    with(|s| {
        let all = ALL.iter().enumerate().map(|(i, &(name, ..))| {
            let heating = s.heatings.get(i).copied().flatten();
            let (note, how) = if s.told.is_some_and(|(which, _)| which == i) { ("Not done: see above".into(), 4) }
                else if let Some(h) = heating {
                    match h.offs { 0 => (format!("On, {} min left", h.minutes_left()), 5), MOST_OFF.. => ("Still on".into(), 4), _ => ("Switching off…".into(), 5) }
                } else if i == FAN_DOWN || i == FAN_UP {
                    (match fan { None => "Not known yet".into(), Some(0) => "Off".into(), Some(n) => format!("At {n} of 6") }, 0)
                } else {
                    match on[i] { None => ("Not known yet".into(), 0), Some(false) => ("Off".into(), 0), Some(true) => (if i >= FLOOR { "Tap to go back" } else { "On" }.into(), 5) }
                };
            (name, note, how)
        }).collect();
        (all, match s.told {
            Some((which, why)) => format!("{}: {why}.", ALL[which].0),
            None => "One tap does it. Switching on needs a standing car, switching off does not. The heatings go off by themselves after 10 minutes.".into(),
        })
    })
}
