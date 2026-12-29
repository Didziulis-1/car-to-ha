// SPDX-License-Identifier: GPL-3.0-only
//! Buttons on the screen that have Home Assistant do something: a gate, a light, a script. Nothing in the car. They come from
//! lines in CarToHa.txt:
//!
//!   button = Gate | cover.gate
//!   button = Heating on | climate.house | turn_on | ask
//!
//! A tap is sent once and never again by itself: a gate that is told twice to move stops halfway. So if the answer is lost, the
//! screen says that it is not known whether it was done.

use alloc::{format, string::{String, ToString}, vec::Vec};
use core::cell::{Cell, RefCell};

use crate::{ha::Config, http::{self, Client}, sys::net::NetError, telemetry::now, unit};

/// `ask`: only a second tap sends it.
#[derive(Clone, PartialEq)]
pub struct Button { pub name: String, entity: String, action: String, pub ask: bool }
pub const MOST: usize = 8;

const fn word_byte(b: u8) -> bool { b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' }
fn dotted(s: &str) -> Option<(&str, &str)> { s.split_once('.').filter(|(a, b)| [a, b].iter().all(|x| !x.is_empty() && x.bytes().all(word_byte))) }

/// What stands behind "button =": the name, the entity, then in any order what to do with it, and "ask".
fn from_line(line: &str) -> Result<Button, &'static str> {
    let mut parts = line.split('|').map(str::trim);
    let name: String = parts.next().unwrap_or("").chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() { return Err("has no name") }
    let entity = parts.next().unwrap_or("").to_ascii_lowercase();
    let Some((domain, _)) = dotted(&entity) else { return Err("needs an entity after its name, such as | light.hall") };
    let (mut action, mut ask) = (String::new(), false);
    for p in parts.filter(|p| !p.is_empty()) {
        let p = p.to_ascii_lowercase();
        if p == "ask" { ask = true; continue }
        if !action.is_empty() { return Err("has more than one action") }
        action = if p.contains('.') { p } else { format!("{domain}.{p}") };
        if dotted(&action).is_none() { return Err("has an action that is not one, such as turn_on") }
    }
    if action.is_empty() {
        action = format!("{domain}.{}", match domain {
            "light" | "switch" | "cover" | "fan" | "input_boolean" | "siren" | "humidifier" | "media_player" => "toggle",
            "scene" | "script" => "turn_on",
            "button" | "input_button" => "press",
            "automation" => "trigger",
            _ => return Err("needs an action after its entity, such as | turn_on"),
        });
    }
    // what lets somebody in is asked for twice, whatever the file says
    let guards = |s: &str| ["cover.", "lock.", "alarm_control_panel.", "valve."].iter().any(|d| s.starts_with(d));
    let ask = ask || guards(&entity) || guards(&action);
    Ok(Button { name, entity, action, ask })
}

/// All of them out of the text of CarToHa.txt. One that is wrong is not passed over: it would be missed only when it is needed.
pub fn from_text(text: &str) -> Result<Vec<Button>, String> {
    let mut all = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let Some((what, value)) = line.find(['=', ':']).map(|i| (&line[..i], line[i + 1..].trim())) else { continue };
        if !what.trim().eq_ignore_ascii_case("button") || value.is_empty() { continue }
        all.push(from_line(value).map_err(|why| format!("button {} {why}", all.len() + 1))?);
        if all.len() > MOST { return Err(format!("more than {MOST} buttons")) }
    }
    Ok(all)
}

/* ---- what is kept: a line for each, as in the file ---- */

struct Shared { all: RefCell<Vec<Button>>, state: Cell<State>, wants: RefCell<Option<Press>> }
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared { all: RefCell::new(Vec::new()), state: Cell::new(State::Idle), wants: RefCell::new(None) };

pub fn load() {
    let text = unit::load("buttons").and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
    *IT.all.borrow_mut() = from_text(&text).unwrap_or_default();
}
pub fn replace(new: Vec<Button>) {
    if *IT.all.borrow() == new { return }
    let text: String = new.iter().map(|b| format!("button={}|{}|{}{}\n", b.name, b.entity, b.action, if b.ask { "|ask" } else { "" })).collect();
    unit::save("buttons", text.as_bytes());
    IT.state.set(State::Idle);
    *IT.wants.borrow_mut() = None;
    *IT.all.borrow_mut() = new;
}

/* ---- a tap ---- */

#[derive(Clone, Copy, PartialEq)]
enum State { Idle, Asked(usize, u32), Sending(usize), Told(usize, u32, End) }
/// How it ended. `Unknown`: it was sent, and no answer came.
#[derive(Clone, Copy, PartialEq)]
pub enum End { Done, Refused(u32), NotSent(u32), Unknown }

