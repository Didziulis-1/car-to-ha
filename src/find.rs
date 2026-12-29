// SPDX-License-Identifier: GPL-3.0-only
//! What the unit's own programs could give: the names of the functions in some of its libraries, and of the signal handlers in
//! VehicleFunction.exe, which is said to pass the car's signals on. Once for each version of the app; the names go to the log
//! and to the USB stick.
//!
//! AppSettingLib.dll is part of the ROM on a 3.0 and does not open as a file (29 December 2026). The app has it loaded for
//! src/settings.rs, so its names are looked for in the app's own memory, around its code. No other program's memory is read.
//!
//! The files are only looked at as files. Nothing is loaded or called here. PhysicalMemory.dll, with
//! which the engine speed was read on a 3.2, is one of them: a 3.0 has another chip, so the places known from there are of no use.

use alloc::{collections::{BTreeSet, VecDeque}, format, string::{String, ToString}, vec, vec::Vec};
use core::cell::RefCell;
use core::ffi::c_void;

use crate::{more, telemetry::{source, Source}, unit};

extern "C" {
    /// The size, or -2: there is no such file, or below -9: it does not open, with error -9 - n. With n, bytes from there on.
    fn ihu_x_file(path: *const u16, attributes: *mut u32, from: u32, bytes: *mut u8, n: u32) -> i32;
    /// Tells of each thing in a folder. How many there were, or -1.
    fn ihu_x_list(pattern: *const u16, tell: extern "C" fn(*mut c_void, *const u16, u32), to: *mut c_void) -> i32;
    /// The folder of the car's library, with the last backslash. Its length, or 0.
    fn ihu_x_victoria_folder(path: *mut u16, n: u32) -> i32;
    /// 4096 bytes around the code of AppSettingLib.dll. 1, 2: read. 0: nothing there. -1: not loaded.
    fn ihu_x_settings_page(page: i32, bytes: *mut u8) -> i32;
}

const LIBRARIES: [&str; 5] = ["AppSettingLib.dll", "IPILib.dll", "iccom_if.dll", "shm.dll", "PhysicalMemory.dll"];
const PROGRAM: &str = "VehicleFunction.exe";
/// May hold something of the driver's: only whether it is there, and how large.
const KEPT: &str = "\\SD1\\VFUNC_INFO";
const DONE: &str = "find-done.txt";
const TRIES: &str = "find-tries.txt"; // looking into the memory is left out after two starts at which it did not come to an end
/// One of the names that the library is known to have: the list with this in it is the one.
const KNOWN: &[u8] = b"?GetSpeedUnit@APS_UserDataSetting@@QAAEXZ";
const PAGES: i32 = 512; // to each side: 2 MB
const LONGEST_LIST: usize = 1 << 20;
const NAMES: &str = "file-names.txt"; // the host copies it to the stick
const LONGEST: i32 = 4 << 20;
const BLOCK: usize = 32 << 10;
const MOST_LOGGED: usize = 3000; // AppSettingLib.dll was seen to have 2490
const MOST_FOUND: usize = 3000;
const FOLDER: u32 = 0x10;

struct Find { began: bool, lines: VecDeque<String>, finish: bool }
struct Shared(RefCell<Find>);
unsafe impl Sync for Shared {} // the GUI thread only
static FIND: Shared = Shared(RefCell::new(Find { began: false, lines: VecDeque::new(), finish: false }));

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn look(path: &str) -> (i32, u32) {
    let mut attributes = 0;
    (unsafe { ihu_x_file(wide(path).as_ptr(), &mut attributes, 0, core::ptr::null_mut(), 0) }, attributes)
}
fn read(path: &str, from: u32, to: &mut [u8]) -> bool {
    unsafe { ihu_x_file(wide(path).as_ptr(), &mut 0, from, to.as_mut_ptr(), to.len() as u32) >= 0 }
}

/// What is in a folder: the names, and which are folders.
fn list(folder: &str) -> Option<Vec<(String, bool)>> {
    extern "C" fn tell(to: *mut c_void, name: *const u16, attributes: u32) {
        let n = (0..260).take_while(|i| unsafe { *name.add(*i) } != 0).count();
        let name = String::from_utf16_lossy(unsafe { core::slice::from_raw_parts(name, n) });
        let all = unsafe { &mut *(to as *mut Vec<(String, bool)>) };
        if name != "." && name != ".." && all.len() < 5000 { all.push((name, attributes & FOLDER != 0)) }
    }
    let mut all: Vec<(String, bool)> = Vec::new();
    let n = unsafe { ihu_x_list(wide(&format!("{folder}*")).as_ptr(), tell, &mut all as *mut _ as *mut c_void) };
    (n >= 0).then_some(all)
}

