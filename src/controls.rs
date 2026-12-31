// SPDX-License-Identifier: GPL-3.0-only
//! "Test in the car": buttons that try what the app may be able to switch in the car. Each switches one thing and, after a while, puts
//! back what was set before, with the command that VehicleFunction.exe of a 3.0 sends for the same thing. host/victoria.cpp has the
//! commands and what may go with them, and can send nothing else. What went well in a car has moved to src/climate.rs.
//!
//! These did not on 31 December 2026: the unit took the commands, but nothing was noticed. The bytes are those of the unit's own program,
//! so they are now tried for longer and with more, as 15 s of a warmer seat cannot be felt; and the unit's screen does not show it, as it
//! shows what that program keeps. "Automatic air" puts nothing back: it ends the greatest defrosting, which the "Auto climate" of
//! 0.9.15 and 0.9.16 left on by mistake, and then lets the air go by itself.
//!
//! The car answers to its own program only. Some of what is set can be read, though, and then the button says whether that changed;
//! else the driver has to look. Never by itself, and not from Home Assistant: only by two taps, while the car stands, one at a time,
//! and one during which the app ended is not done again in this version. Then what it switched may still be on: nothing here can
//! put it back, so the button says what to do.

use alloc::{format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::{choices, climate, settings, telemetry::{self, now, source, Source}, unit};

extern "C" { fn ihu_x_control(which: i32, value: i32) -> i32; }

const FILE: &str = "control-test.txt";
const ASKED_MS: u32 = 5000;
const BOUNCE_MS: u32 = 500; // as in src/buttons.rs
/// If the unit did not take the command that puts it back, it gets it again, so often and so far apart.
const AGAIN_MS: u32 = 1000;
const MOST_BACK: u8 = 5;

/// What it does. The number of each in `ihu_x_control` is `number`.
#[derive(Clone, Copy, PartialEq)]
enum What { SeatDriver, SeatPassenger, Temperature, Conditioning, AutomaticAir }
use What::*;

/// Its name, and what is to be seen. In the order of the screen.
const ALL: [(What, &str, &str); 5] = [
    (SeatDriver, "Driver's seat", "Heating 3, 2 min"),
    (SeatPassenger, "Passenger seat", "Heating 3, 2 min"),
    (Temperature, "Temperature", "Driver: 5 °C, 2 min"),
    (Conditioning, "Air conditioning", "Feel the air, 60 s"),
    (AutomaticAir, "Automatic air", "Ends max defrost too"),
];

impl What {
    fn number(self) -> i32 {
        match self { SeatDriver => 1, SeatPassenger => 2, Temperature => 6, Conditioning => 8, AutomaticAir => 10 }
    }
    /// It has to be felt. The automatic air is only the time between its two commands.
    fn lasts(self) -> u32 { match self { SeatDriver | SeatPassenger | Temperature => 120_000, Conditioning => 60_000, AutomaticAir => 1000 } }
    /// What the unit has as set now, if that can be read.
    fn reading(self) -> Option<i32> {
        let v = choices::values();
        let get = |key| choices::get(&v, key);
        match self {
            SeatDriver => get("seat_heat_driver"),
            Conditioning => get("air_conditioning"),
            Temperature => settings::values().filter(|v| settings::driver_set(v).is_some()).map(|v| v[6]),
            SeatPassenger | AutomaticAir => None,
        }
    }
    /// What to send, and what to send afterwards.
    fn plan(self) -> Result<(i32, i32), &'static str> {
        const UNKNOWN: &str = "What is set now cannot be read yet, so it could not be put back. Try again in a minute";
        let set = self.reading();
        Ok(match self {
            AutomaticAir => (0, 1), // the end of the greatest defrosting, then the air by itself
            SeatDriver => (3, set.filter(|n| (0..=3).contains(n)).ok_or(UNKNOWN)?),
            SeatPassenger => (3, 0), // it has no reading
            Temperature => match set.ok_or(UNKNOWN)? { // in halves of a degree
                n @ 4..=14 => (n + 10, n),
                n @ 15..=24 => (n - 10, n),
                _ => return Err("Set a temperature between LO and HI first"), // LO and HI
            },
            Conditioning => { let n = set.filter(|n| (0..=1).contains(n)).ok_or(UNKNOWN)?; (1 - n, n) }
        })
    }
}

/// `on`: what the unit said to it, 0 if it took it. `backs`: how often it was put back. `read`: what could be read before, and since.
struct Run { which: usize, since: u32, on: i32, backs: u8, back: i32, read: Option<i32>, seen: Option<i32>, stop: bool }
enum State { Idle, Asked(usize, u32), Running(Run), Told(usize, bool, String) }
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(State::Idle));

/// What stands in the file while a test is under way. With its name: its place in `ALL` may be another in another version.
fn running(which: usize) -> String { format!("{} {} running", env!("CARGO_PKG_VERSION"), ALL[which].1) }
/// Or why nothing may be switched on. For src/climate.rs too.
pub fn stands() -> Result<(), &'static str> {
    match telemetry::speed_now().map(|v| v < 1.0) { None => Err("Not known whether the car stands: it needs the position"), Some(false) => Err("Only while the car stands"), _ => Ok(()) }
}
/// Whether the automatic air is between its two commands: src/climate.rs leaves the fan and the air alone meanwhile.
pub fn tries_air() -> bool { matches!(&*IT.0.borrow(), State::Running(r) if ALL[r.which].0 == AutomaticAir) }

fn may(which: usize) -> Result<(i32, i32), &'static str> {
    if source() != Source::Car { return Err("This needs the car") }
    if unit::read(FILE).is_some_and(|b| b == running(which).as_bytes()) { return Err("The app ended during this test, so it is left out. If it is still switched on, switch it off with the car's own button") }
    stands()?;
    ALL[which].0.plan()
}

