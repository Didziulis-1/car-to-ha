// SPDX-License-Identifier: GPL-3.0-only
//! Four things that QtVictoriaIF.dll, the unit's own library for apps, can be asked for, and that were not tried in a car yet: the
//! power mode, the movement sensor, when one arrives, and the mileage that comes with the navigation's position. They are only asked
//! for; nothing is set. What the numbers mean is mostly not known, so they are handed on as they come:
//!  - the power mode is 0, 1 or 3;
//!  - the movement sensor's three are called yaw, roll and pitch. The unit's Qt plug-in gives them to programs as a gyroscope, so they
//!    are likely how fast the car turns, not how it leans. So they do not tell whether it stands level;
//!  - the arrival and the mileage are from Volvo's navigation, and without it there may be none. Whether the mileage is what the
//!    odometer shows is what the test is to tell.
//!
//! They are asked for one after the other. One that ends the app at three starts is left out, and the others stay.
//!
//! With the mileage comes the car's speed, in whole km/h: on 31 December 2026 it came about every second or slower, and was right beside
//! the speed out of the position. Before, it had come only once for each start. QtArbiter.exe asks the navigation only for the first
//! program that wants it, and passes over one that asks again. So if the car drives and none comes for half a minute, this app lets go of
//! it and asks anew.

use alloc::{format, string::String};
use core::cell::Cell;

use crate::{telemetry::{gps_now, now, source, Source}, unit};

extern "C" {
    fn ihu_x_unit_ask(what: i32) -> i32;
    fn ihu_x_unit_again();
    fn ihu_x_unit_answer(what: i32, words: *mut u32) -> u32;
    fn ihu_x_speed_again(on: i32) -> i32;
}

const TRIES: &str = "unit-tries.txt";
const MOST_TRIES: u8 = 3;
/// After the oil and the settings, so that the log tells which one it was, should the app end.
const BEGIN_MS: u32 = 30_000;
const NEXT_MS: u32 = 5000;
/// All is well so long after the first answer, and after so long without one there is no harm in it either.
const WELL_MS: u32 = 5000;
const QUIET_MS: u32 = 60_000;
const AGAIN_MS: u32 = 60_000;
/// In the order of host/victoria.h, and how often a new answer is taken: some come many times a second.
const WHAT: [(&str, u32); 4] = [("power mode", 0), ("movement sensor", 30_000), ("arrival", 0), ("mileage", 1000)];
const WORDS: usize = 14;
const MILEAGE: usize = 3;
/// The mileage and the speed come every second: that is too much for the log.
const TELL_MS: u32 = 10_000;
/// So long after it came the speed still counts.
const FRESH_MS: u32 = 5000;
/// The speed: after how long without one it is asked for anew, how long the unit is left without the wish for it, and from which speed on the car drives.
const SPEED_MS: u32 = 30_000;
const LET_GO_MS: u32 = 1000;
const DRIVES_KMH: f32 = 5.0;
const SPEED_FILE: &str = "speed-test.txt";

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Arrival { pub result: u8, date: [i32; 5], left: [i32; 2], pub distance: f64, pub unit: i32 }
impl Arrival {
    fn new(w: &[u32; WORDS]) -> Arrival {
        let n = |i: usize| w[i] as i32;
        Arrival { result: w[0] as u8, date: [n(1), n(2), n(3), n(4), n(5)], left: [n(7), n(8)], distance: f64::from_bits(w[10] as u64 | (w[11] as u64) << 32), unit: n(12) }
    }
    /// "2026-12-30 14:05", in whatever time the car has; None: there is no such date, so likely no route
    pub fn time(&self) -> Option<String> {
        let [year, month, day, hour, minute] = self.date;
        ((2020..2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && (0..24).contains(&hour) && (0..60).contains(&minute))
            .then(|| format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}"))
    }
    pub fn minutes(&self) -> Option<i32> {
        let [h, m] = self.left;
        ((0..1000).contains(&h) && (0..60).contains(&m)).then(|| h * 60 + m)
    }
    /// "name":value, with a comma between them
    pub fn json(&self) -> String {
        let minutes = self.minutes().map_or("null".into(), |m| format!("{m}"));
        let distance = if (0.0..1e6).contains(&self.distance) { format!("{:.1}", self.distance) } else { "null".into() };
        format!("\"minutes_left\":{minutes},\"distance_left\":{distance},\"distance_unit\":{},\"result\":{}", self.unit, self.result)
    }
}

/// What has been answered so far, as it came.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Values {
    pub power: Option<i32>,
    /// yaw, roll, pitch
    pub movement: Option<[i32; 3]>,
    pub arrival: Option<Arrival>,
    pub mileage: Option<i32>,
    /// The direction and the speed that came with the mileage.
    pub beside: [i32; 2],
}

