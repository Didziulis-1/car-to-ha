// SPDX-License-Identifier: GPL-3.0-only
//! The vehicle-telemetry snapshot: what we read from Volvo's QtVictoriaIF (via the thin C++ glue
//! in host/victoria.cpp) and hand to the UI and the Home Assistant client.
//!
//! Decoding lives here, in Rust, not in the C++ glue. The glue only copies raw bytes out of the
//! IHU's shared memory / GNSS callback; this module turns them into typed values.
//!
//! Seen in one car with an IHU 3.0 (docs/ihu-3.0.md): the position comes, and with it a date and time in UTC. Which byte
//! is the gear is not known, so `watch` logs every change of them, next to the speed and heading that src/motion.rs works
//! out from the position. The car's own speed comes another way, from src/probe.rs.
//!
//! There is also a make-believe drive for the PC simulator. It runs only if the data folder has a file
//! `demo.txt`: a car whose library is missing or different must show nothing, not a drive through Paris.

use alloc::{format, string::String};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};

use crate::{motion::Motion, telemetry::ffi::*, trip::{self, Trip}};

mod ffi {
    extern "C" {
        pub fn ihu_x_victoria_init() -> i32;
        pub fn ihu_x_victoria_car_signal(info: *mut u8) -> i32;
        pub fn ihu_x_victoria_car_extra(extra: *mut u8) -> i32;
        pub fn ihu_x_victoria_satellites() -> i32;
        pub fn ihu_x_victoria_gnss(gnss: *mut u8) -> u32;
        #[link_name = "ihu_x_GetTickCount"]
        pub fn get_tick_count() -> u32;
    }
}

pub fn now() -> u32 {
    unsafe { get_tick_count() }
}

/// QVICIF_GNSS_Info starts with the longitude, then the latitude, both int32 in thousandths of an arcsecond.
/// Not from here: nis057489's Smart Home and Fuel read them so, and say that it works in a car with a 3.2.
const PER_DEGREE: f64 = 3_600_000.0;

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
}

/// One reading of everything we can report; None: the car does not tell. `raw_*` keep the source
/// bytes for on-car confirmation and for the diagnostic log line.
#[derive(Clone, Default)]
pub struct Telemetry {
    /// Latitude and longitude in degrees.
    pub position: Option<(f64, f64)>,
    /// The Unix time that came with it; 0: none.
    pub utc: u32,
    /// The main one: the car's own if there is one, else that of the position.
    pub speed_kmh: Option<f32>,
    /// The car's own, from src/probe.rs.
    pub car_speed: Option<i32>,
    /// That of the position alone.
    pub gps_kmh: Option<f32>,
    pub heading_deg: Option<f32>,
    pub gear: Option<Gear>,
    /// How far the fuel lasts. Where it is comes from Lysview's layout; to be compared with the driver display.
    pub range_km: Option<u32>,
    /// The driver's door is open.
    pub door: Option<bool>,
    /// What is open: see `openings`.
    pub open: [Option<bool>; OPENINGS],
    /// In km/h: of this trip, and over a long time. See `average`.
    pub averages: [Option<u8>; 2],
    pub day: Option<bool>,
    pub ignition: Option<bool>,
    /// Whether the climate works. See `climate`.
    pub climate: Option<bool>,
    /// How fast the climate blows. See `vent_air`.
    pub vent_air: Option<f64>,
    pub raw_car: Option<[u8; 40]>,
    pub raw_extra: Option<[u8; 14]>,
    pub raw_gnss: Option<[u8; 24]>,
    /// src/oil.rs
    pub oil: Option<crate::oil::Oil>,
    /// src/probe.rs
    pub unit: crate::probe::Values,
    /// src/settings.rs
    pub settings: Option<crate::settings::Values>,
    /// src/choices.rs
    pub choices: crate::choices::Values,
}

impl Telemetry {
    /// Without the car's own speed: that does not tell that there is a position.
    pub fn is_empty(&self) -> bool {
        self.position.is_none() && self.gps_kmh.is_none() && self.heading_deg.is_none() && self.gear.is_none()
    }

