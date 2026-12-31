// SPDX-License-Identifier: GPL-3.0-only
//! A list in Home Assistant of more numbers to look at, so that one that was found needs no new version of the app. It is a dropdown helper,
//! `input_select.car_to_ha_list`: its first option is "car-to-ha-list 1", and each further one is a line:
//!
//!     name | title | unit | program | code | steps | kind
//!     service_days | Days to service | d | telematics.exe | C5BC4=E59F3004 C5BC8=E5930000 C5BD0=1A540C | 1A540C:160014 > 14:120824 > 2C:131544 > 2CC:12C7CC > 30 | i32
//!
//! name: of the sensor. unit: "-" for none. program: one of `PROGRAMS`. code: words that have to stand in that very version of the program, at
//! least three, else it is left alone. steps: a place that has a pointer, from there on a place in what it points to, and so on; after a colon the
//! first word of what is there, if it is known. The last one is the place of the number. All in hexadecimal. kind: u8, i8, u16, i16, u32 or i32, then
//! if wanted a factor, "x0.5", and numbers that mean nothing, "not0 not-1".
//!
//! It can only read, one number a line, no more than `MOST` lines, and only out of those programs. Nothing that it says is run, and
//! nothing can be sent to the car with it. The last good list is kept for when the car is offline. Should the app end while it looks at a line
//! for the first time after a start, that line is left out after three such starts, until it is changed.

use alloc::{format, string::{String, ToString}, vec::Vec};
use core::{cell::RefCell, ffi::{c_char, CStr}};

use crate::{telemetry::{now, source, Source}, unit};

extern "C" {
    fn ihu_x_vehicle_ready() -> i32;
    fn ihu_x_list_read(program: *const c_char, known: *const [u32; 2], n_known: i32, steps: *const [u32; 2], n_steps: i32, place: u32, word: *mut u32, error: *mut u32) -> i32;
}

/// What Home Assistant is asked: the options, and a line that shows that they came whole. Nothing if there is no such helper.
pub const TEMPLATE: &[u8] = br#"{"template":"{% set o = state_attr('input_select.car_to_ha_list','options') %}{% if o %}{{ o | join('\n') }}\nend{% endif %}"}"#;
const FIRST: &str = "car-to-ha-list 1";
const PROGRAMS: [&CStr; 6] = [c"vehiclefunction.exe", c"telematics.exe", c"diag.exe", c"qtarbiter.exe", c"dimmanager.exe", c"hmimanager.exe"];
/// Sensors that are not among `ha::items`, which a line may not take the place of.
const TAKEN: [&str; 6] = ["speed", "heading", "gear", "log", "gps", "gps_late"];
const MOST: usize = 16;
const FILE: &str = "list";
const TRIES: &str = "list-tries.txt";
const MOST_TRIES: u8 = 3;
/// After src/peek.rs, so that the log tells which one it was, should the app end.
const BEGIN_MS: u32 = 75_000;
const EVERY_MS: u32 = 60_000;
const ASK_MS: u32 = 180_000;
const MOST_LINES: u8 = 20;
/// As in host/victoria.h.
const READ: i32 = 1;
const ANOTHER: i32 = -3;