#[derive(Clone, Copy, Default)]
struct One { asked: u32, first: u32, seq: u32, taken: u32, well: bool }
/// Asking for the speed anew. `off`: when it was let go, 0 if it is not.
#[derive(Clone, Copy, PartialEq)]
enum Stage { New, Goes, LeftOut }
#[derive(Clone, Copy)]
struct Speed { stage: Stage, last: u32, off: u32, first: u32 }
/// When the mileage and the speed were last written to the log, and the mileage's three numbers then.
#[derive(Clone, Copy)]
struct Told { mileage: u32, speed: u32, words: [u32; 3] }
#[derive(Clone, Copy)]
struct State { began: u32, next: usize, last: u32, again: u32, tries: [u8; 4], one: [One; 4], values: Values, lines: u32, news: bool, speed: Speed, told: Told }
struct Shared(Cell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(Cell::new(State {
    began: 0, next: 0, last: 0, again: 0, tries: [0; 4], one: [One { asked: 0, first: 0, seq: 0, taken: 0, well: false }; 4],
    values: Values { power: None, movement: None, arrival: None, mileage: None, beside: [0; 2] }, lines: 0, news: false,
    speed: Speed { stage: Stage::New, last: 0, off: 0, first: 0 }, told: Told { mileage: 0, speed: 0, words: [0; 3] },
}));

pub fn values() -> Values { STATE.0.get().values }
/// The car's own speed in km/h. None if none came of late. Not from within `beat`: what that has just taken is kept only at its end.
pub fn speed() -> Option<i32> {
    let s = STATE.0.get();
    let (taken, kmh) = (s.one[MILEAGE].taken, s.values.beside[1]);
    (taken != 0 && now().wrapping_sub(taken) < FRESH_MS && (0..=300).contains(&kmh)).then_some(kmh)
}
/// Once after the power mode is another one: worth telling soon.
pub fn news() -> bool {
    let mut s = STATE.0.get();
    let news = core::mem::take(&mut s.news);
    STATE.0.set(s);
    news
}

/// "0.9.13-beta 0100": how often each was begun without going well, in this version.
fn kept() -> [u8; 4] {
    let raw = unit::read(TRIES).unwrap_or_default();
    match raw.strip_prefix(format!("{} ", env!("CARGO_PKG_VERSION")).as_bytes()) {
        Some(n) if n.len() == 4 && n.iter().all(u8::is_ascii_digit) => core::array::from_fn(|i| n[i] - b'0'),
        _ => [0; 4],
    }
}
fn keep(n: &[u8; 4]) { unit::write(TRIES, format!("{} {}{}{}{}", env!("CARGO_PKG_VERSION"), n[0], n[1], n[2], n[3]).as_bytes()); }

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    let (mut s, t) = (STATE.0.get(), now());
    if s.began == 0 { s.began = t.max(1); s.tries = kept() }
    if s.next < 4 && t.wrapping_sub(s.began) >= BEGIN_MS && (s.next == 0 || t.wrapping_sub(s.last) >= NEXT_MS) {
        let (i, name) = (s.next, WHAT[s.next].0);
        (s.next, s.last, s.again) = (i + 1, t, t);
        if s.tries[i] >= MOST_TRIES { log(&format!("[unit] {name}: left out, it did not go well three times")) } else {
            s.tries[i] += 1;
            keep(&s.tries);
            log(&format!("[unit] {name}: asks")); // the last line, should it end the app
            if unsafe { ihu_x_unit_ask(i as i32) } == 1 { s.one[i].asked = t.max(1) } else {
                log(&format!("[unit] {name}: this unit does not have what it needs"));
                s.tries[i] = 0;
                keep(&s.tries);
            }
        }
    }
    for (i, (name, every)) in WHAT.into_iter().enumerate() {
        let o = &mut s.one[i];
        if o.asked == 0 { continue }
        if !o.well && (o.first != 0 && t.wrapping_sub(o.first) >= WELL_MS || t.wrapping_sub(o.asked) >= QUIET_MS) {
            o.well = true;
            s.tries[i] = 0;
            keep(&s.tries);
            log(&format!("[unit] {name}: {}", if o.first != 0 { "goes well" } else { "no answer yet" }));
        }
        if o.taken != 0 && t.wrapping_sub(o.taken) < every { continue }
        let mut w = [0u32; WORDS];
        let seq = unsafe { ihu_x_unit_answer(i as i32, w.as_mut_ptr()) };
        if seq == 0 || seq == o.seq { continue }
        (o.seq, o.taken) = (seq, t.max(1));
        if o.first == 0 { o.first = t.max(1) }
        let (before, v) = (s.values, &mut s.values);
        match i {
            0 => v.power = Some(w[0] as i32),
            1 => v.movement = Some([w[0] as i32, w[1] as i32, w[2] as i32]),
            2 => v.arrival = Some(Arrival::new(&w)),
            _ => {
                (v.beside, v.mileage) = ([w[0] as i32, w[1] as i32], Some(w[2] as i32));
                let (kmh, here) = (w[1] as i32, gps_now());
                let drives = kmh >= DRIVES_KMH as i32 || here.is_some_and(|v| v >= DRIVES_KMH);
                if drives && s.lines < 1000 && (s.told.speed == 0 || t.wrapping_sub(s.told.speed) >= TELL_MS) {
                    s.told.speed = t.max(1);
                    log(&format!("[unit] speed: {kmh}, position {} km/h", here.map_or("-".into(), |v| format!("{v:.0}"))));
                }
            }
        }
        s.news |= before.power != s.values.power;
        let tell = if i != MILEAGE { before != s.values } else {
            let due = s.told.mileage == 0 || s.told.words != w[..3] && t.wrapping_sub(s.told.mileage) >= TELL_MS;
            if due { (s.told.mileage, s.told.words) = (t.max(1), [w[0], w[1], w[2]]) }
            due
        };
        if tell && s.lines < 1000 {
            s.lines += 1;
            let n = [1, 3, 13, 3][i];
            log(&format!("[unit] {name}: {:?}", w[..n].iter().map(|n| *n as i32).collect::<alloc::vec::Vec<_>>()));
        }
    }
    // the power mode and the arrival are told once for each time they are asked for
    if s.next > 0 && t.wrapping_sub(s.again) >= AGAIN_MS { s.again = t; unsafe { ihu_x_unit_again() } }
    let o = s.one[MILEAGE];
    if o.asked != 0 && o.well { ask_speed(&mut s.speed, if o.taken != 0 { o.taken } else { o.asked }, t, log) }
    STATE.0.set(s);
}