/// One tap asks, the second begins it, and a third puts it back before its time.
pub fn tap(which: usize, log: &dyn Fn(&str)) {
    let Some(&(what, name, _)) = ALL.get(which) else { return };
    let t = now();
    let sure = match &mut *IT.0.borrow_mut() {
        State::Running(r) => { if r.which == which && t.wrapping_sub(r.since) >= AGAIN_MS { r.stop = true } return }
        State::Asked(w, at) if *w == which && t.wrapping_sub(*at) < BOUNCE_MS => return,
        State::Asked(w, at) => *w == which && t.wrapping_sub(*at) < ASKED_MS,
        _ => false,
    };
    let next = match may(which) {
        Err(why) => { log(&format!("[control] {name}: no. {why}")); State::Told(which, false, why.into()) }
        Ok(_) if !sure => State::Asked(which, t),
        // before anything is sent, should it end the app
        Ok(_) if !unit::write(FILE, running(which).as_bytes()) => State::Told(which, false, "Not begun: nothing can be saved".into()),
        Ok((value, back)) => {
            let read = what.reading();
            log(&format!("[control] {name}: sends {value}, was {}", told(read))); // the last line, should it end the app
            let run = |on| State::Running(Run { which, since: now(), on, backs: 0, back, read, seen: None, stop: false });
            *IT.0.borrow_mut() = run(0); // before it is sent, so that nothing that comes in between sends it twice
            let on = unsafe { ihu_x_control(what.number(), value) };
            log(&format!("[control] {name}: sent: {on}"));
            if on < 0 { unit::write(FILE, b"well"); State::Told(which, false, "This unit does not have what it needs. Nothing was sent".into()) }
            else { run(on) } // whatever was said, it is put back too
        }
    };
    *IT.0.borrow_mut() = next;
}
fn told(n: Option<i32>) -> String { n.map_or("not readable".into(), |n| format!("{n}")) }

/// Call on every beat, also while the tile is closed: what was switched is to be put back.
pub fn beat(log: &dyn Fn(&str)) {
    let t = now();
    let (which, since, backs, read, seen, stop) = match &mut *IT.0.borrow_mut() {
        State::Running(r) => (r.which, r.since, r.backs, r.read, r.seen, r.stop),
        it => { if matches!(it, State::Asked(_, at) if t.wrapping_sub(*at) >= ASKED_MS) { *it = State::Idle } return }
    };
    let (what, name, _) = ALL[which];
    let gone = t.wrapping_sub(since);
    if backs == 0 && seen.is_none() {
        if let (Some(a), Some(b)) = (read, what.reading()) { if a != b {
            if let State::Running(r) = &mut *IT.0.borrow_mut() { r.seen = Some(b) }
            log(&format!("[control] {name}: the car's reading went from {a} to {b}"));
        } }
    }
    let drives = telemetry::speed_now().is_some_and(|v| v >= 1.0);
    if if backs == 0 { gone < what.lasts() && !stop && !drives } else { gone < AGAIN_MS } { return }
    // noted before it is sent, as in `tap`
    let (on, back, seen) = match &mut *IT.0.borrow_mut() { State::Running(r) => { (r.backs, r.since) = (backs + 1, t); (r.on, r.back, r.seen) } _ => return };
    let off = unsafe { ihu_x_control(what.number(), back) };
    log(&format!("[control] {name}: sends {}{back}: {off}", if what == AutomaticAir { "" } else { "back " }));
    if what == AutomaticAir && off == 0 { climate::air_is_automatic() }
    if off != 0 && backs + 1 < MOST_BACK { return }
    unit::write(FILE, b"well");
    let ok = off == 0 && on == 0;
    let text = if what == AutomaticAir { if ok { "Sent. The air should be automatic now".into() } else { "The unit did not take the command".into() } }
        else if off != 0 { "The unit did not take the command to put it back. Use the car's own button".into() }
        else if on != 0 { "The unit did not take the command".into() }
        else { match (read, seen) {
            (Some(a), Some(b)) => format!("It works: the car's reading went from {a} to {b}. Look whether it is as before now"),
            (Some(a), None) => format!("Sent, and put back. The car's reading stayed at {a}, so go by what the car did"),
            _ => "Sent, and put back. If you saw or felt it, it works. If it is still on, use the car's own button".into(),
        } };
    log(&format!("[control] {name}: ended. {text}"));
    *IT.0.borrow_mut() = State::Told(which, ok, text);
}

/// As `buttons::shown`, and what stands above them: always something, in a place that is always as high, as a button that moved between
/// the two taps would have the second one land on another.
pub fn shown() -> (Vec<(&'static str, &'static str, i32)>, String) {
    let it = &*IT.0.borrow();
    let all = ALL.iter().enumerate().map(|(i, &(_, name, idle))| {
        let (note, how) = match it {
            State::Asked(w, _) if *w == i => ("Tap again to confirm", 1),
            State::Running(r) if r.which == i && ALL[i].0 == AutomaticAir => ("Under way…", 2),
            State::Running(r) if r.which == i => (if r.backs == 0 { "Sent. Tap to end it" } else { "Putting it back…" }, 2),
            State::Told(w, true, _) if *w == i => ("Done: see above", 3),
            State::Told(w, false, _) if *w == i => ("Not done: see above", 4),
            _ => (idle, 0),
        };
        (name, note, how)
    }).collect();
    (all, match it {
        State::Told(w, _, text) => format!("{}: {text}.", ALL[*w].1),
        _ => "These send to the car: only while parked, one at a time, after a second tap. All but Automatic air are put back by themselves. The seats need the engine running.".into(),
    })
}