/// Where the files are: in the two usual folders, else the first of that name, not deep down and not on a USB stick.
fn places() -> Vec<(&'static str, Option<String>)> {
    let mut usual = vec!["\\Windows\\".to_string()];
    let mut own = [0u16; 300];
    let n = unsafe { ihu_x_victoria_folder(own.as_mut_ptr(), own.len() as u32) };
    if n > 0 { usual.push(String::from_utf16_lossy(&own[..n as usize])) }
    let mut all: Vec<_> = LIBRARIES.into_iter().chain([PROGRAM])
        .map(|name| (name, usual.iter().map(|f| format!("{f}{name}")).find(|p| look(p).0 != -2))).collect();
    let (mut folders, mut seen) = (VecDeque::from([("\\".to_string(), 0)]), 0);
    while let Some((folder, deep)) = folders.pop_front() {
        if seen > 10_000 || all.iter().all(|a| a.1.is_some()) { break }
        for (name, is_folder) in list(&folder).unwrap_or_default() {
            seen += 1;
            if is_folder {
                let stick = deep == 0 && name.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("UH"));
                if !stick && deep < 4 && folders.len() < 1000 { folders.push_back((format!("{folder}{name}\\"), deep + 1)) }
            } else if let Some(a) = all.iter_mut().find(|a| a.1.is_none() && a.0.eq_ignore_ascii_case(&name)) { a.1 = Some(format!("{folder}{name}")) }
        }
    }
    all
}

/// The names of handlers and of what is told, among the texts of a program: one byte a letter, or two.
#[derive(Default)]
struct Texts { runs: [String; 3], last: u8, at: usize, found: BTreeSet<String> }
impl Texts {
    fn letter(&mut self, run: usize, b: Option<u8>) {
        match b {
            Some(b) => if self.runs[run].len() < 200 { self.runs[run].push(b as char) },
            None => {
                let s = core::mem::take(&mut self.runs[run]);
                let after = |start: &str| s.find(start).filter(|i| s.as_bytes().get(i + start.len()).is_some_and(|b| b.is_ascii_uppercase())).map(|i| &s[i..]);
                let name = after("VF").filter(|n| n.contains("Handler")).or_else(|| after("Notify"));
                if let Some(n) = name { if self.found.len() < MOST_FOUND { self.found.insert(n.into()); } }
            }
        }
    }
    fn take(&mut self, bytes: &[u8]) {
        let good = |b: u8| (b.is_ascii_alphanumeric() || b == b'_').then_some(b);
        for &b in bytes {
            self.letter(0, good(b));
            self.letter(1 + self.at % 2, if b == 0 { good(self.last) } else { None });
            self.last = b;
            self.at += 1;
        }
    }
    fn end(mut self) -> BTreeSet<String> { for i in 0..3 { self.letter(i, None) } self.found }
}

fn names_of(name: &str, path: &str, size: i32) -> Result<Vec<String>, &'static str> {
    if name == PROGRAM {
        let (mut texts, mut buf, mut from) = (Texts::default(), vec![0u8; BLOCK], 0);
        while from < size as usize {
            let n = BLOCK.min(size as usize - from);
            if !read(path, from as u32, &mut buf[..n]) { return Err("was not read whole") }
            texts.take(&buf[..n]);
            from += n;
        }
        return Ok(texts.end().into_iter().collect());
    }
    if size > LONGEST { return Err("is too large") }
    let mut file = Vec::new();
    if file.try_reserve_exact(size as usize).is_err() { return Err("is too large for the memory") }
    file.resize(size as usize, 0u8);
    if !read(path, 0, &mut file) { return Err("was not read whole") }
    Ok(more::exports(&file).ok_or("has no list of names")?.into_iter().map(String::from).collect())
}

/// The names a library gives stand one after the other, each with a 0 at its end. `list`: such a run of texts.
fn names_in(list: &[u8]) -> Vec<String> {
    list.split(|b| *b == 0).filter(|n| n.len() > 3).map(|n| String::from_utf8_lossy(n).into_owned()).collect()
}