    /// A one-line summary for the diagnostic log (and on-car field confirmation). Never where the car is:
    /// the log goes to a USB stick and is meant to be shown to others.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "[tele] {:?} gear={} speed={:?} heading={:?} {}",
            source(),
            self.gear.map_or("-", Gear::label),
            self.speed_kmh,
            self.heading_deg,
            if self.position.is_some() { "position" } else { "no position" },
        );
        if let Some(c) = &self.raw_car {
            s.push_str(&format!(" car={}", hex(c)));
        }
        if let Some(g) = &self.raw_gnss {
            s.push_str(&format!(" gnss+8={}", hex(&g[8..])));
        }
        s
    }
}

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(char::from_digit((x >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((x & 0xf) as u32, 16).unwrap());
    }
    s
}

pub fn i32le(b: &[u8]) -> i32 {
    i32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Where the readings come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// The car's interface library is missing, or nothing in it answers.
    Nothing,
    Car,
    Demo,
    /// The app ended twice while it began to read the car, so this time it does not.
    HeldBack,
}
static SOURCE: AtomicU8 = AtomicU8::new(0);
pub fn source() -> Source {
    match SOURCE.load(Relaxed) {
        1 => Source::Car,
        2 => Source::Demo,
        3 => Source::HeldBack,
        _ => Source::Nothing,
    }
}

// Reading the car was only ever tried against a 3.2's library, and never in a car. If it ends the app, the app must not
// be lost for good: the file counts the starts at which reading began, and is set back once it has gone well for a while.
const TRIES: &str = "car-tries.txt";
const WELL_MS: u32 = 8000;
static TRYING: AtomicBool = AtomicBool::new(false);
static BEGAN: AtomicU32 = AtomicU32::new(0);

/// Finds out where the readings come from. Once, at the start.
pub fn init() -> Source {
    let n = if crate::unit::read("demo.txt").is_some() {
        2
    } else {
        let tries = crate::unit::read(TRIES).and_then(|b| b.first().copied()).map_or(0, |b| b.wrapping_sub(b'0'));
        if (2..10).contains(&tries) {
            crate::unit::write(TRIES, b"1"); // the next start tries once more
            3
        } else {
            crate::unit::write(TRIES, if tries == 1 { b"2" } else { b"1" });
            let ok = unsafe { ihu_x_victoria_init() } == 1;
            BEGAN.store(now(), Relaxed);
            TRYING.store(true, Relaxed);
            ok as u8
        }
    };
    SOURCE.store(n, Relaxed);
    source()
}

/// Call now and then: notes that reading the car has gone well.
pub fn settle() {
    if TRYING.load(Relaxed) && now().wrapping_sub(BEGAN.load(Relaxed)) >= WELL_MS {
        TRYING.store(false, Relaxed);
        crate::unit::write(TRIES, b"0");
    }
}

/// Latest reading. The GUI thread only.
pub fn sample() -> Telemetry {
    match source() {
        Source::Car => sample_live(),
        Source::Demo => sample_sim(),
        _ => Telemetry::default(),
    }
}

struct Watch { motion: Motion, trip: Trip, open: [Option<bool>; OPENINGS], averages: [Option<u8>; 2], news: bool, opened: Opened, ignition: Option<bool>, climate: Option<bool>, air_since: u32, seq: u32, looked: u32, told: u32, car: [u8; 40], extra: [u8; 14], lines: u32 }
struct Shared(RefCell<Watch>);
unsafe impl Sync for Shared {} // the GUI thread only
static WATCH: Shared = Shared(RefCell::new(Watch { motion: Motion::new(), trip: Trip::new(), open: [None; OPENINGS], averages: [None; 2], news: false, opened: [false; OPENINGS + 1], ignition: None, climate: None, air_since: 0, seq: 0, looked: 0, told: 0, car: [0; 40], extra: [0; 14], lines: 0 }));
/// About a megabyte of log. It is for finding out what the bytes mean, not for ever.
const MOST_LINES: u32 = 6000;
const TELL_MS: u32 = 10_000;

fn place(g: &[u8; 24]) -> Option<(f64, f64)> {
    let (lon, lat) = (i32le(&g[0..4]) as f64 / PER_DEGREE, i32le(&g[4..8]) as f64 / PER_DEGREE);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && (lat != 0.0 || lon != 0.0)).then_some((lat, lon))
}