#[derive(Clone, Copy, PartialEq)]
struct Kind { bytes: u32, signed: bool }
#[derive(Clone)]
struct Line { sum: u32, name: String, title: String, unit: String, program: &'static CStr, known: Vec<[u32; 2]>, steps: Vec<[u32; 2]>, place: u32, kind: Kind, factor: f64, digits: usize, not: Vec<i64> }

fn hex(s: &str) -> Option<u32> { let s = s.trim(); (!s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(s, 16).ok())? }
fn pair(s: &str, by: char) -> Option<[u32; 2]> { let (a, b) = s.split_once(by)?; Some([hex(a)?, hex(b)?]) }

impl Line {
    fn new(text: &str) -> Result<Line, &'static str> {
        let part: Vec<&str> = text.split('|').map(str::trim).collect();
        let &[name, title, unit, program, code, steps, kind] = &part[..] else { return Err("not seven parts") };
        if !(1..=30).contains(&name.len()) || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') || TAKEN.contains(&name) { return Err("name") }
        let plain = |s: &str, most: usize| (1..=most).contains(&s.chars().count()) && !s.chars().any(|c| c == '"' || c == '\\' || c.is_control());
        if !plain(title, 40) { return Err("title") }
        if !plain(unit, 10) { return Err("unit") }
        let program = PROGRAMS.into_iter().find(|p| p.to_str().is_ok_and(|p| p.eq_ignore_ascii_case(program))).ok_or("program")?;
        let known: Vec<[u32; 2]> = code.split_whitespace().map(|w| pair(w, '=').filter(|w| w[0] % 4 == 0)).collect::<Option<_>>().ok_or("code")?;
        if !(3..=16).contains(&known.len()) { return Err("code") }
        let mut steps: Vec<&str> = steps.split('>').collect();
        let place = steps.pop().and_then(hex).ok_or("steps")?;
        let steps: Vec<[u32; 2]> = steps.into_iter().map(|s| if s.contains(':') { pair(s, ':') } else { Some([hex(s)?, 0]) }).collect::<Option<_>>().ok_or("steps")?;
        if steps.len() > 8 || steps.iter().any(|s| s[0] % 4 != 0) || steps.iter().skip(1).any(|s| s[0] > 0x10_0000) || !steps.is_empty() && place > 0x10_0000 { return Err("steps") }
        let mut words = kind.split_whitespace();
        let kind = match words.next() { Some("u8") => (1, false), Some("i8") => (1, true), Some("u16") => (2, false), Some("i16") => (2, true), Some("u32") => (4, false), Some("i32") => (4, true), _ => return Err("kind") };
        let kind = Kind { bytes: kind.0, signed: kind.1 };
        if place % 4 + kind.bytes > 4 { return Err("the number lies across two words") }
        let (mut factor, mut digits, mut not) = (1.0, 0, Vec::new());
        for w in words {
            if let Some(f) = w.strip_prefix('x') {
                factor = f.parse::<f64>().ok().filter(|f| f.is_finite()).ok_or("factor")?;
                digits = f.split_once('.').map_or(0, |(_, d)| d.len().min(6));
            } else if let Some(n) = w.strip_prefix("not") { not.push(n.parse().map_err(|_| "kind")?) }
            else { return Err("kind") }
        }
        Ok(Line { sum: unit::checksum([text.as_bytes(), &[]]), name: name.into(), title: title.into(), unit: if unit == "-" { String::new() } else { unit.into() }, program, known, steps, place, kind, factor, digits, not })
    }
    /// Out of the whole word in which it lies.
    fn number(&self, word: u32) -> i64 {
        let up = 32 - 8 * self.kind.bytes;
        let top = (word >> (self.place % 4 * 8)) << up;
        if self.kind.signed { (top as i32 >> up) as i64 } else { (top >> up) as i64 }
    }
    fn text(&self, word: u32) -> Option<String> {
        let n = self.number(word);
        (!self.not.contains(&n)).then(|| if self.factor == 1.0 { n.to_string() } else { format!("{:.*}", self.digits, n as f64 * self.factor) })
    }
    fn look(&self) -> (i32, u32, u32) {
        let (mut word, mut error) = (0, 0);
        let said = unsafe { ihu_x_list_read(self.program.as_ptr(), self.known.as_ptr(), self.known.len() as i32, self.steps.as_ptr(), self.steps.len() as i32, self.place & !3, &mut word, &mut error) };
        (said, word, error)
    }
}

/// `tried`: it was looked at since the start. `off`: no more until the next start.
struct Entry { line: Line, tries: u8, tried: bool, off: bool, value: Option<String>, last: Option<(i32, u32, u32)>, logged: u8 }
struct State {
    began: u32, stage: u8, sum: u32, entries: Vec<Entry>, next: usize, round: u32, looking: bool, came: Option<(u32, (i32, u32, u32))>,
    /// Those of the file that no entry has taken yet.
    tries: Vec<(u32, u8)>, unsaved: bool, asked: u32, news: bool,
}
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(State { began: 0, stage: 0, sum: 0, entries: Vec::new(), next: 0, round: 0, looking: false, came: None, tries: Vec::new(), unsaved: false, asked: 0, news: false }));

pub struct Value { pub name: String, pub title: String, pub unit: String, pub text: String }
pub fn values() -> Vec<Value> {
    IT.0.borrow().entries.iter().filter_map(|e| Some(Value { name: e.line.name.clone(), title: e.line.title.clone(), unit: e.line.unit.clone(), text: e.value.clone()? })).collect()
}
/// Once after there is another number: worth telling soon.
pub fn news() -> bool { core::mem::take(&mut IT.0.borrow_mut().news) }

/// Whether it is time to ask Home Assistant for the list. Only with a car.
pub fn due() -> bool {
    let s = IT.0.borrow();
    source() == Source::Car && (s.asked == 0 || now().wrapping_sub(s.asked) >= ASK_MS)
}

fn put(s: &mut State, text: &str, log: &dyn Fn(&str)) -> bool {
    let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.first() != Some(&FIRST) || lines.pop() != Some("end") { log("[list] not a list that this version knows: the one from before stays"); return false }
    let mut old = core::mem::take(&mut s.entries);
    for (i, text) in lines.iter().enumerate().skip(1) {
        if s.entries.len() == MOST { log(&format!("[list] only the first {MOST} lines are taken")); break }
        match Line::new(text) {
            Err(why) => log(&format!("[list] line {i} is left out: {why}")),
            Ok(l) if s.entries.iter().any(|e| e.line.name == l.name) => log(&format!("[list] line {i} is left out: its name is there already")),
            Ok(line) => {
                // one that was there before keeps what is known of it
                let entry = match old.iter().position(|e| e.line.sum == line.sum) {
                    Some(at) => old.swap_remove(at),
                    None => { let tries = s.tries.iter().find(|t| t.0 == line.sum).map_or(0, |t| t.1); Entry { line, tries, tried: false, off: false, value: None, last: None, logged: 0 } }
                };
                s.entries.push(entry);
            }
        }
    }
    s.tries.clear();
    s.next = 0;
    log(&format!("[list] {} lines", s.entries.len()));
    true
}

