// SPDX-License-Identifier: GPL-3.0-only
//! Where the car was while nothing could be sent, for when there is a connection again. Home Assistant takes only what is so
//! now, so these go to an entity of their own, each with its time: were they given to the car's own entity, an automation could
//! take a place from minutes ago for the car arriving. Kept in memory only: no file of the app says where the car was.

use alloc::{format, vec::Vec};
use core::cell::RefCell;

use crate::{ha::{Config, Item}, telemetry::Telemetry, trip::{iso, metres_between}};

/// Unix time, latitude and longitude, km/h
#[derive(Clone, Copy)]
struct Point { utc: u32, at: (f64, f64), kmh: Option<f32> }
struct Kept { points: Vec<Point>, from: Option<(f64, f64)> }
struct Shared(RefCell<Kept>);
unsafe impl Sync for Shared {} // the GUI thread only
static KEPT: Shared = Shared(RefCell::new(Kept { points: Vec::new(), from: None }));

const STEP_M: f64 = 25.0;
/// Failures come every few seconds, and each has a place: about as many as would have been sent are enough.
const STEP_S: u32 = 8;
/// An hour of driving. With more than that every other one is dropped, so that the whole way stays.
const MOST: usize = 360;
/// In one sending: each is a request of its own, on a connection that has just come back.
const AT_ONCE: usize = 15;

/// Keeps where the car is, or was when a sending began that has failed.
pub fn keep(t: &Telemetry) {
    let Some(at) = t.position else { return };
    if t.utc == 0 { return }
    let k = &mut *KEPT.0.borrow_mut();
    let i = k.points.partition_point(|p| p.utc < t.utc);
    let before = match i { 0 => *k.from.get_or_insert(at), i => k.points[i - 1].at };
    let close = |p: &Point| p.utc.abs_diff(t.utc) < STEP_S || metres_between(p.at, at) < STEP_M;
    if metres_between(before, at) < STEP_M || k.points[..i].last().is_some_and(close) || k.points.get(i).is_some_and(close) { return }
    k.points.insert(i, Point { utc: t.utc, at, kmh: t.speed_kmh });
    if k.points.len() > MOST { let mut n = 0; k.points.retain(|_| { n += 1; n % 2 == 1 }) }
}

/// Home Assistant has this place as the car's own.
pub fn arrived(at: (f64, f64)) { KEPT.0.borrow_mut().from = Some(at) }

/// The oldest ones, and the time of the last of them. Give that to `taken` once Home Assistant has them.
pub fn next(cfg: &Config) -> (Vec<Item>, u32) {
    let k = KEPT.0.borrow();
    let some = &k.points[..k.points.len().min(AT_ONCE)];
    let items = some.iter().map(|p| Item { entity: format!("sensor.{}_gps_late", cfg.prefix), json: format!(
        "{{\"state\":\"{}\",\"attributes\":{{\"latitude\":{:.6},\"longitude\":{:.6},\"gps_accuracy\":15,\"speed_kmh\":{},\"device_class\":\"timestamp\",\"icon\":\"mdi:map-clock\",\"friendly_name\":\"Volvo was here (sent late)\"}}}}",
        iso(p.utc), p.at.0, p.at.1, p.kmh.map_or("null".into(), |v| format!("{v:.0}"))) }).collect();
    (items, some.last().map_or(0, |p| p.utc))
}

/// True: there are more.
pub fn taken(until: u32) -> bool {
    let points = &mut KEPT.0.borrow_mut().points;
    points.retain(|p| p.utc > until);
    !points.is_empty()
}

/// For another server they are not meant.
pub fn forget() { KEPT.0.borrow_mut().points.clear() }