/// Call on every beat, also while the tile is closed: follows the position, and returns a line for the log when a new one has
/// come or the car's bytes have changed. Never where the car is.
pub fn watch() -> Option<String> {
    if source() != Source::Car { return None }
    let mut w = WATCH.0.borrow_mut();
    let t = now();
    if t.wrapping_sub(w.looked) < 100 { return None }
    w.looked = t;
    let (mut car, mut extra, mut g) = ([0u8; 40], [0u8; 14], [0u8; 24]);
    let has_car = unsafe { ihu_x_victoria_car_signal(car.as_mut_ptr()) } == 1;
    let has_extra = unsafe { ihu_x_victoria_car_extra(extra.as_mut_ptr()) } == 1;
    let seq = unsafe { ihu_x_victoria_gnss(g.as_mut_ptr()) };
    let moved = seq != 0 && seq != w.seq;
    if moved {
        w.seq = seq;
        if let Some((lat, lon)) = place(&g) {
            w.motion.fix(t, lat, lon);
            let kmh = w.motion.speed(t);
            if w.trip.fix(t, trip::utc(&g[14..20]), lat, lon, kmh) { w.news = true }
        }
    }
    for (i, open) in openings(&extra).into_iter().enumerate().filter(|(_, open)| has_extra && open.is_some()) {
        if w.open[i].is_some() && open != w.open[i] { w.news = true; w.opened[i] |= open == Some(true) }
        w.open[i] = open;
    }
    if let Some(on) = ignition(&extra).filter(|_| has_extra) {
        if w.ignition.is_some_and(|before| before != on) { w.news = true; w.opened[IGNITION_OFF] |= !on }
        w.ignition = Some(on);
    }
    if has_extra {
        let works = climate(&extra);
        if w.climate.is_some() && works.is_some() && works != w.climate { w.news = true }
        if works == Some(true) && w.climate != works { w.air_since = t }
        w.climate = works;
    }
    if let Some((which, kmh)) = average(&car).filter(|_| has_car) { w.averages[which] = Some(kmh) }
    let changed = car != w.car || extra != w.extra;
    // a position alone comes once a second: it is told now and then, to see that there are any
    let due = moved && (w.told == 0 || t.wrapping_sub(w.told) >= TELL_MS);
    if !(due || changed) || w.lines >= MOST_LINES { return None }
    if moved { w.told = t.max(1) }
    w.lines += 1;
    // the average speed and the air change all the time: a line with nothing else is for the stick only (src/journal.rs)
    let (mut c, mut e) = (car, extra);
    c[28..32].copy_from_slice(&w.car[28..32]);
    e[10..12].copy_from_slice(&w.extra[10..12]);
    let much = c != w.car || e != w.extra;
    let mut s = String::from(if much { "[car] changed" } else if changed { "[car] a little:" } else { "[car]" });
    // what this car does not give is not in the log either: zeros would look like a reading
    if changed && has_car { s.push_str(&format!(" car={}", hex(&car))) }
    if changed && has_extra { s.push_str(&format!(" extra={}", hex(&extra))) }
    if moved { s.push_str(&format!(" fix={} sats={} kmh={:.1} deg={:.0}", hex(&g[8..]), unsafe { ihu_x_victoria_satellites() }, w.motion.speed(t).unwrap_or(-1.0), w.motion.heading().unwrap_or(-1.0))) }
    (w.car, w.extra) = (car, extra);
    if w.lines == MOST_LINES { s.push_str(" - and no more of these") }
    Some(s)
}