/// What Home Assistant answered to `TEMPLATE`.
pub fn answered(answer: &[u8], log: &dyn Fn(&str)) {
    let s = &mut *IT.0.borrow_mut();
    s.asked = now().max(1);
    if s.stage == 0 { start(s, log) }
    let Ok(text) = core::str::from_utf8(answer) else { return };
    let text = text.trim();
    let sum = unit::checksum([text.as_bytes(), &[]]);
    if text.is_empty() || sum == s.sum { return } // no such helper: the last list stays. To have none, leave only the first option
    s.sum = sum;
    if put(s, text, log) { unit::later(FILE, text.as_bytes().to_vec()) }
}

/// The list from before.
fn start(s: &mut State, log: &dyn Fn(&str)) {
    s.stage = 1;
    let version = env!("CARGO_PKG_VERSION");
    if let Some(kept) = unit::read(TRIES).and_then(|b| String::from_utf8(b).ok()) {
        let mut lines = kept.lines();
        if lines.next() == Some(version) { s.tries = lines.filter_map(|l| { let (sum, n) = l.split_once(' ')?; Some((hex(sum)?, n.parse().ok()?)) }).collect() }
    }
    if let Some(text) = unit::load(FILE).and_then(|b| String::from_utf8(b).ok()) {
        let tries = s.tries.clone();
        s.sum = unit::checksum([text.as_bytes(), &[]]);
        put(s, &text, log);
        s.tries = tries; // the list that comes may have others
    }
}

fn save_tries(s: &mut State) -> bool {
    let mut text = format!("{}\n", env!("CARGO_PKG_VERSION"));
    for e in s.entries.iter().filter(|e| e.tries != 0) { text.push_str(&format!("{:08X} {}\n", e.line.sum, e.tries)) }
    s.unsaved = false;
    unit::write(TRIES, text.as_bytes())
}

fn took(s: &mut State, sum: u32, look: (i32, u32, u32), log: &dyn Fn(&str)) {
    let Some(e) = s.entries.iter_mut().find(|e| e.line.sum == sum) else { return }; // the list is another one by now
    if e.tries != 0 { (e.tries, s.unsaved) = (0, true) }
    let (said, word, error) = look;
    if e.last.replace(look) == Some(look) { return }
    if e.logged < MOST_LINES {
        e.logged += 1;
        let name = &e.line.name;
        log(&match said {
            READ => format!("[list] {name}: {}", e.line.number(word)),
            0 => format!("[list] {name}: nothing yet"),
            -1 => format!("[list] {name}: the program does not run"),
            -2 => format!("[list] {name}: the unit does not let the app look: error {error}"),
            ANOTHER => format!("[list] {name}: another version of the program: {error:X} differs. It is left alone"),
            -5 => format!("[list] {name}: a step does not lead to {error:X}"),
            _ => format!("[list] {name}: the look went wrong: error {error}"),
        });
    }
    if said == ANOTHER { e.off = true }
    if said != READ { return }
    let value = e.line.text(word);
    if value != e.value { s.news |= value.is_some(); e.value = value }
}

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    let s = &mut *IT.0.borrow_mut();
    let t = now();
    if s.began == 0 { s.began = t.max(1) }
    if s.stage == 0 { start(s, log) }
    if let Some((sum, look)) = s.came.take() { s.looking = false; took(s, sum, look, log) }
    if s.looking || s.entries.is_empty() || t.wrapping_sub(s.began) < BEGIN_MS { return }
    if s.stage == 1 { s.stage = if unsafe { ihu_x_vehicle_ready() } == 1 { 2 } else { log("[list] this unit does not have what it needs"); 3 } }
    if s.stage != 2 { return }
    if s.next >= s.entries.len() {
        if s.unsaved { save_tries(s); }
        if t.wrapping_sub(s.round) < EVERY_MS { return }
        s.next = 0;
    }
    if s.next == 0 { s.round = t }
    let e = &mut s.entries[s.next];
    s.next += 1;
    if e.off { return }
    let line = e.line.clone();
    if !e.tried {
        if e.tries >= MOST_TRIES { e.off = true; log(&format!("[list] {} is left out: the app ended at three starts when it looked", line.name)); return }
        (e.tried, e.tries) = (true, e.tries + 1);
        log(&format!("[list] {} is looked at", line.name)); // the last line, should it end the app
        if !save_tries(s) { return }
    }
    let sum = line.sum;
    s.looking = unit::background(move |_| line.look(), move |news| if let unit::News::Done(look) = news { IT.0.borrow_mut().came = Some((sum, look)) }).is_some();
}
