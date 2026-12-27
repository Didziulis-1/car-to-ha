// SPDX-License-Identifier: GPL-3.0-only
//! The button "Check car": does the car's own network let the head unit read from its other computers, and what do they give?
//!
//! One connection to the car's connectivity module, by the public standard for diagnostics over IP (ISO 13400-2), and through
//! it a few requests of the kind "read data by identifier" (ISO 14229, service 0x22). Nothing else can be sent: `read` puts
//! the 0x22 there itself, and what it asks for comes only from the table `ASK`. So there is no way from here to clear a
//! code, to change a setting or to start anything. The VIN is not asked for.
//!
//! The identifiers of Volvo's own are from the OBDb (https://github.com/OBDb), by its contributors, CC BY-SA 4.0: recorded on
//! other cars, not confirmed by Volvo. Those that begin with F4 are the standard's.

use alloc::{format, string::String, vec, vec::Vec};

use crate::{sys::net::{self, NetError, Tcp}, telemetry::{hex, now}, unit::Line};

extern "C" { fn host_networks(out: *mut u32, most: i32) -> i32; }

pub const PORT: u16 = 13400;
/// Where Homebrew's log from a car had the module. The unit's own list of gateways is asked too.
const USUAL: [u8; 4] = [198, 18, 32, 1];
/// The first of the addresses that the standard sets aside for a tester from outside.
const TESTER: [u8; 2] = [0x0E, 0x80];
const LONGEST: usize = 4096;
const WHOLE_MS: u32 = 45_000;

struct Ask { who: &'static str, at: u16, id: u16, len: usize, what: &'static str, unit: &'static str, mul: f32, add: f32, dec: usize, from: f32, to: f32 }
#[allow(clippy::too_many_arguments)]
const fn ask(who: &'static str, at: u16, id: u16, len: usize, what: &'static str, unit: &'static str, mul: f32, add: f32, dec: usize, from: f32, to: f32) -> Ask {
    Ask { who, at, id, len, what, unit, mul, add, dec, from, to }
}
/// All that is ever asked. A value is the first `len` bytes, times `mul`, plus `add`, and believed only from `from` to `to`.
const ASK: [Ask; 13] = [
    ask("CEM", 0x1A01, 0x40CD, 2, "Battery", "V", 0.025, 5.0, 1, 6.0, 17.0),
    ask("CEM", 0x1A01, 0x4028, 2, "Battery charge", "%", 0.1, 0.0, 0, 0.0, 100.0),
    ask("CEM", 0x1A01, 0x4090, 2, "Battery current", "A", 0.0625, -512.0, 1, -300.0, 300.0),
    ask("CEM", 0x1A01, 0x40D3, 1, "Battery temperature", "°C", 1.0, -50.0, 0, -45.0, 90.0),
    ask("DIM", 0x1801, 0x61BB, 3, "Odometer", "km", 1.0, 0.0, 0, 0.0, 2_000_000.0),
    ask("DIM", 0x1801, 0xD903, 2, "Since service", "km", 1.0, 0.0, 0, 0.0, 60_000.0),
    ask("CCM", 0x1A11, 0x9843, 1, "Cabin", "°C", 0.8, -60.0, 0, -45.0, 90.0),
    ask("ECM", 0x1630, 0xF42F, 1, "Fuel", "%", 100.0 / 255.0, 0.0, 0, 0.0, 100.0),
    ask("ECM", 0x1630, 0xF446, 1, "Outside", "°C", 1.0, -40.0, 0, -40.0, 60.0),
    ask("ECM", 0x1630, 0xF405, 1, "Coolant", "°C", 1.0, -40.0, 0, -40.0, 140.0),
    ask("ECM", 0x1630, 0xF40C, 2, "Engine speed", "rpm", 0.25, 0.0, 0, 0.0, 9000.0),
    ask("ECM", 0x1630, 0xF40D, 1, "Speed", "km/h", 1.0, 0.0, 0, 0.0, 255.0),
    ask("TCM", 0x1632, 0xDA85, 2, "Gear number", "", 1.0, 0.0, 0, 0.0, 9.0),
];
pub const QUESTIONS: usize = ASK.len();

/// The car's own network, 198.18.0.0/15. Nobody else is asked: not the phone or the Wi-Fi that the car is on.
fn in_car(ip: u32) -> bool { ip >> 17 == 0xC612 >> 1 }
fn dotted(ip: u32) -> String { let b = ip.to_be_bytes(); format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]) }

