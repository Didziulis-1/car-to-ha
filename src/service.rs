// SPDX-License-Identifier: GPL-3.0-only
//! How many days and how far it is until the next service. The car tells both to the unit's own Telematics.exe only, as the messages DB87
//! and DB88, and that program keeps them in its memory. There src/peek.rs looks; host/victoria.cpp says where.
//!
//! Untried in a car. Both are 0 until the car has told them, so two zeros are taken for nothing known, never for a service that is due. The
//! unit of the distance is not known for sure, nor whether less than 0 is overdue: compare them with the car's own screen.

use core::cell::Cell;

use crate::peek::{Look, Peek};

extern "C" { fn ihu_x_service_read(days: *mut i32, distance: *mut i32, error: *mut u32) -> i32; }

/// Between two looks of src/oil.rs, and after src/probe.rs.
static PEEK: Peek = Peek::new("service", "service-tries.txt", 55_000, ihu_x_service_read);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Service { pub days: i32, pub distance: i32 }

struct Shared(Cell<(Option<Service>, bool)>); // and whether there is news
unsafe impl Sync for Shared {} // the GUI thread only
static IT: Shared = Shared(Cell::new((None, false)));

pub fn value() -> Option<Service> { IT.0.get().0 }
/// Once after there is another number: worth telling soon.
pub fn news() -> bool {
    let (value, news) = IT.0.get();
    IT.0.set((value, false));
    news
}

/// None: these say nothing. They come one after the other, so a single 0 may be one that is still to come: it counts at the second look.
fn taken(look: Look, before: Option<Look>) -> Option<Service> {
    let (_, days, distance, _) = look;
    if days == 0 && distance == 0 || (days == 0 || distance == 0) && before != Some(look) { return None }
    Some(Service { days, distance })
}

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    let Some((look, before)) = PEEK.beat(log) else { return };
    let new = taken(look, before);
    if new.is_some() && new != value() { IT.0.set((new, true)) }
}
