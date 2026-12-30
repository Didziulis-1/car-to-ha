// SPDX-License-Identifier: GPL-3.0-only
//! "Read battery voltage (test)": a button, and with the one of src/rear.rs the only thing in the app that sends anything towards the car. It has the unit's second
//! processor measure two voltages, with the command that the unit's own diagnosis, Diag.exe, uses for it; host/victoria.cpp can send
//! nothing but the four pairs of bytes that begin and end these two. Which of the two is the battery is not known.
//!
//! Never by itself, and not from Home Assistant: only by two taps, once for each, while the car stands, and only after the car's
//! messages have been seen to reach the app, as the answer is one of them. Each measurement that was begun is ended, answered or
//! not. If the app ends during a test, the same version does not offer it again.

use alloc::{format, string::{String, ToString}};
use core::cell::RefCell;

use crate::{oil, rear, signals, telemetry::{self, now, source, Source}, trip::iso, unit};

extern "C" {
    fn ihu_x_voltage_send(which: i32, end: i32) -> i32;
    fn ihu_x_voltage_answer(which: i32) -> i32;
}

const FILE: &str = "voltage-test.txt";
/// The first byte of the command and of its answer.
const WHICH: [&str; 2] = ["10", "09"];
const WAITS_MS: u32 = 5000;
/// Between the end of one and the beginning of the next.
const PAUSE_MS: u32 = 1000;
pub const ASKED_MS: u32 = 5000;
pub const BOUNCE_MS: u32 = 500; // as in src/buttons.rs

/// What a test brought: for each of the two the byte as it came, and when.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Volts { pub raw: [Option<u8>; 2], utc: u32 }
impl Volts {
    /// In tenths of a volt. 255 is none.
    pub fn volts(&self, which: usize) -> Option<f64> { self.raw[which].filter(|n| *n != 255).map(|n| n as f64 / 10.0) }
    /// "name":value, with a comma between them
    pub fn json(&self) -> String {
        let n = |i: usize| self.raw[i].map_or("null".into(), |n| format!("{n}"));
        let measured = if self.utc != 0 { format!("\"{}\"", iso(self.utc)) } else { "null".into() };
        format!("\"raw_10\":{},\"raw_09\":{},\"measured\":{measured}", n(0), n(1))
    }
    fn text(&self) -> String {
        let v = |i: usize| self.volts(i).map_or("no answer".into(), |v| format!("{v:.1} V"));
        format!("First: {}. Second: {}", v(0), v(1))
    }
}

/// `open`: it was begun and is not ended yet.
#[derive(Clone, Copy)]
struct Run { which: usize, since: u32, open: bool, before: i32, got: Volts }
enum State { Idle, Asked(u32), Running(Run), Told(bool, String) }
struct Shared(RefCell<(State, Option<Volts>, bool)>); // the state, the last result, and whether there is news
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new((State::Idle, None, false)));

pub fn value() -> Option<Volts> { IT.0.borrow().1 }
/// Once after a test: worth telling soon.
pub fn news() -> bool { core::mem::take(&mut IT.0.borrow_mut().2) }

pub fn runs() -> bool { matches!(IT.0.borrow().0, State::Running(_)) }
/// What stands in the file of a test while it is under way.
pub fn running() -> String { format!("{} running", env!("CARGO_PKG_VERSION")) }
/// By the position. The car's own speed, if it comes, can only say no: it was not tried yet.
pub fn stands() -> Option<bool> {
    if signals::speed().is_some_and(|v| v >= 1.0) { return Some(false) }
    telemetry::speed_now().map(|v| v < 1.0)
}

pub fn ended_during(file: &str) -> bool { unit::read(file).is_some_and(|b| b == running().as_bytes()) }
/// Whether a test that sends may be made, for src/rear.rs too.
pub fn may() -> Result<(), &'static str> {
    if source() != Source::Car { return Err("This needs the car") }
    if !oil::hears() { return Err("Not yet: no messages of the car have come, and the answer would be one") }
    match stands() { None => Err("Not known whether the car stands: it needs the position"), Some(false) => Err("Only while the car stands"), _ => Ok(()) }
}

