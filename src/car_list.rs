// SPDX-License-Identifier: GPL-3.0-only
//! All that the app has from the car, as the full screen lists it: first what is identified, then the rest as the car gives it.

use alloc::{format, string::{String, ToString}, vec, vec::Vec};

use crate::{more, settings, telemetry::{self, Telemetry}, trip::{iso, Report}};

pub type Line = (String, String);
const NONE: &str = "—";

fn line(name: &str, value: Option<String>) -> Line { (name.into(), value.unwrap_or_else(|| NONE.into())) }
/// "2026-12-28 06:40 UTC"
fn time(utc: u32) -> Option<String> { (utc != 0).then(|| format!("{} UTC", iso(utc)[..16].replace('T', " "))) }

/// What is known, each with its unit. A value that the car does not give now has a dash, so the list keeps its order.
pub fn known(t: &Telemetry, trip: &Report) -> Vec<Line> {
    let began = trip.moved != 0;
    let mut all = vec![
        line("Speed", t.speed_kmh.map(|v| format!("{v:.0} km/h"))),
        line("Range", t.range_km.map(|v| format!("{v} km"))),
        line("Trip, or the last one", began.then(|| format!("{:.1} km", trip.metres / 1000.0))),
        line("Driving time", began.then(|| format!("{:.0} min", trip.seconds / 60.0))),
        line("Last parked", time(trip.parked)),
        line("Driver's door", t.door.map(|open| if open { "Open" } else { "Shut" }.into())),
    ];
    let v = t.settings.as_ref();
    let tyres = v.map_or([None; 4], settings::tyres);
    all.extend(tyres.iter().enumerate().map(|(i, bar)| line(&format!("Tyre {}", i + 1), bar.map(|b| format!("{b:.2} bar")))));
    all.push(line("Fuel use, last kilometre (test)", v.and_then(settings::last_km).map(|l| format!("{l:.1} L/100km"))));
    all.push(line("Heading", t.heading_deg.map(crate::heading_text)));
    all.push(line("Position", t.position.map(|(lat, lon)| format!("{lat:.5}, {lon:.5}"))));
    all.push(line("Time from the satellites", time(t.utc)));
    all.push(line("Satellites", t.raw_gnss.map(|_| telemetry::satellites().to_string())));
    if let Some(g) = t.gear { all.push(line("Gear", Some(g.label().into()))) } // only in the demo as yet
    all
}

/// Everything as the car gives it, also what the lines above are made of: that is named, to compare.
pub fn raw(t: &Telemetry) -> Vec<Line> {
    let mut all = Vec::new();
    if let Some(v) = &t.settings {
        const NAMES: [&str; 11] = ["Fuel, average of ?", "Fuel, last km", "Fuel unit", "Speed unit", "Distance unit", "Temperature unit", "Driver's temperature", "Tyre 1", "Tyre 2", "Tyre 3", "Tyre 4"];
        all.extend(NAMES.iter().zip(v).filter(|(_, n)| **n != settings::NONE).map(|(name, n)| line(name, Some(n.to_string()))));
    }
    if let Some(car) = &t.raw_car {
        for (i, b) in car.chunks_exact(4).enumerate() {
            let what = match i * 4 { 20 => " distance unit", 24 => " fuel, average", 32 => " fuel, last km", 36 => " range", _ => "" };
            all.push(line(&format!("Car {}{what}", i * 4), Some(telemetry::i32le(b).to_string())));
        }
    }
    if let Some(extra) = &t.raw_extra {
        for (i, b) in extra.iter().enumerate() {
            all.push(line(&format!("Extra {i}{}", if i == 0 { " driver's door" } else { "" }), Some(b.to_string())));
        }
    }
    // not its first eight bytes, the position, and not the six of the time
    if let Some(g) = &t.raw_gnss {
        for i in (8..14).chain(20..24) { all.push(line(&format!("Satellite {i}"), Some(g[i].to_string()))) }
    }
    all.extend(more::values().into_iter().map(|(name, b)| (name, bytes(&b))));
    all
}

/// Those that are not zero, with their place: most of these are nothing but zeros.
fn bytes(b: &[u8]) -> String {
    let some: Vec<String> = b.iter().enumerate().filter(|(_, n)| **n != 0).map(|(i, n)| format!("{i}: {n}")).collect();
    match (b.len(), some.is_empty()) { (0, _) => NONE.into(), (n, true) => format!("{n} zeros"), _ => some.join(", ") }
}