/// The way out if the car drives and no speed comes; `since`: the last one, or when it was first asked for.
/// The first time is noted before it is done, so that it is left out in this version should it end the app.
fn ask_speed(v: &mut Speed, since: u32, t: u32, log: &dyn Fn(&str)) {
    let done = concat!(env!("CARGO_PKG_VERSION"), " well");
    if v.off != 0 { // also if the car stands by now: it is not to stay without
        if t.wrapping_sub(v.off) < LET_GO_MS { return }
        v.off = 0;
        if unsafe { ihu_x_speed_again(1) } != 1 { log("[unit] speed: this unit does not have what it needs"); v.stage = Stage::LeftOut }
        return
    }
    if v.first != 0 && t.wrapping_sub(v.first) >= WELL_MS { v.first = 0; unit::write(SPEED_FILE, done.as_bytes()); }
    if v.stage == Stage::LeftOut || t.wrapping_sub(since) < SPEED_MS || v.last != 0 && t.wrapping_sub(v.last) < SPEED_MS { return }
    if !gps_now().is_some_and(|v| v >= DRIVES_KMH) { return }
    if v.stage == Stage::New {
        let under_way = concat!(env!("CARGO_PKG_VERSION"), " asks");
        let kept = unit::read(SPEED_FILE);
        if kept.as_deref() == Some(under_way.as_bytes()) { log("[unit] speed: left out, the app ended when it asked again"); v.stage = Stage::LeftOut; return }
        if kept.as_deref() != Some(done.as_bytes()) {
            if !unit::write(SPEED_FILE, under_way.as_bytes()) { v.stage = Stage::LeftOut; return }
            v.first = t.max(1);
        }
        v.stage = Stage::Goes;
        log("[unit] speed: asks again");
    }
    v.last = t.max(1);
    if unsafe { ihu_x_speed_again(0) } == 1 { v.off = t.max(1) } else { log("[unit] speed: this unit does not have what it needs"); v.stage = Stage::LeftOut }
}
