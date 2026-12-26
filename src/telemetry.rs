// SPDX-License-Identifier: GPL-3.0-only
//! The vehicle-telemetry snapshot: what we read from Volvo's QtVictoriaIF (via the thin C++ glue
//! in host/victoria.cpp) and hand to the UI and the Home Assistant client.
//!
//! Decoding lives here, in Rust, not in the C++ glue. The glue only copies raw bytes out of the
//! IHU's shared memory / GNSS callback; this module turns them into typed values.
//!
//! IMPORTANT: the struct field *offsets* are reverse-engineered and solid (see
//! docs/victoria-telemetry.md), but which field is gear vs speed, and the lat/lon scale, are
//! **provisional** - marked `PROVISIONAL` below. Every reading keeps its raw bytes
//! (`raw_car`, `raw_gnss`) so the values can be confirmed on-car by logging and watching them
//! move; pinning a field is then a one-line change here, with no re-RE needed.
//!
//! Off the unit (PC simulator, where QtVictoriaIF is absent) the data comes from a built-in
//! simulator source so the UI and publish path build, run and test without the car.

use alloc::{format, string::String};
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

use crate::telemetry::ffi::*;

mod ffi {
    extern "C" {
        pub fn ihu_x_victoria_init() -> i32;
        pub fn ihu_x_victoria_car_signal(info: *mut u8, ext: *mut u8) -> i32;
        pub fn ihu_x_victoria_gnss(gnss: *mut u8) -> u32;
        #[link_name = "ihu_x_GetTickCount"]
        pub fn get_tick_count() -> u32;
    }
}

fn now() -> u32 {
    unsafe { get_tick_count() }
}

// --- PROVISIONAL decode constants (confirm on-car, see docs/victoria-telemetry.md) ---------
/// GNSS latitude/longitude are int32; automotive GNSS commonly scales degrees by 1e7.
const PROVISIONAL_LATLON_SCALE: f64 = 1.0e-7;
/// QVICIF_CarSignal_Info offset 12 (u32, default 4 = invalid) is the gear candidate.
const CAR_GEAR_OFF: usize = 12;
/// QVICIF_CarSignal_Info offset 28 (u32) is the vehicle-speed candidate.
const CAR_SPEED_OFF: usize = 28;

/// Selector lever position.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Gear {
    #[default]
    Unknown,
    Park,
    Reverse,
    Neutral,
    Drive,
}

impl Gear {
    /// Home Assistant / UI label.
    pub fn label(self) -> &'static str {
        match self {
            Gear::Unknown => "unknown",
            Gear::Park => "P",
            Gear::Reverse => "R",
            Gear::Neutral => "N",
            Gear::Drive => "D",
        }
    }

    // PROVISIONAL: the on-wire enum ordering is unconfirmed; 4 is the "invalid" sentinel.
    fn from_raw(v: u32) -> Gear {
        match v {
            0 => Gear::Park,
            1 => Gear::Reverse,
            2 => Gear::Neutral,
            3 => Gear::Drive,
            _ => Gear::Unknown,
        }
    }
}

/// One reading of everything we can report. Fields are "best known"; `raw_*` keep the source
/// bytes for on-car confirmation and for the diagnostic log line.
#[derive(Clone, Default)]
pub struct Telemetry {
    pub has_fix: bool,
    pub lat: f64,
    pub lon: f64,
    pub speed_kmh: f32,
    pub heading_deg: f32,
    pub gear: Gear,
    /// true: read from the car's Victoria interface. false: the built-in simulator source.
    pub live: bool,
    pub raw_car: Option<[u8; 40]>,
    pub raw_gnss: Option<[u8; 24]>,
}

