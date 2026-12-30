// SPDX-License-Identifier: GPL-3.0-only
//! "Rear window heating (test)": a button that shows whether the app can switch anything in the car at all. It switches the heating of
//! the rear window on and, after `ON_MS`, off again, with the command that VehicleFunction.exe of a 3.0 sends when the car's own button
//! for it is pressed: A80A with 1 or 0. The car answers with the message A886. host/victoria.cpp can send nothing else of the climate.
//!
//! As the voltage test: by two taps, once, in a car that stands, after messages have come, and not again if the app ended during it.
//! If that happens the heating may still be on: nothing here can switch it off then, so the button says what to do.

use alloc::{format, string::{String, ToString}, vec::Vec};
use core::cell::RefCell;

use crate::{signals, telemetry::now, unit, voltage::{self, ASKED_MS, BOUNCE_MS}};

extern "C" { fn ihu_x_rear_window(on: i32) -> i32; }

const FILE: &str = "rear-window-test.txt";
const ON_MS: u32 = 15_000;
/// How long to look at the answers after it was switched off.
const AFTER_MS: u32 = 5000;
/// The answer that it is on, and the one after which VehicleFunction.exe does not switch it on either.
const ON: u8 = 1;
const REFUSED: u8 = 3;

/// `open`: it was switched on and not off yet. `seen`: the answers that differ from the one before.
struct Run { since: u32, open: bool, before: Option<u8>, last: Option<u8>, seen: Vec<u8> }
enum State { Idle, Asked(u32), Running(Run), Told(bool, String) }
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(State::Idle));

pub fn runs() -> bool { matches!(*IT.0.borrow(), State::Running(_)) }

fn may() -> Result<(), &'static str> {
    if voltage::ended_during(FILE) { return Err("The app ended during this test, so it is left out. If the rear window heating is still on, switch it off with the car's own button") }
    voltage::may()?;
    if voltage::runs() { return Err("Not while the voltage is measured") }
    match signals::rear_answer() {
        Some(ON) => Err("The rear window heating is on already: switch it off first"),
        Some(REFUSED) => Err("The car does not allow the rear window heating now"),
        _ => Ok(()),
    }
}

pub fn tap(log: &dyn Fn(&str)) {
    let t = now();
    let sure = match &*IT.0.borrow() {
        State::Running(_) => return,
        State::Asked(at) if t.wrapping_sub(*at) < BOUNCE_MS => return,
        State::Asked(at) => t.wrapping_sub(*at) < ASKED_MS,
        _ => false,
    };
    let next = match may() {
        Err(why) => { log(&format!("[rear] no. {why}")); State::Told(false, why.into()) }
        Ok(()) if !sure => State::Asked(t),
        // before anything is sent, should it end the app
        Ok(()) if !unit::write(FILE, voltage::running().as_bytes()) => State::Told(false, "Not begun: nothing can be saved".into()),
        Ok(()) => {
            let before = signals::rear_answer();
            log(&format!("[rear] sends on; the answer was {before:?}")); // the last line, should it end the app
            let said = unsafe { ihu_x_rear_window(1) };
            log(&format!("[rear] sent: {said}"));
            // whatever was said, off is sent too, unless there was nothing to send with
            State::Running(Run { since: now(), open: said != -1, before, last: before, seen: Vec::new() })
        }
    };
    *IT.0.borrow_mut() = next;
}

/// Call on every beat, also while the tile is closed: what was switched on is to be switched off.
pub fn beat(log: &dyn Fn(&str)) {
    let it = &mut *IT.0.borrow_mut();
    let t = now();
    if matches!(it, State::Asked(at) if t.wrapping_sub(*at) >= ASKED_MS) { *it = State::Idle }
    let State::Running(r) = it else { return };
    let gone = t.wrapping_sub(r.since);
    let answer = signals::rear_answer();
    if let Some(n) = answer.filter(|_| answer != r.last) {
        log(&format!("[rear] the car answers {n}, {gone} ms after {}", if r.open { "on" } else { "off" }));
        r.last = answer;
        if r.seen.len() < 20 { r.seen.push(n) }
    }
    if r.open {
        if gone < ON_MS && voltage::stands() != Some(false) { return }
        let said = unsafe { ihu_x_rear_window(0) };
        log(&format!("[rear] sends off: {said}"));
        (r.open, r.since) = (false, t);
        return;
    }
    if gone < AFTER_MS { return }
    unit::write(FILE, b"well");
    let (worked, still) = (r.seen.contains(&ON), r.last == Some(ON));
    if still { log(&format!("[rear] still on, sends off again: {}", unsafe { ihu_x_rear_window(0) })) }
    let text = if still { "The car says that the heating is still on. Switch it off with the car's own button".to_string() }
        else if worked { "It worked: the car switched the heating on and off again".into() }
        else if r.seen.is_empty() { "The car did not answer. Look whether the heating's lamp is off".into() }
        else { format!("The car answered {:?}, but not that it was on", r.seen) };
    log(&format!("[rear] ended, {:?} before, then {:?}. {text}", r.before, r.seen));
    *it = State::Told(worked && !still, text);
}

/// As `voltage::shown`.
pub fn shown() -> ((&'static str, &'static str, i32), String) {
    let it = &*IT.0.borrow();
    let (note, how) = match it {
        State::Idle => ("On for 15 seconds, while parked", 0),
        State::Asked(_) => ("Tap again to confirm", 1),
        State::Running(r) => (if r.open { "Switched on…" } else { "Switched off…" }, 2),
        State::Told(true, _) => ("Done", 3),
        State::Told(false, _) => ("Look below", 4),
    };
    (("Rear window heating (test)", note, how), match it { State::Told(_, text) => text.clone(), _ => String::new() })
}