fn begin(which: usize, got: Volts, log: &dyn Fn(&str)) -> Run {
    let before = unsafe { ihu_x_voltage_answer(which as i32) };
    log(&format!("[volt] sends {} 00", WHICH[which])); // the last line, should it end the app
    let said = unsafe { ihu_x_voltage_send(which as i32, 0) };
    log(&format!("[volt] sent: {said}"));
    Run { which, since: now(), open: said != -1, before, got }
}
fn end(r: &mut Run, log: &dyn Fn(&str)) {
    if !core::mem::take(&mut r.open) { return }
    let said = unsafe { ihu_x_voltage_send(r.which as i32, 1) };
    log(&format!("[volt] sends {} 01: {said}", WHICH[r.which]));
}

pub fn tap(log: &dyn Fn(&str)) {
    let t = now();
    let sure = match &IT.0.borrow().0 {
        State::Running(_) => return,
        State::Asked(at) if t.wrapping_sub(*at) < BOUNCE_MS => return,
        State::Asked(at) => t.wrapping_sub(*at) < ASKED_MS,
        _ => false,
    };
    let next = match if ended_during(FILE) { Err("The app ended during this test, so it is left out") } else { may() } {
        Ok(()) if rear::runs() => State::Told(false, "Not while the other test runs".into()),
        Err(why) => { log(&format!("[volt] no. {why}")); State::Told(false, why.into()) }
        Ok(()) if !sure => State::Asked(t),
        // before anything is sent, should it end the app
        Ok(()) if !unit::write(FILE, running().as_bytes()) => State::Told(false, "Not begun: nothing can be saved".into()),
        Ok(()) => State::Running(begin(0, Volts::default(), log)),
    };
    IT.0.borrow_mut().0 = next;
}

/// Call on every beat, also while the tile is closed: what was begun is to be ended.
pub fn beat(log: &dyn Fn(&str)) {
    let it = &mut *IT.0.borrow_mut();
    let t = now();
    if matches!(&it.0, State::Asked(at) if t.wrapping_sub(*at) >= ASKED_MS) { it.0 = State::Idle }
    let State::Running(r) = &mut it.0 else { return };
    let gone = t.wrapping_sub(r.since);
    let drives = stands() == Some(false);
    if r.open {
        let n = unsafe { ihu_x_voltage_answer(r.which as i32) };
        let came = n >= 0 && n != r.before;
        if !came && gone < WAITS_MS && !drives { return }
        if came { r.got.raw[r.which] = Some(n as u8) }
        log(&format!("[volt] {}: {:?} after {gone} ms", WHICH[r.which], r.got.raw[r.which]));
        end(r, log);
        r.since = t;
        return;
    }
    if r.which == 0 && !drives {
        if gone >= PAUSE_MS { *r = begin(1, r.got, log) }
        return;
    }
    unit::write(FILE, b"well");
    r.got.utc = telemetry::time_now();
    let got = r.got;
    let any = (0..2).any(|i| got.volts(i).is_some());
    log(&format!("[volt] ended. {}", got.text()));
    // a test without an answer does not take the last result away
    if any { (it.1, it.2) = (Some(got), true) }
    it.0 = State::Told(any, if any { got.text() } else { "No answer came".to_string() });
}

/// As one of `buttons::shown`, and what stands below it.
pub fn shown() -> ((&'static str, &'static str, i32), String) {
    let it = &IT.0.borrow().0;
    let (note, how) = match it {
        State::Idle => ("Only while parked", 0),
        State::Asked(_) => ("Tap again to confirm", 1),
        State::Running(_) => ("Measuring…", 2),
        State::Told(true, _) => ("Done", 3),
        State::Told(false, _) => ("Look below", 4),
    };
    (("Read battery voltage (test)", note, how), match it { State::Told(_, text) => text.clone(), _ => String::new() })
}
