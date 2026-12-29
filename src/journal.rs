// SPDX-License-Identifier: GPL-3.0-only
//! The app's log for Home Assistant, so that no USB stick is needed to read it. It is read from the files the host writes, from
//! where the last sending ended: what was noted while the car was offline, or just before the app ended, goes out later. Each
//! line has its own time. What repeats all the time is left out here; the files, and with them the stick, have all of it.

use alloc::{format, string::String, vec, vec::Vec};
use core::cell::Cell;

use crate::{ha::{Config, Item}, unit};

extern "C" {
    fn host_log_run() -> i32;
    fn host_log_read(back: i32, from: u32, bytes: *mut u8, n: u32) -> i32;
}
const RUNS: i32 = 5; // as in host/host.cpp
const SENT: &str = "log-sent.txt";
/// Home Assistant keeps no history of attributes over 16 kB.
const MOST: usize = 6000;
const PARTS: usize = 4;
const BLOCK: usize = 8192;

/// So many runs back, and so far in its file.
#[derive(Clone, Copy, PartialEq)]
pub struct At { back: i32, at: u32 }
struct Shared(Cell<Option<At>>);
unsafe impl Sync for Shared {} // the GUI thread only
static AT: Shared = Shared(Cell::new(None));

fn begin() -> At {
    let run = unsafe { host_log_run() };
    let kept = unit::read(SENT).and_then(|b| {
        let (r, at) = core::str::from_utf8(&b).ok()?.trim().split_once(' ')?;
        Some((r.parse::<i32>().ok().filter(|r| (0..RUNS).contains(r))?, at.parse().ok()?))
    });
    match kept {
        None => At { back: 1, at: 0 },
        Some((r, at)) => match (run - r).rem_euclid(RUNS) { 0 => At { back: RUNS - 1, at: 0 }, back => At { back, at } }, // 0: its file is in use again
    }
}

fn boring(line: &str) -> bool {
    let b = line.as_bytes();
    let s = if b.len() > 9 && b[2] == b':' && b[5] == b':' { line.get(9..).unwrap_or(line) } else { line };
    ["[car] fix=", "[car] a little:", "[car] has ", "[ha] sending", "[qt", "[more] GetDriverDistraction@"].iter().any(|x| s.starts_with(x))
        || s.starts_with("[tele] ") && s.contains(" gear=")
        || s.starts_with("[ui] ") && s.contains(" frames in ")
        || s.strip_prefix("[ha] published after ").and_then(|s| s.split(' ').next()?.parse().ok()).is_some_and(|ms: u32| ms < 3000)
        || s.trim().is_empty()
}

fn escape(to: &mut String, s: &str) {
    for c in s.chars() {
        match c { '"' | '\\' => { to.push('\\'); to.push(c) } ' '..='~' => to.push(c), _ => to.push('?') }
    }
}

fn item(cfg: &Config, text: &str, last: &str) -> Item {
    let mut state = String::new();
    escape(&mut state, &last.chars().take(200).collect::<String>());
    Item { entity: format!("sensor.{}_log", cfg.prefix), json: format!(
        "{{\"state\":\"{state}\",\"attributes\":{{\"text\":\"{text}\",\"times\":\"UTC\",\"icon\":\"mdi:text-long\",\"friendly_name\":\"Car to HA log\"}}}}") }
}

/// The next lines, in a few parts, and where they end. Give that to `taken` once Home Assistant has them.
pub fn next(cfg: &Config) -> (Vec<Item>, At) {
    let mut p = AT.0.get().unwrap_or_else(|| { let p = begin(); AT.0.set(Some(p)); p });
    let (mut parts, mut text, mut last, mut read) = (Vec::new(), String::new(), String::new(), 0);
    let mut buf = vec![0u8; BLOCK];
    while parts.len() < PARTS && read < 8 * BLOCK {
        let size = unsafe { host_log_read(p.back, p.at, buf.as_mut_ptr(), BLOCK as u32) };
        let n = (size as i64 - p.at as i64).clamp(0, BLOCK as i64) as usize;
        if n == 0 {
            if p.back == 0 { break }
            p = At { back: p.back - 1, at: 0 };
            continue;
        }
        read += n;
        // a line that is not finished waits, but not in a run that is over, nor one that fills all of it
        let whole = match buf[..n].iter().rposition(|b| *b == b'\n') { Some(i) => i + 1, None if p.back > 0 || n == BLOCK => n, None => break };
        for raw in buf[..whole].split_inclusive(|b| *b == b'\n') {
            p.at += raw.len() as u32;
            let line = String::from_utf8_lossy(raw);
            let mut line = line.trim_end();
            if line.contains("[car] changed") { line = line.split(" fix=").next().unwrap_or(line) } // nothing of the way in here
            if boring(line) { continue }
            if !text.is_empty() && text.len() + line.len() > MOST { parts.push(item(cfg, &text, &last)); text.clear() }
            escape(&mut text, line);
            text.push_str("\\n");
            last = line.into();
        }
    }
    if !text.is_empty() { parts.push(item(cfg, &text, &last)) }
    (parts, p)
}

/// In place of the lines, when the log is not to be sent.
pub fn off(cfg: &Config) -> Item { item(cfg, "Sending the log is switched off in the app.", "off") }

/// What is noted up to now is not sent any more: for when the log is switched on again.
pub fn skip() {
    let size = unsafe { host_log_read(0, 0, [0u8].as_mut_ptr(), 1) };
    taken(At { back: 0, at: size.max(0) as u32 });
}

pub fn taken(p: At) {
    // never back: a sending may still have been under way when the log was switched off and on
    if AT.0.get().is_some_and(|n| p == n || p.back > n.back || p.back == n.back && p.at < n.at) { return }
    AT.0.set(Some(p));
    let run = (unsafe { host_log_run() } - p.back).rem_euclid(RUNS);
    unit::write(SENT, format!("{run} {}", p.at).as_bytes());
}
