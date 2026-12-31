// SPDX-License-Identifier: GPL-3.0-only
//! Looks once a minute at two numbers in the memory of one of the unit's own programs, for src/oil.rs and src/service.rs. What is looked
//! at, and how it is made sure that it is the program of which that is known, is in host/victoria.cpp. Nothing is written there.
//!
//! Each has its own file that counts the starts: should the app end while it looks for the first time, that one is left out after three
//! starts, and the other stays.

use alloc::format;
use core::cell::Cell;

use crate::{telemetry::{now, source, Source}, unit};

extern "C" { fn ihu_x_vehicle_ready() -> i32; }

const MOST_TRIES: u8 = 3;
const EVERY_MS: u32 = 60_000;
const MOST_LINES: u32 = 100;
/// What the host says, as in host/victoria.h.
pub const READ: i32 = 1;
const ANOTHER: i32 = -3;

/// What the host said, the two numbers, the error.
pub type Look = (i32, i32, i32, u32);
/// `at`: when it began, then when it last looked. `looking`: another thread is at it. `came`: what that one has brought.
#[derive(Clone, Copy)]
struct State { stage: u8, at: u32, looking: bool, came: Option<Look>, last: Option<Look>, lines: u32 }
pub struct Peek {
    /// In the log, and the file with the tries.
    name: &'static str, file: &'static str,
    /// So long after the first beat, so that the log tells which one it was, should the app end.
    begin_ms: u32,
    read: unsafe extern "C" fn(*mut i32, *mut i32, *mut u32) -> i32,
    state: Cell<State>,
}
unsafe impl Sync for Peek {} // the GUI thread only; the other thread gets nothing but `read`

impl Peek {
    pub const fn new(name: &'static str, file: &'static str, begin_ms: u32, read: unsafe extern "C" fn(*mut i32, *mut i32, *mut u32) -> i32) -> Peek {
        Peek { name, file, begin_ms, read, state: Cell::new(State { stage: 0, at: 0, looking: false, came: None, last: None, lines: 0 }) }
    }

    /// Call on every beat. What a look has brought, once for each that found the numbers, and what the look before it had brought.
    pub fn beat(&'static self, log: &dyn Fn(&str)) -> Option<(Look, Option<Look>)> {
        if source() != Source::Car { return None }
        let (mut s, t, name) = (self.state.get(), now(), self.name);
        let version = env!("CARGO_PKG_VERSION");
        match s.stage {
            0 if s.at == 0 => s.at = t.max(1),
            0 if t.wrapping_sub(s.at) >= self.begin_ms => {
                let kept = unit::read(self.file);
                let tries = (1..=MOST_TRIES).find(|n| kept.as_ref().is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
                s.stage = 3;
                if tries == MOST_TRIES { log(&format!("[{name}] left out: the app ended at three starts when it looked")) }
                else if unsafe { ihu_x_vehicle_ready() } != 1 { log(&format!("[{name}] this unit does not have what it needs")) }
                else if !unit::write(self.file, format!("{version} {}", tries + 1).as_bytes()) { log(&format!("[{name}] left out: nothing can be saved")) }
                else {
                    log(&format!("[{name}] looks into the unit's program")); // the last line, should it end the app
                    (s.stage, s.at) = (1, t.wrapping_sub(EVERY_MS));
                }
            }
            _ => {}
        }
        let mut found = None;
        if let Some(look) = s.came.take() {
            let before = s.last.replace(look);
            s.looking = false;
            if s.stage == 1 { unit::write(self.file, b"well"); s.stage = 2 }
            if look.0 == ANOTHER { s.stage = 3 }
            if before != Some(look) && s.lines < MOST_LINES {
                s.lines += 1;
                let (said, one, two, error) = look;
                log(&match said {
                    READ => format!("[{name}] the unit has {one} and {two}"),
                    0 => format!("[{name}] the unit's program has nothing yet"),
                    -1 => format!("[{name}] the unit's program does not run"),
                    -2 => format!("[{name}] the unit does not let the app look: error {error}"),
                    ANOTHER => format!("[{name}] another version of the unit's program: {error:X} differs. It is left alone"),
                    -5 => format!("[{name}] a step does not lead to {error:X}: nothing is taken"),
                    _ => format!("[{name}] the look went wrong: error {error}"),
                });
            }
            if look.0 == READ { found = Some((look, before)) }
        }
        let due = (1..=2).contains(&s.stage) && !s.looking && t.wrapping_sub(s.at) >= EVERY_MS;
        if due { (s.at, s.looking) = (t, true) }
        self.state.set(s);
        if due { self.start() }
        found
    }

    /// On a second thread, as a list of all programs may take a while.
    fn start(&'static self) {
        let read = self.read;
        let started = unit::background(move |_| {
            let (mut one, mut two, mut error) = (0, 0, 0);
            let said = unsafe { read(&mut one, &mut two, &mut error) };
            (said, one, two, error)
        }, move |news| if let unit::News::Done(look) = news {
            let mut s = self.state.get();
            s.came = Some(look);
            self.state.set(s);
        });
        if started.is_none() {
            let mut s = self.state.get();
            s.looking = false; // again in a minute
            self.state.set(s);
        }
    }
}
