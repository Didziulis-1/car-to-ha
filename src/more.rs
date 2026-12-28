// SPDX-License-Identifier: GPL-3.0-only
//! For finding out what else the car gives. The names of all functions of its library go to a file, which is copied to the
//! USB stick. Those that only read something of the car (`wanted`) are called, and what they give is logged when it changes.
//!
//! What they are on a 3.0 is not known beforehand, so any of them may end the app or hold it. Hence they are called only
//! once everything else has gone well, and not any more after two starts at which that did not go well.

use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use core::cell::RefCell;
use core::ffi::c_void;

use crate::{telemetry::{hex, now, source, Source}, unit};

extern "C" {
    fn ihu_x_victoria_file(bytes: *mut u8, n: u32) -> i32;
    fn ihu_x_victoria_object(get_instance: *const u16, initialize: *const u16) -> *mut c_void;
    fn ihu_x_victoria_function(name: *const u16) -> *mut c_void;
    fn ihu_x_victoria_struct(object: *mut c_void, function: *mut c_void, out: *mut u8, n: u32) -> i32;
    fn ihu_x_victoria_number(object: *mut c_void, function: *mut c_void) -> u32;
}

const BEGIN_MS: u32 = 12_000;
const WELL_MS: u32 = 8000;
const TRIES: &str = "more-tries.txt";
const MOST_LINES: u32 = 3000;
const LONGEST: usize = 256;

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