impl Telemetry {
    /// A one-line summary for the diagnostic log (and on-car field confirmation).
    pub fn summary(&self) -> String {
        let src = if self.live { "live" } else { "sim" };
        let fix = if self.has_fix {
            format!("{:.5},{:.5}", self.lat, self.lon)
        } else {
            String::from("no-fix")
        };
        let mut s = format!(
            "[tele] {src} gear={} {:.0}km/h hdg={:.0} {fix}",
            self.gear.label(),
            self.speed_kmh,
            self.heading_deg,
        );
        if let Some(c) = &self.raw_car {
            s.push_str(&format!(" car={}", hex(c)));
        }
        if let Some(g) = &self.raw_gnss {
            s.push_str(&format!(" gnss={}", hex(g)));
        }
        s
    }
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(char::from_digit((x >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((x & 0xf) as u32, 16).unwrap());
    }
    s
}

fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn i32le(b: &[u8]) -> i32 {
    i32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn u16le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

// 0 = not yet tried, 1 = live (Victoria present), 2 = simulated.
static MODE: AtomicU8 = AtomicU8::new(0);

/// Bring up the Victoria interface once. Returns true if the car's live data is available;
/// false means the simulator source will be used (e.g. in the PC simulator). Safe to call more
/// than once.
pub fn init() -> bool {
    let live = unsafe { ihu_x_victoria_init() } == 1;
    MODE.store(if live { 1 } else { 2 }, Relaxed);
    live
}

/// Latest reading. Uses the car when Victoria came up, otherwise the simulator source.
pub fn sample() -> Telemetry {
    match MODE.load(Relaxed) {
        0 => {
            // sample() before init(): fall back rather than skip a reading.
            if init() {
                sample_live()
            } else {
                sample_sim()
            }
        }
        1 => sample_live(),
        _ => sample_sim(),
    }
}

fn sample_live() -> Telemetry {
    let mut t = Telemetry {
        live: true,
        ..Default::default()
    };

    let mut car = [0u8; 40];
    let mut ext = [0u8; 14];
    if unsafe { ihu_x_victoria_car_signal(car.as_mut_ptr(), ext.as_mut_ptr()) } == 1 {
        // PROVISIONAL: offsets are RE-confirmed, semantics/scale are not. Raw kept below.
        t.gear = Gear::from_raw(u32le(&car[CAR_GEAR_OFF..CAR_GEAR_OFF + 4]));
        t.speed_kmh = u32le(&car[CAR_SPEED_OFF..CAR_SPEED_OFF + 4]) as f32;
        t.raw_car = Some(car);
    }

    let mut g = [0u8; 24];
    if unsafe { ihu_x_victoria_gnss(g.as_mut_ptr()) } != 0 {
        // PROVISIONAL: lat@0, lon@4 as int32; scale and the u16 speed/heading fields unconfirmed.
        t.lat = i32le(&g[0..4]) as f64 * PROVISIONAL_LATLON_SCALE;
        t.lon = i32le(&g[4..8]) as f64 * PROVISIONAL_LATLON_SCALE;
        t.heading_deg = (u16le(&g[12..14]) as f32) / 100.0;
        t.has_fix = t.lat != 0.0 || t.lon != 0.0;
        t.raw_gnss = Some(g);
    }
    t
}

/// A trig-free simulated drive: a diamond loop around a well-known public coordinate, so the map,
/// heading dial, speed and gear all move in the PC simulator without the car.
fn sample_sim() -> Telemetry {
    // centre on a universally recognizable spot (the Eiffel Tower) - placeholder demo data only.
    const C_LAT: f64 = 48.8584;
    const C_LON: f64 = 2.2945;
    const R: f64 = 0.0120; // ~1.3 km arms
    const PERIOD: u32 = 60_000; // one loop per minute

    let p = (now() % PERIOD) as f32 / PERIOD as f32 * 4.0; // 0..4
    let seg = (p as u32).min(3); // 0..3
    let f = (p - seg as f32) as f64; // 0..1 within the leg

    // N, E, S, W corners, travelled in order.
    let corners = [
        (C_LAT + R, C_LON),
        (C_LAT, C_LON + R),
        (C_LAT - R, C_LON),
        (C_LAT, C_LON - R),
    ];
    let a = corners[seg as usize];
    let b = corners[((seg + 1) % 4) as usize];

    // heading along each leg (NE, SE, SW, NW); speed slows at the corners.
    let heading = [135.0, 225.0, 315.0, 45.0][seg as usize];
    let speed = 20.0 + 30.0 * (1.0 - (2.0 * f as f32 - 1.0).abs()); // triangle 20..50

    Telemetry {
        has_fix: true,
        lat: a.0 + (b.0 - a.0) * f,
        lon: a.1 + (b.1 - a.1) * f,
        speed_kmh: speed,
        heading_deg: heading,
        gear: Gear::Drive,
        live: false,
        raw_car: None,
        raw_gnss: None,
    }
}