/// The modules that may be asked, first byte highest. For host_car_permit too.
pub fn places() -> (Vec<u32>, String) {
    let mut raw = [0u32; 3 * 12]; // address, mask, gateway
    let n = unsafe { host_networks(raw.as_mut_ptr(), 12) };
    let mut to = Vec::new();
    let mut text = match n { ..=-1 => "The unit does not tell its networks.\r\n".into(), n => format!("Networks of the unit: {n}. Those of the car itself:\r\n") };
    for net in raw.chunks(3).take(n.max(0) as usize) {
        if in_car(net[0]) { text.push_str(&format!("  address {}, mask {}, gateway {}\r\n", dotted(net[0]), dotted(net[1]), dotted(net[2]))) }
        if in_car(net[2]) && !to.contains(&net[2]) && to.len() < 3 { to.push(net[2]) }
    }
    let usual = u32::from_be_bytes(USUAL);
    if !to.contains(&usual) { to.push(usual) }
    (to, text)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Bad { Net(NetError), Silent, Stopped, OutOfStep }

/// What the gateway said to the request to be let in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Door { Refused(u8), NotLikeThis }

pub enum Outcome {
    /// Values that were understood, and how many questions got any answer at all.
    In { values: Vec<String>, answered: usize },
    /// The gateway is there, but does not let the unit in.
    Refused(u8),
    /// It takes the connection, but says nothing that the standard knows.
    Mute,
    /// No connection: Winsock's number, or 0.
    None(u32),
    Stopped,
}
pub struct Report { pub outcome: Outcome, pub text: String }

struct Link<'a> { tcp: Tcp, line: &'a Line, end: u32 }

impl Link<'_> {
    /// The whole of `b`, or an error at the tick `until`.
    fn fill(&self, b: &mut [u8], until: u32) -> Result<(), Bad> {
        let mut at = 0;
        while at < b.len() {
            if self.line.stopped() { return Err(Bad::Stopped) }
            if past(until) || past(self.end) { return Err(if at == 0 { Bad::Silent } else { Bad::OutOfStep }) }
            match self.tcp.recv(&mut b[at..], 200) {
                Ok(0) => return Err(Bad::Net(NetError::Closed)),
                Ok(n) => at += n,
                Err(NetError::Timeout) => {}
                Err(e) => return Err(Bad::Net(e)),
            }
        }
        Ok(())
    }

    fn send(&self, kind: u16, body: &[u8]) -> Result<(), Bad> {
        let mut m = vec![0x02, 0xFD]; // the standard's version of 2012, and its complement
        m.extend(kind.to_be_bytes());
        m.extend((body.len() as u32).to_be_bytes());
        m.extend(body);
        self.tcp.send_all(&m, 2000).map_err(Bad::Net)
    }

    /// The next message: its kind and its body.
    fn next(&self, until: u32) -> Result<(u16, Vec<u8>), Bad> {
        let mut h = [0u8; 8];
        self.fill(&mut h, until)?;
        let n = u32::from_be_bytes([h[4], h[5], h[6], h[7]]) as usize;
        if h[0] ^ h[1] != 0xFF || n > LONGEST { return Err(Bad::OutOfStep) }
        let mut b = vec![0; n];
        self.fill(&mut b, now().wrapping_add(2000)).map_err(|e| if e == Bad::Silent { Bad::OutOfStep } else { e })?;
        let kind = u16::from_be_bytes([h[2], h[3]]);
        if kind == 0x0007 { self.send(0x0008, &TESTER)? } // "are you still there?"
        Ok((kind, b))
    }

    /// Asks to be let in as an ordinary tester. `extra`: with the four bytes that are left to the maker, all zero.
    fn enter(&self, extra: bool) -> Result<Result<(), Door>, Bad> {
        let mut body = [0u8; 11];
        body[..2].copy_from_slice(&TESTER);
        self.send(0x0005, &body[..if extra { 11 } else { 7 }])?;
        let until = now().wrapping_add(3000);
        loop {
            let (kind, b) = self.next(until)?;
            match kind {
                0x0006 if b.len() >= 5 => return Ok(match b[4] { 0x10 => Ok(()), code => Err(Door::Refused(code)) }),
                0x0000 | 0x0006 => return Ok(Err(Door::NotLikeThis)),
                _ => {}
            }
        }
    }

    /// "Read data by identifier", and nothing but that. Some: the module's answer, which may be a refusal. None: it was not reached.
    fn read(&self, a: &Ask) -> Result<Option<Vec<u8>>, Bad> {
        let ([t0, t1], [i0, i1]) = (a.at.to_be_bytes(), a.id.to_be_bytes());
        self.send(0x8001, &[TESTER[0], TESTER[1], t0, t1, 0x22, i0, i1])?;
        let (mut until, mut waits) = (now().wrapping_add(2000), 0);
        loop {
            let (kind, b) = self.next(until)?;
            match kind {
                0x0000 => return Ok(None),
                0x8003 if b.len() >= 5 && b[..2] == [t0, t1] => return Ok(None),
                0x8001 if b.len() >= 5 && b[..2] == [t0, t1] => match b[4..] {
                    [0x7F, 0x22, 0x78, ..] => { // "wait"
                        waits += 1;
                        if waits > 5 { return Err(Bad::Silent) }
                        until = now().wrapping_add(5000);
                    }
                    [0x7F, 0x22, _, ..] => return Ok(Some(b[4..].into())),
                    [0x62, x, y, ..] if [x, y] == [i0, i1] => return Ok(Some(b[4..].into())),
                    _ => {} // late, to an earlier question
                },
                _ => {} // 0x8002: it was passed on
            }
        }
    }
}