/// Byte 36, in kilometres; the unit of distance is at 20, 0 for them. 750 and 710 were seen in the car on two days.
fn range(car: &[u8; 40]) -> Option<u32> {
    let n = i32le(&car[36..]);
    (i32le(&car[20..]) == 0 && (1..=2000).contains(&n)).then_some(n as u32)
}
/// The driver's door, the three others, the boot, the four windows and the roof.
pub const OPENINGS: usize = 10;
pub const BOOT: usize = 4;
pub const WINDOWS: core::ops::Range<usize> = 5..9;
pub const ROOF: usize = 9;
/// In that order: the driver's, the front passenger's, then behind the driver, and behind the passenger. Windows the same.
pub const SEATS: [&str; 4] = ["Driver's", "Front passenger's", "Rear, driver's side", "Rear, passenger's side"];
/// The first ten bytes. A door is 2 when shut and 1 when open; 0 while nothing is known. A window or the roof is 1 when shut, and
/// all else is open, also on its way. Each was opened by itself in a car on 29 December 2026.
fn openings(extra: &[u8; 14]) -> [Option<bool>; OPENINGS] {
    core::array::from_fn(|i| match (i <= BOOT, extra[i]) {
        (_, 0 | 0xFF) => None,
        (true, n) => match n { 1 => Some(true), 2 => Some(false), _ => None },
        (false, n) => Some(n != 1),
    })
}
/// Whether any of them is open; None: nothing is known of any.
pub fn any_open(some: &[Option<bool>]) -> Option<bool> { some.iter().flatten().copied().reduce(|a, b| a || b) }

/// Those that have been opened since the last sending, and last whether the ignition was switched off.
pub type Opened = [bool; OPENINGS + 1];
const IGNITION_OFF: usize = OPENINGS;

/// Byte 12 is zero when the ignition is off, and never while it is on. Seen twice in a car: for three minutes, and for nine seconds.
fn ignition(extra: &[u8; 14]) -> Option<bool> {
    extra[..OPENINGS].iter().any(|b| *b != 0).then(|| extra[12] != 0)
}
/// Byte 12 again: 2 while the climate works, and 1 when it is off, or a door has been open for about five seconds. Tried in a car. It is
/// not the engine. Other numbers were not seen.
fn climate(extra: &[u8; 14]) -> Option<bool> {
    match (ignition(extra)?, extra[12]) { (false, _) | (_, 1) => Some(false), (_, 2) => Some(true), _ => None }
}
/// The air is not to be believed before: it was 6.5 just after the ignition had come on, and then 20 and more. With the climate off it
/// falls, and then is zero, also in the first moments after it has come on again.
const AIR_AFTER_MS: u32 = 10_000;
/// Bytes 10 and 11, a tenth of it. How fast the air is blown, unit not known: on 31 December 2026 it rose gently after the fan was
/// set higher and fell gently after it was set lower, 13 at level 1 and above 38 at 5 and 6. Before, it was taken for its warmth.
fn vent_air(extra: &[u8; 14]) -> Option<f64> {
    let n = i16::from_le_bytes([extra[10], extra[11]]);
    (climate(extra) == Some(true) && n != 0 && (-400..=900).contains(&n)).then_some(n as f64 / 10.0)
}

/// Byte 28, the average speed, goes back and forth between two numbers. One stays the same all day (33, then 32). The other has 256
/// added: on two days it grew on the way, fell while the car stood with the ignition on, and began anew after a night. The unit of speed
/// is at 16, 0 for km/h. Returns 0 or 1, the place in `averages`.
fn average(car: &[u8; 40]) -> Option<(usize, u8)> {
    let n = i32le(&car[28..]);
    match (i32le(&car[16..]), n) { (0, 1..=255) => Some((1, n as u8)), (0, 256..=511) => Some((0, n as u8)), _ => None }
}
/// The first number: 1 at midday, 2 in the evening and before sunrise.
fn day(car: &[u8; 40]) -> Option<bool> {
    match i32le(car) { 1 => Some(true), 2 => Some(false), _ => None }
}

/// How many the last position came with.
pub fn satellites() -> i32 { unsafe { ihu_x_victoria_satellites() } }

/// Where the car is, in degrees.
pub fn place_now() -> Option<(f64, f64)> {
    let mut g = [0u8; 24];
    if source() != Source::Car || unsafe { ihu_x_victoria_gnss(g.as_mut_ptr()) } == 0 { return None }
    place(&g)
}

