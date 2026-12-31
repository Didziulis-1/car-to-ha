// SPDX-License-Identifier: GPL-3.0-only
//! "Rear window heating (test)": a button that shows whether the app can switch anything in the car at all, and the only thing in the app
//! that sends anything towards the car. It switches the heating of the rear window on and, after `ON_MS`, off again, with the command
//! that VehicleFunction.exe of a 3.0 sends when the car's own button for it is pressed: A80A with 1 or 0. host/victoria.cpp can send
//! nothing else.
//!
//! It is blind: the car answers to its own program only, so the driver has to look at the lamp of the heating. Never by itself, and not
//! from Home Assistant: only by two taps, while the car stands, and not again in this version if the app ended during it. If that
//! happens the heating may still be on: nothing here can switch it off then, so the button says what to do.

use alloc::{format, string::String};
use core::cell::RefCell;

use crate::{telemetry::{self, now, source, Source}, unit};

extern "C" { fn ihu_x_rear_window(on: i32) -> i32; }

const FILE: &str = "rear-window-test.txt";
const ON_MS: u32 = 15_000;
const ASKED_MS: u32 = 5000;
const BOUNCE_MS: u32 = 500; // as in src/buttons.rs
/// If the unit did not take the command to switch it off, it gets it again, so often and so far apart.
const AGAIN_MS: u32 = 1000;
const MOST_OFF: u8 = 5;

/// `on`: what the unit said to it, 0 if it took it. `offs`: how often off was sent.
struct Run { since: u32, on: i32, offs: u8 }
enum State { Idle, Asked(u32), Running(Run), Told(bool, String) }
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(State::Idle));

/// What stands in the file while the test is under way.
fn running() -> String { format!("{} running", env!("CARGO_PKG_VERSION")) }
fn stands() -> Option<bool> { telemetry::speed_now().map(|v| v < 1.0) }

fn may() -> Result<(), &'static str> {
    if source() != Source::Car { return Err("This needs the car") }
    if unit::read(FILE).is_some_and(|b| b == running().as_bytes()) { return Err("The app ended during this test, so it is left out. If the rear window heating is still on, switch it off with the car's own button") }
    match stands() { None => Err("Not known whether the car stands: it needs the position"), Some(false) => Err("Only while the car stands"), _ => Ok(()) }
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
        Ok(()) if !unit::write(FILE, running().as_bytes()) => State::Told(false, "Not begun: nothing can be saved".into()),
        Ok(()) => {
            log("[rear] sends on"); // the last line, should it end the app
            let on = unsafe { ihu_x_rear_window(1) };
            log(&format!("[rear] sent: {on}"));
            if on == -1 { unit::write(FILE, b"well"); State::Told(false, "This unit does not have what it needs. Nothing was sent".into()) }
            else { State::Running(Run { since: now(), on, offs: 0 }) } // whatever was said, off is sent too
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
    if if r.offs == 0 { gone < ON_MS && stands() != Some(false) } else { gone < AGAIN_MS } { return }
    let off = unsafe { ihu_x_rear_window(0) };
    log(&format!("[rear] sends off: {off}"));
    (r.offs, r.since) = (r.offs + 1, t);
    if off != 0 && r.offs < MOST_OFF { return }
    unit::write(FILE, b"well");
    let text = if off != 0 { "The unit did not take the command to switch it off. If the heating is on, switch it off with the car's own button" }
        else if r.on != 0 { "The unit did not take the command to switch it on" }
        else { "Sent: on, and then off. If the lamp of the rear window heating came on and went out, it works. If it is still on, use the car's own button" };
    log(&format!("[rear] ended. {text}"));
    *it = State::Told(off == 0 && r.on == 0, text.into());
}

/// As one of `buttons::shown`, and what stands below it.
pub fn shown() -> ((&'static str, &'static str, i32), String) {
    let it = &*IT.0.borrow();
    let (note, how) = match it {
        State::Idle => ("15 seconds, while parked: watch its lamp", 0),
        State::Asked(_) => ("Tap again to confirm", 1),
        State::Running(r) => (if r.offs == 0 { "On was sent: watch the lamp" } else { "Off was sent…" }, 2),
        State::Told(true, _) => ("Sent", 3),
        State::Told(false, _) => ("Look below", 4),
    };
    (("Rear window heating (test)", note, how), match it { State::Told(_, text) => text.clone(), _ => String::new() })
}