fn past(t: u32) -> bool { now().wrapping_sub(t) < 1 << 31 }

fn value(a: &Ask, d: &[u8]) -> Option<String> {
    let raw = d.get(..a.len)?.iter().fold(0u32, |n, b| n << 8 | *b as u32);
    let v = raw as f32 * a.mul + a.add;
    let all_ones = a.len > 1 && raw == (1u32 << (8 * a.len)) - 1; // "not known"
    if all_ones || v < a.from || v > a.to { return None }
    let v = if v > -0.05 && v < 0.05 { 0.0 } else { v };
    let space = if a.unit.is_empty() { "" } else { " " };
    Some(format!("{} {v:.*}{space}{}", a.what, a.dec, a.unit))
}

/// On a worker thread: it waits for the network.
pub fn check(line: &Line, to: &[u32], networks: &str) -> Report {
    let mut text = format!("Car to HA {}: what the car's own network lets this unit read\r\nOnly reading was asked for. The VIN was not.\r\n\r\n{networks}\r\n", env!("CARGO_PKG_VERSION"));
    let end = now().wrapping_add(WHOLE_MS);
    let mut outcome = Outcome::None(0);
    'places: for ip in to {
        for extra in [false, true] {
            if line.stopped() { outcome = Outcome::Stopped; break 'places }
            let form = if extra { "with the maker's bytes" } else { "in the plain form" };
            let tcp = match net::connect_ip(ip.to_be_bytes(), PORT, 5000) {
                Ok(t) => t,
                Err(e) => {
                    text.push_str(&format!("{} port {PORT}: no connection, {e:?}\r\n", dotted(*ip)));
                    let n = match e { NetError::Connect(n) | NetError::Socket(n) => n as u32, NetError::Timeout => 10060, _ => 0 };
                    // a refusal by the unit's firewall is the one to tell about, as something can be done about it
                    if matches!(outcome, Outcome::None(before) if before != 10013) { outcome = Outcome::None(n) }
                    continue 'places;
                }
            };
            let link = Link { tcp, line, end };
            match link.enter(extra) {
                Ok(Ok(())) => {
                    text.push_str(&format!("{} port {PORT}: it lets the unit in, asked {form}\r\n\r\n", dotted(*ip)));
                    outcome = questions(&link, &mut text);
                    break 'places;
                }
                Ok(Err(Door::Refused(code))) => {
                    text.push_str(&format!("{} port {PORT}: it does not let the unit in, code {code:#04x}, asked {form}\r\n", dotted(*ip)));
                    outcome = Outcome::Refused(code);
                    break 'places; // a no is a no: not asked again in another way
                }
                Err(Bad::Stopped) => { outcome = Outcome::Stopped; break 'places }
                other => {
                    text.push_str(&format!("{} port {PORT}: connected, but no good answer, asked {form}: {other:?}\r\n", dotted(*ip)));
                    outcome = Outcome::Mute;
                }
            }
        }
        if matches!(outcome, Outcome::Mute) { break }
    }
    if matches!(outcome, Outcome::Stopped) { text.push_str("Stopped before the end.\r\n") }
    Report { outcome, text }
}

fn questions(link: &Link, text: &mut String) -> Outcome {
    let (mut values, mut answered, mut away) = (Vec::new(), 0, Vec::new());
    for (i, a) in ASK.iter().enumerate() {
        link.line.progress(i as u32 + 1);
        let head = format!("{} {:04x} {:04x} {}: ", a.who, a.at, a.id, a.what);
        text.push_str(&head);
        if away.contains(&a.at) { text.push_str("not asked, the module was silent before\r\n"); continue }
        match link.read(a) {
            Ok(Some(b)) => {
                answered += 1;
                if b[0] == 0x7F { text.push_str(&format!("refused, {}\r\n", hex(&b[..b.len().min(8)]))); continue }
                let d = &b[3..];
                let v = value(a, d);
                text.push_str(&format!("{} [{}]\r\n", v.as_deref().unwrap_or("an answer that is not understood"), hex(&d[..d.len().min(24)])));
                values.extend(v);
            }
            Ok(None) => { away.push(a.at); text.push_str("the gateway does not reach the module\r\n") }
            Err(Bad::Silent) if !past(link.end) => { away.push(a.at); text.push_str("no answer\r\n") }
            Err(Bad::Stopped) => { text.push_str("not finished\r\n"); return Outcome::Stopped }
            Err(e) => { text.push_str(&format!("the connection ended, {e:?}\r\n")); break }
        }
    }
    text.push_str(&format!("\r\n{answered} of {QUESTIONS} questions were answered, {} values understood\r\n", values.len()));
    Outcome::In { values, answered }
}
