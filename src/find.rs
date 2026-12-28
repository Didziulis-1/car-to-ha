// SPDX-License-Identifier: GPL-3.0-only
//! Whether the unit has PhysicalMemory.dll, and what its functions are called. On a 3.2 the engine speed was read with it, out of
//! the memory of another core of the chip. A 3.0 has another chip, so the places in memory known from there are of no use here.
//!
//! Only the library's file is looked at, as any other file. It is not loaded, none of its functions is called, and no memory is read.

use alloc::{format, string::String, vec};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::{more, telemetry::{source, Source}};

extern "C" {
    /// place: 0 the folder Windows, 1 where the car's library is. -2: no such file, or no such place; -1: it is there, but cannot be read.
    fn ihu_x_look_for(place: i32, bytes: *mut u8, n: u32) -> i32;
}
const LONGEST: i32 = 4 << 20;
const MOST_NAMES: usize = 400;
static DONE: AtomicBool = AtomicBool::new(false);

/// Call on every beat. Once in a run, after all that matters more.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car || !more::done() || DONE.swap(true, Relaxed) { return }
    let mut found = false;
    for place in 0..2 {
        let size = unsafe { ihu_x_look_for(place, core::ptr::null_mut(), 0) };
        if size == -2 { continue }
        found = true;
        if !(1..=LONGEST).contains(&size) { log(&format!("[find] PhysicalMemory.dll is there, but cannot be read: {size}")); continue }
        let mut file = vec![0u8; size as usize];
        if unsafe { ihu_x_look_for(place, file.as_mut_ptr(), size as u32) } != size { log("[find] PhysicalMemory.dll was not read whole"); continue }
        let Some(names) = more::exports(&file) else { log("[find] PhysicalMemory.dll has no list of names"); continue };
        log(&format!("[find] PhysicalMemory.dll: {size} bytes, {} names", names.len()));
        let mut line = String::new();
        for name in names.iter().take(MOST_NAMES) {
            if !line.is_empty() && line.len() + name.len() > 300 { log(&format!("[find] {line}")); line.clear() }
            if !line.is_empty() { line.push(' ') }
            line.push_str(name);
        }
        if !line.is_empty() { log(&format!("[find] {line}")) }
    }
    if !found { log("[find] PhysicalMemory.dll: this unit does not have it") }
}
