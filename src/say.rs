// SPDX-License-Identifier: GPL-3.0-only
//! "Text, voice and sound": a text on the driver display, a message read aloud and a short sound, through the unit's own library for apps
//! (host/victoria.cpp). By two taps while the car stands, as src/controls.rs; and once one went well by tap, from Home Assistant too, also in a drive.
//!
//! Home Assistant has a button for each, and two texts and a number beside them. The app asks for them at every sending (`TEMPLATE`): the
//! state of such a button is the time of its last press, so another state is a new press. A press counts once: it is noted in a file before
//! anything is done with it, so that not even an app that ended does it again.
//!
//! The buttons of src/climate.rs come the same way. They were tried in a car, so they need no test by tap here, but have rules of their own there.
//!
//! One during which the app ended is left out in this version. What is sent is never written to the log, only how long it is.

use alloc::{format, string::{String, ToString}, vec::Vec};
use core::{cell::RefCell, ffi::c_char};

use crate::{climate, telemetry::{self, now, source, Source}, unit};

extern "C" {
    fn ihu_x_sound(number: i32) -> i32;
    fn ihu_x_now_playing(text: *const c_char) -> i32;
    fn ihu_x_speech_start() -> i32;
    fn ihu_x_speech_language() -> i32;
    fn ihu_x_speech_read(text: *const c_char, length: i32) -> i32;
    fn ihu_x_speech_end();
    fn ihu_x_speech_state(started: *mut i32, read: *mut i32) -> i32;
}

/// What Home Assistant is asked. A line for each button that was ever pressed: what, its state, how many seconds ago that was, and what goes with it.
/// `split` and `join` make one space of every line break.
pub const TEMPLATE: &[u8] = br#"{"template":"{% set none_yet = ['unknown', 'unavailable'] %}{% set ns = namespace(lines=[]) %}{% for what, with in [('text', states('input_text.car_to_ha_text')), ('message', states('input_text.car_to_ha_message')), ('sound', states('input_number.car_to_ha_sound') | int(0) | string)] %}{% set pressed = states('input_button.car_to_ha_' ~ what) %}{% if pressed not in none_yet %}{% set age = (now() - as_datetime(pressed)).total_seconds() | int %}{% set ns.lines = ns.lines + [what ~ '|' ~ pressed ~ '|' ~ age ~ '|' ~ ('' if with in none_yet else with.split() | join(' '))] %}{% endif %}{% endfor %}{% for name in ['rear_window', 'mirrors', 'windscreen', 'fan_down', 'fan_up', 'recirculation', 'air_floor', 'air_vents', 'air_windscreen'] %}{% set pressed = states('input_button.car_to_ha_' ~ name) %}{% if pressed not in none_yet %}{% set age = (now() - as_datetime(pressed)).total_seconds() | int %}{% set ns.lines = ns.lines + ['climate|' ~ pressed ~ '|' ~ age ~ '|' ~ name] %}{% endif %}{% endfor %}{% if ns.lines %}car-to-ha-say 1\n{{ ns.lines | join('\n') }}\nend{% endif %}"}"#;
const FIRST: &str = "car-to-ha-say 1";

const TEXT: usize = 0;
const SPEECH: usize = 1;
const SOUND: usize = 2;
const NAMES: [&str; 3] = ["Driver display", "Read aloud", "Short sound"];
/// For Home Assistant: what it is, and that it was done.
const WHAT: [&str; 3] = ["text", "message", "sound"];
const DID: [&str; 3] = ["shown", "read aloud", "played"];
/// In bytes: the unit has 64 for a text on the display, with the 0 at its end.
const LONGEST: [usize; 3] = [63, 200, 0];
const TEST_TEXT: &str = "Car to HA test";
const TEST_MESSAGE: &str = "This is a test from Car to HA.";
const SOUNDS: i32 = 11;

const FILE: &str = "say-test.txt";
const DONE: &str = "say-done.txt";
/// Many more than there are buttons: the last press of each is always kept, as that is what Home Assistant goes on telling.
const MOST_DONE: usize = 40;
const OLDEST_S: i64 = 300;
const AHEAD_S: i64 = 60;