/// What is to be sent as soon as nothing else is. Not after `TOO_LATE_MS`: a gate must not open when nobody waits for it any more.
pub struct Press { pub which: usize, pub tapped: u32, pub after: u32, pub button: Button }
const TOO_LATE_MS: u32 = 15_000;
const ASKED_MS: u32 = 5000;
/// A finger that bounces is no answer to the question.
const BOUNCE_MS: u32 = 500;

pub fn tap(i: usize) {
    let Some(button) = IT.all.borrow().get(i).cloned() else { return };
    let t = now();
    match IT.state.get() {
        State::Sending(_) => return,
        State::Asked(j, at) if j == i && t.wrapping_sub(at) < BOUNCE_MS => return,
        State::Asked(j, at) if j == i && t.wrapping_sub(at) < ASKED_MS => {}
        _ if button.ask => return IT.state.set(State::Asked(i, t)),
        _ => {}
    }
    IT.state.set(State::Sending(i));
    *IT.wants.borrow_mut() = Some(Press { which: i, tapped: t, after: t, button });
}
/// The next one to be sent, if its time has come.
pub fn next() -> Option<Press> {
    let mut wants = IT.wants.borrow_mut();
    let (tapped, after) = wants.as_ref().map(|p| (p.tapped, p.after))?;
    if now().wrapping_sub(tapped) >= TOO_LATE_MS { let p = wants.take()?; end(p.which, End::NotSent(0)); return None }
    if now().wrapping_sub(after) >= 1 << 31 { return None }
    wants.take()
}
/// The network has refused it, so nothing was sent: once more in a moment. Not if the buttons are others by now.
pub fn again(p: Press) {
    if IT.state.get() == State::Sending(p.which) { *IT.wants.borrow_mut() = Some(Press { after: now().wrapping_add(2500), ..p }) }
}
pub fn end(which: usize, how: End) {
    if IT.state.get() == State::Sending(which) { IT.state.set(State::Told(which, now(), how)) }
}

/// On a second thread.
pub fn send(cfg: &Config, b: &Button) -> End {
    let (host, tls) = cfg.server();
    // a new connection, on which nothing is sent a second time (src/http.rs). A cover may answer only when it has moved
    let mut c = Client::new(host, cfg.port, tls, 15_000);
    let (domain, action) = b.action.split_once('.').unwrap_or_default();
    match c.post_json(&format!("/api/services/{domain}/{action}"), &cfg.token, format!("{{\"entity_id\":\"{}\"}}", b.entity).as_bytes()) {
        Ok(200..=299) => End::Done,
        Ok(n) if n >= 500 => End::Unknown,
        Ok(n) => End::Refused(n as u32),
        Err(e @ (http::Error::Tls(_) | http::Error::Net(NetError::Startup | NetError::Resolve(_) | NetError::NoAddress | NetError::Socket(_) | NetError::Connect(_)))) => End::NotSent(crate::why(&e)),
        Err(_) => End::Unknown,
    }
}

/* ---- the screen ---- */

/// Its name, what stands below it, and 0 as usual, 1 waits for the second tap, 2 is being sent, 3 done, 4 not done.
pub fn shown() -> Vec<(String, &'static str, i32)> {
    let t = now();
    match IT.state.get() {
        State::Asked(_, at) if t.wrapping_sub(at) >= ASKED_MS => IT.state.set(State::Idle),
        State::Told(_, at, how) if t.wrapping_sub(at) >= if how == End::Done { 5000 } else { 20_000 } => IT.state.set(State::Idle),
        _ => {}
    }
    let state = IT.state.get();
    IT.all.borrow().iter().enumerate().map(|(i, b)| {
        let (note, how) = match state {
            State::Asked(j, _) if i == j => ("Tap again to confirm", 1),
            State::Sending(j) if i == j => ("Sending…", 2),
            State::Told(j, _, end) if i == j => match end { End::Done => ("Done", 3), End::Refused(_) => ("Refused", 4), End::NotSent(_) => ("Not sent", 4), End::Unknown => ("No answer", 4) },
            _ => ("", 0),
        };
        (b.name.clone(), note, how)
    }).collect()
}
/// More about the last one that did not go well.
pub fn trouble() -> String {
    match IT.state.get() {
        State::Told(_, _, End::Refused(400 | 404)) => "Home Assistant does not know this action, or this entity".into(),
        State::Told(_, _, End::Refused(n)) => format!("Refused: {}", crate::why_text(n)),
        State::Told(_, _, End::NotSent(0)) => "Not sent: there was no connection in time. Try again".into(),
        State::Told(_, _, End::NotSent(n)) => format!("Not sent: {}", crate::why_text(n)),
        State::Told(_, _, End::Unknown) => "No good answer: it may have been done, or not. Look before you tap again".to_string(),
        _ => String::new(),
    }
}