/// The Unix time that came with the last position; 0: none.
pub fn time_now() -> u32 {
    let mut g = [0u8; 24];
    if source() != Source::Car || unsafe { ihu_x_victoria_gnss(g.as_mut_ptr()) } == 0 { return 0 }
    trip::utc(&g[14..20])
}
/// For how many seconds the car has been standing at that time, also over a start of the app. None: it moves, or it is not known.
pub fn stood(utc: u32) -> Option<u32> {
    let w = WATCH.0.borrow();
    if utc == 0 || w.trip.under_way() || w.trip.report.parked == 0 || w.motion.speed(now()).is_some_and(|v| v >= 3.0) { return None }
    utc.checked_sub(w.trip.report.parked)
}

/// In km/h, from the last positions alone.
pub fn gps_now() -> Option<f32> { WATCH.0.borrow().motion.speed(now()) }
/// To decide whether the car stands: the higher of that and the car's own, so that both have to say so. None if there is neither.
pub fn speed_now() -> Option<f32> {
    let car = crate::probe::speed().map(|v| v as f32);
    match (car, gps_now()) { (Some(a), Some(b)) => Some(a.max(b)), (a, b) => a.or(b) }
}

/// The trip that is under way, or the last one.
pub fn trip() -> trip::Report { WATCH.0.borrow().trip.report }
pub fn set_trip(r: trip::Report) { WATCH.0.borrow_mut().trip.report = r }
/// Once after the car has come to stand, or a door, the boot, a window, the roof, the ignition or the climate has changed: worth telling before the unit goes to sleep.
pub fn news() -> bool { core::mem::take(&mut WATCH.0.borrow_mut().news) }

/// For Home Assistant. What was opened and is shut again already is still told as open, once, and then as shut with the next sending.
/// The same for an ignition that was off for a moment. Also returns what was opened, for `not_told`.
pub fn sample_to_send() -> (Telemetry, Opened) {
    let mut t = sample();
    let mut w = WATCH.0.borrow_mut();
    let opened = core::mem::take(&mut w.opened);
    for (open, _) in t.open.iter_mut().zip(opened).filter(|(open, opened)| *opened && **open == Some(false)) {
        *open = Some(true);
        w.news = true;
    }
    if opened[IGNITION_OFF] && t.ignition == Some(true) { t.ignition = Some(false); w.news = true }
    t.door = t.open[0];
    (t, opened)
}
/// That sending did not get through.
pub fn not_told(opened: Opened) {
    let mut w = WATCH.0.borrow_mut();
    for (now, was) in w.opened.iter_mut().zip(opened) { *now |= was }
}

fn air_known() -> bool { let w = WATCH.0.borrow(); w.climate == Some(true) && now().wrapping_sub(w.air_since) >= AIR_AFTER_MS }

fn sample_live() -> Telemetry {
    let mut t = Telemetry::default();
    let mut car = [0u8; 40];
    if unsafe { ihu_x_victoria_car_signal(car.as_mut_ptr()) } == 1 { t.raw_car = Some(car); t.range_km = range(&car); t.day = day(&car) }
    let mut extra = [0u8; 14];
    if unsafe { ihu_x_victoria_car_extra(extra.as_mut_ptr()) } == 1 { t.raw_extra = Some(extra); t.ignition = ignition(&extra); t.climate = climate(&extra); t.vent_air = vent_air(&extra).filter(|_| air_known()); t.open = openings(&extra); t.door = t.open[0] }
    t.oil = crate::oil::value();
    t.unit = crate::probe::values();
    t.settings = crate::settings::values();
    t.choices = crate::choices::values();
    if crate::choices::fan(&t.choices) == Some(0) { t.vent_air = None } // told some seconds before byte 12
    let mut g = [0u8; 24];
    if unsafe { ihu_x_victoria_gnss(g.as_mut_ptr()) } != 0 {
        t.position = place(&g);
        t.utc = trip::utc(&g[14..20]);
        t.raw_gnss = Some(g);
    }
    t.car_speed = crate::probe::speed();
    t.gps_kmh = gps_now();
    t.speed_kmh = t.car_speed.map(|v| v as f32).or(t.gps_kmh);
    let w = WATCH.0.borrow();
    t.averages = w.averages;
    t.heading_deg = w.motion.heading();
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
        position: Some((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)),
        speed_kmh: Some(speed),
        gps_kmh: Some(speed),
        heading_deg: Some(heading),
        gear: Some(Gear::Drive),
        ..Default::default()
    }
}