const ASKED_MS: u32 = 5000; // these two as in src/controls.rs
const BOUNCE_MS: u32 = 500;
const BETWEEN_TEXTS_MS: u32 = 700;
/// So long after the last call it is taken to have gone well.
const SETTLE_MS: u32 = 2000;
const START_MS: u32 = 35_000;
const READ_MS: u32 = 60_000;

const NOT_THERE: &str = "This unit does not have what it needs";
const REFUSED: &str = "The unit did not take it";
const NO_ANSWER: &str = "The unit did not answer";
const UNSAVED: &str = "Not begun: nothing can be saved";

/// Begin: nothing was called yet. Calling: just now, so a beat that comes in between leaves it alone. Starts, Reads: the speech waits for the unit.
#[derive(Clone, Copy, PartialEq)]
enum Step { Begin, Calling, Starts, Reads, Settles }
/// `home`: from Home Assistant. `before`: its character in the file until now. `whole`: everything that it needs was called. `read`: what the unit said to it.
#[derive(Clone)]
struct Run { which: usize, home: bool, text: String, number: i32, before: u8, since: u32, step: Step, whole: bool, read: Option<i32>, how: Result<(), &'static str> }
enum State { Idle, Asked(usize, u32), Running(Run), Told(usize, bool, String) }
struct All {
    state: State, loaded: bool,
    /// '-' never tried, 'r' under way or, if nothing is, left out, 'w' went well.
    marks: [u8; 3],
    /// The presses that were seen, the last ones: which button (`name_of`), and its state. `unsure`: the file of them was not whole.
    done: Vec<(usize, String)>, unsure: bool,
    sound: i32, text_at: Option<u32>, told: Option<(&'static str, &'static str)>, news: bool, strange: bool,
}
struct Shared(RefCell<All>);
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(RefCell::new(All { state: State::Idle, loaded: false, marks: [b'-'; 3], done: Vec::new(), unsure: false, sound: 1, text_at: None, told: None, news: false, strange: false }));
/// Nothing that leaves this file goes into `f`: no log, no file and nothing of the unit, as those might come back in here.
fn with<R>(f: impl FnOnce(&mut All) -> R) -> R { f(&mut IT.0.borrow_mut()) }

/// What was kept, once in a run.
fn load() {
    if with(|s| core::mem::replace(&mut s.loaded, true)) { return }
    let kept = unit::read(FILE).unwrap_or_default();
    if let Some((version, three)) = core::str::from_utf8(&kept).ok().and_then(|s| s.trim().split_once(' ')) {
        if let &[a, b, c] = three.as_bytes() {
            let same = version == env!("CARGO_PKG_VERSION");
            with(|s| s.marks = [a, b, c].map(|m| if m == b'w' || same && m == b'r' { m } else { b'-' }));
        }
    }
    let Some(kept) = unit::read(DONE) else { return };
    let kept = String::from_utf8_lossy(&kept);
    let done = kept.lines().filter_map(|l| { let (what, key) = l.split_once('|')?; Some((number_of(what)?, key.to_string())) }).collect();
    with(|s| (s.done, s.unsure) = (done, kept.lines().last() != Some("end")));
}
fn mark(which: usize, to: u8) -> bool {
    let m = with(|s| { s.marks[which] = to; s.marks });
    unit::write(FILE, format!("{} {}{}{}", env!("CARGO_PKG_VERSION"), m[0] as char, m[1] as char, m[2] as char).as_bytes())
}
/// The buttons in Home Assistant: the three here, then those of src/climate.rs.
fn number_of(what: &str) -> Option<usize> { WHAT.iter().chain(&climate::KEYS).position(|w| *w == what) }
fn name_of(which: usize) -> &'static str { WHAT.iter().chain(&climate::KEYS).nth(which).copied().unwrap_or("") }
fn is_done(which: usize, key: &str) -> bool { with(|s| s.done.iter().any(|d| d.0 == which && d.1 == key)) }
fn note(which: usize, key: &str) -> bool {
    let text = with(|s| {
        s.done.push((which, key.to_string()));
        if s.done.len() > MOST_DONE {
            // the oldest that is not the last of its button
            if let Some(i) = (0..s.done.len()).find(|i| s.done[i + 1..].iter().any(|d| d.0 == s.done[*i].0)) { s.done.remove(i); }
        }
        s.done.iter().map(|(w, k)| format!("{}|{k}\n", name_of(*w))).collect::<String>()
    });
    unit::write(DONE, (text + "end").as_bytes())
}

/// In one line and no longer than that many bytes, cut between two letters.
fn clean(text: &str, most: usize) -> String {
    let mut s = String::new();
    for c in text.trim().chars().map(|c| if c.is_control() { ' ' } else { c }) {
        if s.len() + c.len_utf8() > most { break }
        s.push(c);
    }
    s
}
fn with_end(text: &str) -> Vec<u8> { text.bytes().filter(|b| *b != 0).chain([0]).collect() }

fn new_run(which: usize, home: bool, text: &str, number: i32) -> State {
    let before = with(|s| s.marks[which]);
    State::Running(Run { which, home, text: clean(text, LONGEST[which]), number, before, since: now(), step: Step::Begin, whole: false, read: None, how: Ok(()) })
}

fn may(which: usize) -> Result<(), &'static str> {
    if source() != Source::Car { return Err("This needs the car") }
    if with(|s| s.marks[which]) == b'r' { return Err("The app ended during this test, so it is left out in this version") }
    match telemetry::speed_now().map(|v| v < 1.0) { None => Err("Not known whether the car stands: it needs the position"), Some(false) => Err("Only while the car stands"), _ => Ok(()) }
}