/// The longest run of texts with the known name in it, and how many pages could be read in each of the two ways.
/// `page`: as ihu_x_settings_page. None: the library is not loaded.
fn longest_list(page: impl Fn(i32, &mut [u8]) -> i32) -> Option<(Vec<u8>, [u32; 3])> {
    let (mut best, mut run, mut ways, mut buf) = (Vec::new(), Vec::new(), [0; 3], vec![0u8; 4096]);
    let mut end = |run: &mut Vec<u8>| {
        if run.len() > best.len() && run.windows(KNOWN.len()).any(|w| w == KNOWN) { best = core::mem::take(run) }
        run.clear();
    };
    for i in -PAGES..PAGES {
        let way = page(i, &mut buf);
        if way < 0 { return None }
        ways[way as usize % 3] += 1;
        if way == 0 { end(&mut run); continue }
        for &b in &buf {
            let text = (0x21..0x7F).contains(&b) || b == 0 && run.last().is_some_and(|l| *l != 0);
            if !text || run.len() >= LONGEST_LIST { end(&mut run) } else { run.push(b) }
        }
    }
    end(&mut run);
    Some((best, ways))
}

fn tell(lines: &mut Vec<String>, all: &mut String, head: String, names: &[String]) {
    all.push_str(&format!("== {head}\r\n{}\r\n\r\n", names.join("\r\n")));
    lines.push(head);
    let mut line = String::new();
    for name in names.iter().take(MOST_LOGGED) {
        if !line.is_empty() && line.len() + name.len() > 300 { lines.push(core::mem::take(&mut line)) }
        if !line.is_empty() { line.push(' ') }
        line.push_str(name);
    }
    if !line.is_empty() { lines.push(line) }
    if names.len() > MOST_LOGGED { lines.push(format!("and {} more, on the stick only", names.len() - MOST_LOGGED)) }
}

/// On another thread, as it takes a while. The lines for the log, and all names for the stick.
fn search(memory: bool) -> (Vec<String>, String) {
    let (mut lines, mut all) = (Vec::new(), format!("Car to HA {}: the names in the unit's files\r\n\r\n", env!("CARGO_PKG_VERSION")));
    for (name, path) in places() {
        let Some(path) = path else { lines.push(format!("{name}: this unit does not have it")); continue };
        let (size, attributes) = look(&path);
        if size <= 0 { lines.push(format!("{path}: attributes {attributes:x}, cannot be read: {size}")); continue }
        let names = match names_of(name, &path, size) {
            Ok(n) => n,
            Err(why) => { lines.push(format!("{path}: attributes {attributes:x}, {size} bytes, {why}")); continue }
        };
        let head = format!("{path}: attributes {attributes:x}, {size} bytes, {} names", names.len());
        tell(&mut lines, &mut all, head, &names);
    }
    if memory {
        const OWN: &str = "AppSettingLib.dll as the app has it loaded";
        match longest_list(|i, b| unsafe { ihu_x_settings_page(i, b.as_mut_ptr()) }) {
            None => lines.push(format!("{OWN}: it is not loaded")),
            Some((list, [none, one, two])) => {
                let mut names = names_in(&list);
                // the last ones first: up to 0.9.7 the list was cut after 1500, and those that were cut off are what is missing
                names.reverse();
                tell(&mut lines, &mut all, format!("{OWN}: {} names; pages read {one} and {two}, not there {none}", names.len()), &names);
            }
        }
    }
    lines.push(match look(KEPT) {
        (-2, _) => format!("{KEPT}: this unit does not have it"),
        (_, a) if a & FOLDER != 0 => format!("{KEPT}: a folder with {} things in it", list(&format!("{KEPT}\\")).map_or(0, |l| l.len())),
        (size, a) => format!("{KEPT}: attributes {a:x}, {size} bytes"),
    });
    (lines, all)
}

/// Call on every beat. After all that matters more.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car || !more::done() { return }
    let mut f = FIND.0.borrow_mut();
    let version = env!("CARGO_PKG_VERSION");
    if !f.began {
        f.began = true;
        if unit::read(DONE).is_some_and(|b| b == version.as_bytes()) { log("[find] was done in a run before: CarToHa-files.txt on the stick"); return }
        let tries = [2, 1].into_iter().find(|n| unit::read(TRIES).is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
        let memory = tries < 2;
        if memory { unit::write(TRIES, format!("{version} {}", tries + 1).as_bytes()); } else { log("[find] the loaded library is left out: it did not go well twice") }
        log("[find] looks for the unit's files"); // the last line, should it end the app
        let started = unit::background(move |_| search(memory), |news| if let unit::News::Done((lines, all)) = news {
            unit::write(NAMES, all.as_bytes());
            let mut f = FIND.0.borrow_mut();
            f.lines = lines.into();
            f.finish = true;
        });
        if started.is_none() { log("[find] no thread for it") }
        return;
    }
    // a few at a time, so that the screen does not wait for the log
    for _ in 0..3 { if let Some(l) = f.lines.pop_front() { log(&format!("[find] {l}")) } }
    if f.finish && f.lines.is_empty() {
        f.finish = false;
        unit::write(DONE, version.as_bytes());
        log("[find] done");
    }
}
