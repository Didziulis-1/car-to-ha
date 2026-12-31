// SPDX-License-Identifier: GPL-3.0-only
//! All that the app has from the car, as the full screen lists it: first what is identified, then the rest as the car gives it.

use alloc::{format, string::{String, ToString}, vec, vec::Vec};

use crate::{choices, list, oil, service, settings, telemetry::{self, Telemetry}, trip::{iso, Report}};

pub type Line = (String, String);
const NONE: &str = "—";

fn line(name: &str, value: Option<String>) -> Line { (name.into(), value.unwrap_or_else(|| NONE.into())) }
fn shut(open: bool) -> String { if open { "Open" } else { "Shut" }.into() }
/// All shut, or which of the four are open. In the order of `telemetry::SEATS`, but short: three of them have to fit on the line.
fn which(some: &[Option<bool>]) -> Option<String> {
    telemetry::any_open(some)?;
    let open: Vec<&str> = some.iter().zip(["driver", "passenger", "behind driver", "behind passenger"]).filter(|(open, _)| **open == Some(true)).map(|(_, name)| name).collect();
    Some(match open.len() { 0 => "All shut".into(), 4 => "All open".into(), _ => format!("Open: {}", open.join(", ")) })
}
/// "2026-12-28 06:40 UTC"
fn time(utc: u32) -> Option<String> { (utc != 0).then(|| format!("{} UTC", iso(utc)[..16].replace('T', " "))) }

/// What is known, each with its unit. A value that the car does not give now has a dash, so the list keeps its order.
pub fn known(t: &Telemetry, trip: &Report) -> Vec<Line> {
    let began = trip.moved != 0;
    let level = |n: i32| if n == 0 { "Off".into() } else { format!("Level {n}") };
    let set = |s| match s { settings::Set::Low => "LO".into(), settings::Set::High => "HI".into(), settings::Set::Degrees(d) => format!("{d:.1} °C") };
    let mut all = vec![
        line(if t.car_speed.is_some() { "Speed (car)" } else if t.gps_kmh.is_some() { "Speed (GPS)" } else { "Speed" }, t.speed_kmh.map(|v| format!("{v:.0} km/h"))),
        line("Range", t.range_km.map(|v| format!("{v} km"))),
        line("Trip, or the last one", began.then(|| format!("{:.1} km", trip.metres / 1000.0))),
        line("Driving time", began.then(|| format!("{:.0} min", trip.seconds / 60.0))),
        line("Last parked", time(trip.parked)),
        line("Doors", which(&t.open[..telemetry::BOOT])),
        line("Boot", t.open[telemetry::BOOT].map(shut)),
        line("Windows", which(&t.open[telemetry::WINDOWS])),
        line("Roof", t.open[telemetry::ROOF].map(shut)),
        line("Ignition (test)", t.ignition.map(|on| if on { "On" } else { "Off" }.into())),
        line("Set temperature, driver", t.settings.as_ref().and_then(settings::driver_set).map(set)),
        line("Climate", t.climate.map(|works| if works { "Working" } else { "Off, or a door is open" }.into())),
        line("Fan", choices::fan(&t.choices).map(level)),
        line("Seat heating, driver", choices::seat_heat_driver(&t.choices).map(level)),
        line("Air speed from the vents (test)", t.vent_air.map(|v| format!("{v:.0}"))),
        line("Average speed, this trip", t.averages[0].map(|v| format!("{v} km/h"))),
        line("Average speed, long time", t.averages[1].map(|v| format!("{v} km/h"))),
        line("Day or night", t.day.map(|day| if day { "Day" } else { "Night" }.into())),
    ];
    let v = t.settings.as_ref();
    let tyres = v.map_or([None; 4], settings::tyres);
    all.extend(tyres.iter().zip(settings::WHEELS).map(|(bar, wheel)| line(&format!("Tyre, {wheel}"), bar.map(|b| format!("{b:.2} bar")))));
    all.push(line("Oil level (test)", t.oil.map(|o| format!("{} %{}", o.percent, match o.settled() { Some(true) => "", Some(false) => ", not after a stop", None => ", age not known" }))));
    all.push(line("Low fuel (test)", oil::low_fuel().map(|low| if low { "Yes" } else { "No" }.into())));
    all.push(line("Days to service (test)", service::value().map(|s| s.days.to_string())));
    all.push(line("Distance to service (test)", service::value().map(|s| s.distance.to_string())));
    all.push(line("Fuel use, last kilometre (test)", v.and_then(settings::last_km).map(|l| format!("{l:.1} L/100km"))));
    all.push(line("Mileage, from the navigation (test)", t.unit.mileage.map(|n| n.to_string())));
    all.push(line("Arrival (test)", t.unit.arrival.map(|a| a.time().unwrap_or_else(|| "None".into()))));
    all.push(line("Power mode (test)", t.unit.power.map(|n| n.to_string())));
    all.push(line("Movement: yaw, roll, pitch (test)", t.unit.movement.map(|[y, r, p]| format!("{y}, {r}, {p}"))));
    all.extend(list::values().into_iter().map(|v| line(&format!("{} (list)", v.title), Some(if v.unit.is_empty() { v.text } else { format!("{} {}", v.text, v.unit) }))));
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
        const NAMES: [&str; 11] = ["Fuel, average of ?", "Fuel, last km", "Fuel unit", "Speed unit", "Distance unit", "Temperature unit", "Driver's temperature", "Tyre, front left", "Tyre, front right", "Tyre, rear left", "Tyre, rear right"];
        all.extend(NAMES.iter().zip(v).filter(|(_, n)| **n != settings::NONE).map(|(name, n)| line(name, Some(n.to_string()))));
    }
    all.extend(choices::lines(&t.choices).map(|(name, n)| line(name, Some(n.to_string()))));
    if let Some(car) = &t.raw_car {
        for (i, b) in car.chunks_exact(4).enumerate() {
            let what = match i * 4 { 0 => " day 1, night 2", 16 => " speed unit", 20 => " distance unit", 24 => " fuel, average", 28 => " average speed", 32 => " fuel, last km", 36 => " range", _ => "" };
            all.push(line(&format!("Car {}{what}", i * 4), Some(telemetry::i32le(b).to_string())));
        }
    }
    if let Some(extra) = &t.raw_extra {
        for (i, b) in extra.iter().enumerate() {
            const NAMES: [&str; 14] = [" door, driver", " door, front passenger", " door, behind driver", " door, behind passenger", " boot", " window, driver", " window, front passenger", " window, behind driver", " window, behind passenger", " roof", " vent air", " vent air", " ignition, climate", ""];
            all.push(line(&format!("Extra {i}{}", NAMES[i]), Some(b.to_string())));
        }
    }
    // not its first eight bytes, the position, and not the six of the time
    if let Some(g) = &t.raw_gnss {
        for i in (8..14).chain(20..24) { all.push(line(&format!("Satellite {i}"), Some(g[i].to_string()))) }
    }
    all
}