/// One tap asks, the second begins it. The next beat does it.
pub fn tap(which: usize, log: &dyn Fn(&str)) {
    let Some(name) = NAMES.get(which) else { return };
    load();
    let t = now();
    let sure = with(|s| match &s.state {
        State::Running(_) => None,
        State::Asked(w, at) if *w == which && t.wrapping_sub(*at) < BOUNCE_MS => None,
        State::Asked(w, at) => Some(*w == which && t.wrapping_sub(*at) < ASKED_MS),
        _ => Some(false),
    });
    let Some(sure) = sure else { return };
    let next = match may(which) {
        Err(why) => { log(&format!("[say] {name}: no. {why}")); State::Told(which, false, why.into()) }
        Ok(()) if !sure => State::Asked(which, t),
        Ok(()) => new_run(which, false, [TEST_TEXT, TEST_MESSAGE, ""][which], with(|s| s.sound)),
    };
    with(|s| s.state = next);
}

/// Call on every beat, also while the tile is closed.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    load();
    let t = now();
    let run = with(|s| {
        if matches!(&s.state, State::Asked(_, at) if t.wrapping_sub(*at) >= ASKED_MS) { s.state = State::Idle }
        let State::Running(r) = &mut s.state else { return None };
        if r.step == Step::Calling { return None }
        let now = r.clone();
        r.step = Step::Calling;
        Some(now)
    });
    let Some(r) = run else { return };
    let next = go_on(r, log);
    with(|s| s.state = next);
}