/// The names in a library file's export table, or None if it is not as expected.
pub fn exports(f: &[u8]) -> Option<Vec<&str>> {
    let u16at = |at: usize| Some(u16::from_le_bytes(f.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize);
    let u32at = |at: usize| Some(u32::from_le_bytes(f.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    let pe = u32at(0x3C)?;
    if f.get(..2)? != b"MZ" || f.get(pe..pe.checked_add(4)?)? != b"PE\0\0" { return None }
    let (sections, table) = (u16at(pe + 6)?, pe + 24 + u16at(pe + 20)?);
    let place = |rva: usize| (0..sections).find_map(|i| {
        let s = table + 40 * i;
        let (start, size, raw) = (u32at(s + 12)?, u32at(s + 16)?, u32at(s + 20)?);
        (rva >= start && rva - start < size).then(|| raw.checked_add(rva - start))?
    });
    let dir = place(u32at(pe + 24 + 96)?)?;
    let (n, names) = (u32at(dir + 24)?, place(u32at(dir + 32)?)?);
    if n > 20_000 { return None }
    (0..n).map(|i| {
        let s = f.get(place(u32at(names + 4 * i)?)?..)?;
        core::str::from_utf8(&s[..s.iter().take(1000).position(|b| *b == 0)?]).ok()
    }).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Gives { Struct, Number(u32) }

/// Only a function that is called Get..., belongs to a class of the car's own data, takes nothing, and gives a number or a
/// struct of the car's. Not one that asks for, sets or releases anything, and none that gives text.
fn wanted(name: &str) -> Option<(&str, Gives)> {
    let (who, how) = name.strip_prefix('?')?.split_once("@@")?;
    let (function, class) = who.split_once('@')?;
    if !function.starts_with("Get") || !class.starts_with("QVICIFCar") || class.contains(['@', '?']) { return None }
    if class == "QVICIFCarSignal" && ["GetInfo", "GetInfoExtension"].contains(&function) { return None } // src/telemetry.rs has them
    if function == "GetDriverDistraction" { return None } // two numbers that go up and down all the time: it filled a third of the log
    let what = how.strip_prefix("QBA").or(how.strip_prefix("QAA"))?.strip_suffix("XZ")?;
    let gives = match what {
        "_N" | "C" | "D" | "E" => Gives::Number(0xFF),
        "F" | "G" => Gives::Number(0xFFFF),
        "H" | "I" | "J" | "K" | "M" => Gives::Number(!0),
        _ if what.starts_with("?AW4") && what.ends_with('@') => Gives::Number(!0),
        _ if what.starts_with("?AUQVICIF_Car") && what.ends_with('@') && !what.contains("String") => Gives::Struct,
        _ => return None,
    };
    Some((class, gives))
}

struct Reader { label: String, object: *mut c_void, function: *mut c_void, gives: Gives, last: Option<Vec<u8>> }
struct More { state: u8, began: u32, looked: u32, lines: u32, next: usize, readers: Vec<Reader> }
struct Shared(RefCell<More>);
unsafe impl Sync for Shared {} // the GUI thread only
static MORE: Shared = Shared(RefCell::new(More { state: 0, began: 0, looked: 0, lines: 0, next: 0, readers: Vec::new() }));

fn find(log: &dyn Fn(&str)) -> Vec<Reader> {
    let size = unsafe { ihu_x_victoria_file(core::ptr::null_mut(), 0) };
    if !(1..=16 << 20).contains(&size) { log(&format!("[more] the library's file cannot be read: {size}")); return Vec::new() }
    let mut file = vec![0u8; size as usize];
    if unsafe { ihu_x_victoria_file(file.as_mut_ptr(), size as u32) } != size { log("[more] the library's file was not read whole"); return Vec::new() }
    let Some(names) = exports(&file) else { log("[more] the library's file has no list of names"); return Vec::new() };
    unit::write("car-names.txt", names.join("\r\n").as_bytes());
    let mut objects: BTreeMap<&str, *mut c_void> = BTreeMap::new();
    let mut readers = Vec::new();
    for name in &names {
        let Some((class, gives)) = wanted(name) else { continue };
        let object = *objects.entry(class).or_insert_with(|| {
            let (get, init) = (format!("?GetInstance@{class}@@SAPAV1@XZ"), format!("?Initialize@{class}@@QAAXXZ"));
            if !names.contains(&get.as_str()) || !names.contains(&init.as_str()) { return core::ptr::null_mut() }
            log(&format!("[more] starts {class}"));
            unsafe { ihu_x_victoria_object(wide(&get).as_ptr(), wide(&init).as_ptr()) }
        });
        let function = unsafe { ihu_x_victoria_function(wide(name).as_ptr()) };
        if object.is_null() || function.is_null() { log(&format!("[more] cannot use {name}")); continue }
        readers.push(Reader { label: name[1..].split("@@").next().unwrap_or(name).into(), object, function, gives, last: None });
    }
    log(&format!("[more] {} names, {} to read", names.len(), readers.len()));
    readers
}

/// What they gave last, without the "Get" and the class.
pub fn values() -> Vec<(String, Vec<u8>)> {
    let name = |label: &str| label.split('@').next().unwrap_or(label).trim_start_matches("Get").into();
    MORE.0.borrow().readers.iter().filter_map(|r| Some((name(&r.label), r.last.clone()?))).collect()
}

/// It has gone well, or is left out.
pub fn done() -> bool { MORE.0.borrow().state >= 2 }

/// Call on every beat.
pub fn beat(started: u32, log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    let mut m = MORE.0.borrow_mut();
    let t = now();
    match m.state {
        0 if t.wrapping_sub(started) >= BEGIN_MS => {
            // the file: this version, and how often it has begun without it having gone well
            let version = env!("CARGO_PKG_VERSION");
            let tries = [2, 1].into_iter().find(|n| unit::read(TRIES).is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
            if tries == 2 {
                log("[more] left out: it did not go well twice");
                m.state = 3;
                return;
            }
            unit::write(TRIES, format!("{version} {}", tries + 1).as_bytes());
            m.state = 1;
            m.readers = find(log);
            m.began = now();
        }
        1 if m.next >= m.readers.len() && t.wrapping_sub(m.began) >= WELL_MS => {
            unit::write(TRIES, b"well");
            log("[more] goes well");
            m.state = 2;
        }
        _ => {}
    }
    // one of them on a beat, and each about once a second
    if !(1..=2).contains(&m.state) || m.readers.is_empty() || m.lines >= MOST_LINES { return }
    if m.next >= m.readers.len() {
        if t.wrapping_sub(m.looked) < 1000 { return }
        m.next = 0;
    }
    if m.next == 0 { m.looked = t }
    let i = m.next;
    m.next += 1;
    let r = &mut m.readers[i];
    if r.last.is_none() { log(&format!("[more] asks {}", r.label)) } // the last line, should it end the app
    let value = match r.gives {
        Gives::Number(mask) => (unsafe { ihu_x_victoria_number(r.object, r.function) } & mask).to_le_bytes().to_vec(),
        Gives::Struct => {
            let mut b = vec![0u8; LONGEST];
            let n = unsafe { ihu_x_victoria_struct(r.object, r.function, b.as_mut_ptr(), LONGEST as u32) };
            b.truncate(n.clamp(0, LONGEST as i32) as usize);
            b
        }
    };
    if r.last.as_ref() == Some(&value) { return }
    log(&format!("[more] {}={}", r.label, hex(&value)));
    r.last = Some(value);
    m.lines += 1;
    if m.lines == MOST_LINES { log("[more] and no more of these") }
}