fn go_on(mut r: Run, log: &dyn Fn(&str)) -> State {
    let name = NAMES[r.which];
    let gone = now().wrapping_sub(r.since);
    match r.step {
        Step::Calling => {}
        Step::Begin => {
            if r.which == TEXT && with(|s| s.text_at).is_some_and(|at| now().wrapping_sub(at) < BETWEEN_TEXTS_MS) { return State::Running(r) }
            // before anything is called, should it end the app
            if !mark(r.which, b'r') { r.how = Err(UNSAVED); return end(r, log) }
            if r.which == SPEECH {
                log(&format!("[say] {name}: starts"));
                let said = unsafe { ihu_x_speech_start() };
                if said == 1 { (r.step, r.since) = (Step::Starts, now()); return State::Running(r) }
                r.how = Err(match said { -3 => "The unit has no voice for its language", -1 => NOT_THERE, _ => REFUSED });
                return end(r, log);
            }
            let said = if r.which == TEXT {
                log(&format!("[say] {name}: sends {} bytes", r.text.len()));
                let text = with_end(&r.text);
                let said = unsafe { ihu_x_now_playing(text.as_ptr() as *const c_char) };
                with(|s| s.text_at = Some(now()));
                said
            } else {
                log(&format!("[say] {name}: plays {}", r.number));
                if !r.home { with(|s| s.sound = r.number % SOUNDS + 1) }
                unsafe { ihu_x_sound(r.number) }
            };
            log(&format!("[say] {name}: sent: {said}"));
            (r.whole, r.how) = (said >= 0, match said { 1 => Ok(()), -1 => Err(NOT_THERE), _ => Err(REFUSED) });
            (r.step, r.since) = (Step::Settles, now());
        }
        Step::Starts => {
            let started = speech_state().0;
            if started == -1 && gone < START_MS { return State::Running(r) }
            if started == -1 { return stop(r, Err(NO_ANSWER), log) }
            log(&format!("[say] {name}: started: {started}, language {}", unsafe { ihu_x_speech_language() }));
            if started != 0 { return stop(r, Err("The unit does not speak now"), log) }
            log(&format!("[say] {name}: reads {} bytes", r.text.len()));
            let text = with_end(&r.text);
            let said = unsafe { ihu_x_speech_read(text.as_ptr() as *const c_char, text.len() as i32 - 1) };
            r.whole = said >= 0;
            if said != 1 { return stop(r, Err(if said == -1 { NOT_THERE } else { REFUSED }), log) }
            (r.step, r.since) = (Step::Reads, now());
        }
        Step::Reads => {
            let (started, read) = speech_state();
            if r.read.is_none() && read != -1 { r.read = Some(read); log(&format!("[say] {name}: read: {read}")) }
            // it goes no longer: something else took the sound. After the text was read that says nothing any more
            if r.read.is_none() && started != 0 { log(&format!("[say] {name}: interrupted")); return stop(r, Err("Interrupted: something else took the sound"), log) }
            // most likely it says that the voice has finished. If it only says that the text was taken, this is the time to speak it
            if gone < 1000 + 80 * r.text.chars().count() as u32 || r.read.is_none() && gone < READ_MS { return State::Running(r) }
            let how = match r.read { Some(0) => Ok(()), Some(_) => Err("The unit did not read it"), None => Err(NO_ANSWER) };
            return stop(r, how, log);
        }
        Step::Settles => if gone >= SETTLE_MS { return end(r, log) },
    }
    State::Running(r)
}
/// Of the start: 0 it goes, 1 it does not, or no longer. Of the reading: 0 it went well. -1: nothing yet.
fn speech_state() -> (i32, i32) {
    let (mut started, mut read) = (-1, -1);
    unsafe { ihu_x_speech_state(&mut started, &mut read) };
    (started, read)
}
/// Every start that was asked for gets its end, whatever came of it.
fn stop(mut r: Run, how: Result<(), &'static str>, log: &dyn Fn(&str)) -> State {
    unsafe { ihu_x_speech_end() }
    log(&format!("[say] {}: ended", NAMES[r.which]));
    (r.how, r.step, r.since) = (how, Step::Settles, now());
    State::Running(r)
}
fn end(r: Run, log: &dyn Fn(&str)) -> State {
    // one that did not come to all of its calls has not shown that they go well
    mark(r.which, if r.whole { b'w' } else { r.before });
    if let Err(why) = r.how { log(&format!("[say] {}: no. {why}", NAMES[r.which])) }
    if r.home { tell(r.which, if r.how.is_ok() { DID[r.which] } else { "refused" }) }
    State::Told(r.which, r.how.is_ok(), match r.how {
        Err(why) => why.into(),
        Ok(()) if r.home => "Sent, from Home Assistant".into(),
        Ok(()) => match r.which {
            TEXT => format!("Sent. If the driver display shows \"{TEST_TEXT}\", it works"),
            SPEECH => "Sent. If you heard it, it works".into(),
            _ => format!("Number {} was sent. If you heard it, note which sound it is", r.number),
        },
    })
}

fn tell(which: usize, how: &'static str) { with(|s| (s.told, s.news) = (Some((how, name_of(which))), true)) }
/// What came of the last press in Home Assistant, and of which button.
pub fn told() -> Option<(&'static str, &'static str)> { with(|s| s.told) }
/// Once after there is another one: worth telling soon.
pub fn news() -> bool { with(|s| core::mem::take(&mut s.news)) }
/// Whether to ask Home Assistant.
pub fn due() -> bool { source() == Source::Car }

/// One line of the answer: which, the state of its button, how old that is, and what goes with it. With "climate" that is which.
fn press(line: &str) -> Option<(usize, &str, i64, &str)> {
    let mut part = line.splitn(4, '|');
    let (what, key, age, rest) = (part.next()?.trim(), part.next()?.trim(), part.next()?.trim(), part.next()?);
    if key.is_empty() || key.len() > 64 || key.chars().any(char::is_control) { return None }
    let which = if what == "climate" { WHAT.len() + climate::KEYS.iter().position(|k| *k == rest.trim())? } else { WHAT.iter().position(|w| *w == what)? };
    Some((which, key, age.parse().ok()?, rest))
}
/// "3", and "3.0" as Home Assistant has a number.
fn number(s: &str) -> Option<i32> { s.trim().split('.').next()?.parse().ok().filter(|n| (1..=SOUNDS).contains(n)) }

/// What Home Assistant answered to `TEMPLATE`.
pub fn answered(answer: &[u8], log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    load();
    let Ok(text) = core::str::from_utf8(answer) else { return };
    let lines: Vec<&str> = text.trim().lines().collect();
    let [first, presses @ .., last] = &lines[..] else { return }; // none of the buttons is there, or was pressed
    if *first != FIRST || *last != "end" {
        if !with(|s| core::mem::replace(&mut s.strange, true)) { log("[say] not an answer that this version knows") }
        return;
    }
    let unsure = with(|s| core::mem::take(&mut s.unsure));
    let mut presses: Vec<_> = presses.iter().filter_map(|l| press(l)).collect();
    presses.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(b.1))); // as they were pressed: the last direction of the air is the one that is wanted. The states are times
    for (which, key, age, rest) in presses {
        if is_done(which, key) { continue }
        let of_climate = which.checked_sub(WHAT.len());
        let name = if of_climate.is_some() { name_of(which) } else { NAMES[which] };
        let tag = if of_climate.is_some() { "climate" } else { "say" };
        let left = if !(-AHEAD_S..=OLDEST_S).contains(&age) { Some("The press is too old") } else if unsure { Some("Not known whether it was done already") } else { None };
        // one that comes while another is under way waits for the next answer
        if left.is_none() && of_climate.is_none() && with(|s| matches!(s.state, State::Running(_))) { continue }
        let kept = note(which, key); // before anything is done with it
        if let Some(why) = left { log(&format!("[{tag}] {name}: no. {why}")); tell(which, "left out"); continue }
        log(&format!("[{tag}] from Home Assistant: {}", name_of(which)));
        if let Some(button) = of_climate {
            // it writes itself why not
            let how = if kept { climate::press(button, log) } else { log(&format!("[climate] {name}: no. {UNSAVED}")); Err(UNSAVED) };
            tell(which, if how.is_ok() { "done" } else { "refused" });
            continue;
        }
        match with(|s| s.marks[which]) {
            b'w' => {}
            m => { log(&format!("[say] {name}: not tested in the car yet")); tell(which, if m == b'r' { "left out" } else { "not tested yet" }); continue }
        }
        let sound = number(rest);
        let why = if !kept { Some(UNSAVED) }
            else if which == SOUND && sound.is_none() { Some("There is no sound of that number") }
            else if which == SPEECH && rest.trim().is_empty() { Some("There is nothing to read") } // an empty text clears the display
            else { None };
        if let Some(why) = why { log(&format!("[say] {name}: no. {why}")); tell(which, "refused"); continue }
        let next = new_run(which, true, rest, sound.unwrap_or(0));
        with(|s| s.state = next);
    }
}

/// As `controls::shown`.
pub fn shown() -> (Vec<(&'static str, String, i32)>, String) {
    with(|s| {
        let all = NAMES.iter().enumerate().map(|(i, &name)| {
            let (note, how) = match &s.state {
                State::Asked(w, _) if *w == i => ("Tap again to confirm".into(), 1),
                State::Running(r) if r.which == i => ("Under way…".into(), 2),
                State::Told(w, true, _) if *w == i => ("Done: see above".into(), 3),
                State::Told(w, false, _) if *w == i => ("Not done: see above".into(), 4),
                _ => (match i { TEXT => "Shows a test text".into(), SPEECH => "Reads a sentence".into(), _ => format!("Plays number {}", s.sound) }, 0),
            };
            (name, note, how)
        }).collect();
        (all, match &s.state {
            State::Told(w, _, text) => format!("{}: {text}.", NAMES[*w]),
            _ => "Try each here first: only while parked, one at a time, after a second tap. Once it went well, Home Assistant can use it too, also in a drive.".into(),
        })
    })
}
