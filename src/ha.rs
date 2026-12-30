// SPDX-License-Identifier: GPL-3.0-only
//! Publishes the telemetry snapshot to Home Assistant over its REST API (POST /api/states/<id>
//! with a long-lived bearer token). GPS becomes a device_tracker entity (so it shows on the HA
//! map); speed, heading and gear become sensors. Runs on a worker thread - http/net block - so the
//! GUI thread only hands it a snapshot and the config.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{choices, http, more, signals, voltage};
use crate::settings::{self, Set};
use crate::telemetry::{any_open, hex, Telemetry, BOOT, ROOF, SEATS, WINDOWS};
use crate::trip::{iso, Report};
use crate::unit;

/// A text file as Notepad may save it.
pub fn decode(raw: &[u8]) -> String {
    match raw {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(raw).into_owned(),
    }
}

/// Where to publish. Saved in the "ha" record as six lines: host, port, token, prefix, enabled, log.
#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub prefix: String,
    pub enabled: bool,
    pub log: bool, // whether the app's log is sent too
}

impl Config {
    /// The saved settings exactly as entered (for the settings screen), or None if never saved.
    pub fn stored() -> Option<Config> {
        let raw = unit::load("ha")?;
        let s = String::from_utf8(raw).ok()?;
        let mut lines = s.lines();
        let host = lines.next().unwrap_or("").trim().to_string();
        let port = lines.next().unwrap_or("").trim().parse().unwrap_or(8123);
        let token = lines.next().unwrap_or("").trim().to_string();
        let prefix = {
            let p = lines.next().unwrap_or("").trim();
            if p.is_empty() { "volvo" } else { p }.to_string()
        };
        let enabled = lines.next().unwrap_or("").trim() == "1";
        let log = lines.next().map_or(true, |l| l.trim() != "0"); // up to 0.9.3 there was no such line, and the log was sent
        Some(Config { host, port, token, prefix, enabled, log })
    }

    /// The settings to publish with: present only when enabled and complete.
    pub fn active() -> Option<Config> { Self::complete().filter(|c| c.enabled) }

    /// For the buttons, also while nothing is published.
    pub fn complete() -> Option<Config> {
        let mut c = Self::stored().filter(|c| !c.host.is_empty() && !c.token.is_empty())?;
        let port = c.port; // a record of an older version may have any text there
        c.set_address(Some(port)).ok()?;
        Some(c)
    }

    /// The settings from the text file on a USB stick, or what is wrong with it. Lines of "name = value", in any order;
    /// "#" starts a remark. Server and token must both be there: a file with a server alone would make the app send the
    /// token it has to whatever server a stranger's stick names.
    pub fn from_text(text: &str) -> Result<Config, &'static str> {
        let mut c = Config { host: String::new(), port: 8123, token: String::new(), prefix: "volvo".into(), enabled: true, log: true };
        let yes = |v: &str| !matches!(v.to_ascii_lowercase().as_str(), "no" | "off" | "0" | "false");
        let mut port = "";
        for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            let Some(at) = line.find(['=', ':']) else { continue };
            let value = line[at + 1..].trim().trim_matches(['"', '\'']).trim();
            if value.is_empty() { continue }
            match line[..at].trim().to_ascii_lowercase().as_str() {
                "server" | "host" | "address" => c.host = value.into(),
                "port" => port = value,
                "token" => c.token = value.into(),
                "prefix" => c.prefix = value.into(),
                "publish" => c.enabled = yes(value),
                "log" => c.log = yes(value),
                _ => {}
            }
        }
        if c.host.is_empty() { return Err("no server in it") }
        let given = match port { "" => None, p => Some(p.parse().ok().filter(|p| *p != 0).ok_or("the port is not a number")?) };
        c.set_address(given)?;
        if c.token.is_empty() { return Err("no token in it") }
        if !c.token.bytes().all(|b| b.is_ascii_graphic()) { return Err("the token has a space or a strange character in it") }
        if !c.prefix.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') { return Err("the prefix may have a-z, 0-9 and _ only") }
        Ok(c)
    }

    /// Brings the address into the form that is kept: "https://name" or, for http at home, the name alone. It may be given as
    /// it stands in a browser. What is not said is taken from where the server is: at home http and 8123, else https and 443.
    pub fn set_address(&mut self, port: Option<u16>) -> Result<(), &'static str> {
        let text = self.host.trim().to_ascii_lowercase();
        let (scheme, rest) = match text.split_once("://") { Some((s, r)) => (s, r), None => ("", text.as_str()) };
        let rest = rest.split('/').next().unwrap_or("");
        let (host, in_text) = match rest.split_once(':') {
            Some((h, p)) => (h, Some(p.parse().ok().filter(|p| *p != 0).ok_or("the port is not a number")?)),
            None => (rest, None),
        };
        if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') { return Err("the server is not an address") }
        let home = match crate::sys::net::parse_ipv4(host) {
            Some([a, b, ..]) => a == 10 || a == 127 || (a, b) == (192, 168) || (a == 172 && b & 0xF0 == 16),
            None => !host.contains('.') || [".local", ".lan", ".home", ".internal", ".home.arpa"].iter().any(|e| host.ends_with(e)),
        };
        let tls = match scheme {
            "https" => true,
            "http" if home => false,
            "http" => return Err("over the internet only https"), // the token would be there for all to read
            "" => !home,
            _ => return Err("the server is not an address"),
        };
        self.port = port.or(in_text).unwrap_or(if tls { 443 } else { 8123 });
        self.host = if tls { format!("https://{host}") } else { host.to_string() };
        Ok(())
    }

    /// The name alone, and whether the connection is encrypted.
    pub fn server(&self) -> (&str, bool) {
        match self.host.strip_prefix("https://") { Some(h) => (h, true), None => (&self.host, false) }
    }

    pub fn to_record(&self) -> Vec<u8> {
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            self.host, self.port, self.token, self.prefix, self.enabled as u8, self.log as u8
        )
        .into_bytes()
    }
}

/// How the app itself is doing, so that a drive can be looked at from home.
#[derive(Clone, Default)]
pub struct Health { pub shown: bool, pub failed_shown: u32, pub failed_hidden: u32, pub last_failure: String, pub longest_gap_s: u32, pub running_min: u32 }

/// An entity that is sent only when it has changed, and now and then anyhow, as Home Assistant forgets it when it restarts.
#[derive(Clone)]
pub struct Item { pub entity: String, pub json: String }

pub fn items(cfg: &Config, t: &Telemetry, trip: &Report, health: &Health) -> Vec<Item> {
    let mut all = Vec::new();
    let mut add = |kind: &str, name: &str, state: String, attributes: String| all.push(Item {
        entity: format!("{kind}.{}_{name}", cfg.prefix), json: format!("{{\"state\":{state},\"attributes\":{{{attributes}}}}}"),
    });
    if let Some(km) = t.range_km {
        add("sensor", "range", format!("{km}"), "\"unit_of_measurement\":\"km\",\"device_class\":\"distance\",\"icon\":\"mdi:gas-station\",\"friendly_name\":\"Range\"".into());
    }
    if let Some(open) = t.door {
        add("binary_sensor", "driver_door", format!("\"{}\"", if open { "on" } else { "off" }), "\"device_class\":\"door\",\"friendly_name\":\"Driver's door\"".into());
    }
    // what is open; for each that there are more of than one, which: by number as in 0.9.7, and in words
    let on = |open: bool| if open { "\"on\"" } else { "\"off\"" }.to_string();
    let each = |what: &str, from: usize, some: &[Option<bool>]| -> String {
        let numbers: String = some.iter().enumerate().filter_map(|(i, open)| Some(format!("\"{what}_{}\":\"{}\",", i + from, if (*open)? { "open" } else { "shut" }))).collect();
        let names: Vec<&str> = some.iter().zip(&SEATS[from - 1..]).filter(|(open, _)| **open == Some(true)).map(|(_, name)| *name).collect();
        format!("{numbers}\"which\":\"{}\",", names.join("; "))
    };
    if let Some(open) = any_open(&t.open[1..BOOT]) {
        add("binary_sensor", "other_doors", on(open), each("door", 2, &t.open[1..BOOT]) + "\"device_class\":\"door\",\"friendly_name\":\"Other doors\"");
    }
    if let Some(open) = t.open[BOOT] {
        add("binary_sensor", "boot", on(open), "\"device_class\":\"door\",\"icon\":\"mdi:car-back\",\"friendly_name\":\"Boot\"".into());
    }
    if let Some(open) = any_open(&t.open[WINDOWS]) {
        add("binary_sensor", "windows", on(open), each("window", 1, &t.open[WINDOWS]) + "\"device_class\":\"window\",\"friendly_name\":\"Windows\"");
    }
    if let Some(open) = t.open[ROOF] {
        add("binary_sensor", "roof", on(open), "\"device_class\":\"window\",\"friendly_name\":\"Roof\"".into());
    }
    if let Some(on_now) = t.ignition {
        add("binary_sensor", "ignition", on(on_now), "\"icon\":\"mdi:key-variant\",\"friendly_name\":\"Ignition (test)\"".into());
    }
    if let Some(works) = t.climate {
        add("binary_sensor", "climate", on(works), "\"icon\":\"mdi:air-conditioner\",\"friendly_name\":\"Climate working\"".into());
    }
    // levels, 0 for off
    if let Some(n) = choices::fan(&t.choices) {
        add("sensor", "fan", format!("{n}"), "\"icon\":\"mdi:fan\",\"friendly_name\":\"Fan\"".into());
    }
    if let Some(n) = choices::seat_heat_driver(&t.choices) {
        add("sensor", "seat_heat_driver", format!("{n}"), "\"icon\":\"mdi:car-seat-heater\",\"friendly_name\":\"Seat heating, driver\"".into());
    }
    // to half a degree: it changes all the time
    if let Some(v) = t.vent_air {
        add("sensor", "vent_air", format!("{:.1}", (v * 2.0 + 100.5) as u32 as f64 / 2.0 - 50.0), "\"unit_of_measurement\":\"\\u00b0C\",\"device_class\":\"temperature\",\"icon\":\"mdi:air-conditioner\",\"friendly_name\":\"Air from the vents (test)\"".into());
    }
    for (kmh, name, what) in [(t.averages[0], "average_speed", "this trip"), (t.averages[1], "average_speed_long", "long time")] {
        if let Some(v) = kmh { add("sensor", name, format!("{v}"), format!("\"unit_of_measurement\":\"km/h\",\"icon\":\"mdi:speedometer-medium\",\"friendly_name\":\"Average speed, {what}\"")) }
    }
    if trip.moved != 0 {
        add("sensor", "trip_distance", format!("{:.1}", trip.metres / 1000.0), "\"unit_of_measurement\":\"km\",\"device_class\":\"distance\",\"icon\":\"mdi:map-marker-distance\",\"friendly_name\":\"Trip distance\"".into());
        add("sensor", "trip_time", format!("{:.0}", trip.seconds / 60.0), "\"unit_of_measurement\":\"min\",\"device_class\":\"duration\",\"icon\":\"mdi:timer-outline\",\"friendly_name\":\"Trip driving time\"".into());
    }
    if trip.parked != 0 {
        add("sensor", "last_parked", format!("\"{}\"", iso(trip.parked)), "\"device_class\":\"timestamp\",\"icon\":\"mdi:parking\",\"friendly_name\":\"Last parked\"".into());
    }
    add("sensor", "app", format!("\"{}\"", if health.shown { "on screen" } else { "hidden" }), format!(
        "\"version\":\"{}\",\"failed_on_screen\":{},\"failed_hidden\":{},\"last_failure\":\"{}\",\"longest_gap_s\":{},\"running_min\":{},\"icon\":\"mdi:car-connected\",\"friendly_name\":\"Car to HA\"",
        env!("CARGO_PKG_VERSION"), health.failed_shown, health.failed_hidden, health.last_failure, health.longest_gap_s, health.running_min));
    if let Some((oil, percent)) = t.oil.and_then(|o| Some((o, o.percent()?))) {
        add("sensor", "oil_level", format!("{percent:.1}"), format!("{},\"unit_of_measurement\":\"%\",\"icon\":\"mdi:oil-level\",\"friendly_name\":\"Oil level (test)\"", oil.json()));
    }
    // src/probe.rs: what they mean is not known for sure, so they have no unit
    let mut test = |name: &str, state: String, more: String, icon: &str, what: &str| add("sensor", name, state, format!("{more}\"icon\":\"mdi:{icon}\",\"friendly_name\":\"{what} (test)\""));
    if let Some(n) = t.unit.power { test("power_mode", format!("{n}"), String::new(), "power", "Power mode") }
    if let Some([yaw, roll, pitch]) = t.unit.movement { test("movement", format!("\"{yaw} {roll} {pitch}\""), format!("\"yaw\":{yaw},\"roll\":{roll},\"pitch\":{pitch},"), "axis-arrow", "Movement sensor") }
    if let Some(a) = &t.unit.arrival { test("arrival", a.time().map_or("\"none\"".into(), |s| format!("\"{s}\"")), a.json() + ",", "map-clock", "Arrival") }
    if let Some(n) = t.unit.mileage { test("nav_mileage", format!("{n}"), format!("\"direction\":{},\"speed\":{},", t.unit.beside[0], t.unit.beside[1]), "counter", "Mileage, from the navigation") }
    // src/signals.rs: messages of the car. The numbers as they are, but for those whose unit is likely
    if let Some(n) = signals::odometer() { test("odometer", format!("{n}"), "\"unit_of_measurement\":\"km\",\"device_class\":\"distance\",".into(), "counter", "Odometer, from the car") }
    if let Some((raw, v)) = signals::supply() { test("supply_voltage", format!("{v:.1}"), format!("\"unit_of_measurement\":\"V\",\"device_class\":\"voltage\",\"raw\":{raw},"), "car-battery", "Supply voltage of the unit") }
    if let Some((state, cause)) = signals::lock() { test("door_lock", format!("{state}"), format!("\"cause\":{cause},"), "car-door-lock", "Door lock") }
    if let Some(v) = signals::speed() { test("car_speed", format!("{v:.0}"), "\"unit_of_measurement\":\"km/h\",\"device_class\":\"speed\",".into(), "speedometer", "Speed, from the car") }
    for (n, name, icon, what) in [
        (signals::selector(), "gear_selector", "car-shift-pattern", "Gear selector"), (signals::usage(), "usage_mode", "car-key", "Usage mode"),
        (signals::passenger_seat(), "passenger_seat", "car-seat", "Passenger seat"), (signals::parking_climate(), "parking_climate", "car-clock", "Parking climate"),
        (signals::drive_mode(), "drive_mode", "car-shift-pattern", "Drive mode"), (signals::esc_sport(), "esc_sport", "car-traction-control", "ESC Sport"),
        (signals::parking_brake(), "parking_brake", "car-brake-parking", "Parking brake"), (signals::trailer(), "trailer", "truck-trailer", "Trailer"),
        (signals::windscreen_defroster(), "windscreen_defroster", "car-defrost-front", "Windscreen defroster"), (signals::clean_zone(), "clean_zone", "air-filter", "CleanZone"),
        (signals::adblue(), "adblue", "water", "AdBlue"),
    ] {
        if let Some(n) = n { test(name, format!("{n}"), String::new(), icon, what) }
    }
    if let Some(v) = voltage::value() {
        for (i, name, what) in [(0, "battery_voltage", "Voltage, first"), (1, "battery_voltage_2", "Voltage, second")] {
            if let Some(n) = v.volts(i) { test(name, format!("{n:.1}"), v.json() + ",\"unit_of_measurement\":\"V\",\"device_class\":\"voltage\",", "car-battery", what) }
        }
    }
    if let Some(low) = signals::low_fuel() {
        add("binary_sensor", "low_fuel", on(low), "\"device_class\":\"problem\",\"icon\":\"mdi:gas-station-off\",\"friendly_name\":\"Low fuel (test)\"".into());
    }
    for (n, name, icon, what) in [(signals::rear_defroster(), "rear_defroster", "car-defrost-rear", "Rear window defroster"), (signals::mirror_defroster(), "mirror_defroster", "car-side", "Mirror defroster")] {
        if let Some(n) = n { add("binary_sensor", name, on(n), format!("\"icon\":\"mdi:{icon}\",\"friendly_name\":\"{what} (test)\"")) }
    }
    // all of them as they come, for finding out; the state only tells that something is different
    for (all, name, icon, what) in [(signals::json(), "car_messages", "message-text", "Car messages"), (more::json(0), "more_settings", "tune-variant", "More settings"), (more::json(1), "equipment", "car-info", "Equipment")] {
        if all.is_empty() { continue }
        let sum = unit::checksum([all.as_bytes(), &[]]);
        add("sensor", name, format!("\"{sum:08x}\""), all + &format!(",\"icon\":\"mdi:{icon}\",\"friendly_name\":\"{what} (for finding out)\""));
    }
    if let Some(v) = &t.settings {
        // their number times 0.025 is what the car's own display showed, 2.6 to 2.7 bar. 255 is none. The entities keep their numbers, so that what Home Assistant has of them is not lost
        for (i, bar) in settings::tyres(v).into_iter().enumerate() {
            if let Some(bar) = bar { add("sensor", &format!("tyre_{}", i + 1), format!("{bar:.2}"), format!("{}\"unit_of_measurement\":\"bar\",\"device_class\":\"pressure\",\"icon\":\"mdi:car-tire-alert\",\"friendly_name\":\"Tyre, {}\"", signals::tyre_state(i).map_or(String::new(), |n| format!("\"signal_state\":{n},")), settings::WHEELS[i])) }
        }
        if let Some(set) = settings::driver_set(v) {
            // LO and HI are no numbers, so they have no unit
            let (state, unit) = match set { Set::Low => ("\"LO\"".into(), ""), Set::High => ("\"HI\"".into(), ""), Set::Degrees(d) => (format!("{d:.1}"), "\"unit_of_measurement\":\"\\u00b0C\",") };
            add("sensor", "driver_temperature", state, format!("{unit}\"icon\":\"mdi:thermometer\",\"friendly_name\":\"Set temperature, driver\""));
        }
        if let Some(l) = settings::last_km(v) {
            add("sensor", "fuel_last_km", format!("{l:.1}"), "\"unit_of_measurement\":\"L/100km\",\"icon\":\"mdi:fuel\",\"friendly_name\":\"Fuel use, last kilometre (test)\"".into());
        }
    }
    if !t.choices.is_empty() {
        let a = choices::json(&t.choices);
        let sum = unit::checksum([a.as_bytes(), &[]]);
        add("sensor", "car_settings", format!("\"{sum:08x}\""), a + ",\"icon\":\"mdi:tune-variant\",\"friendly_name\":\"Car settings (for finding out)\"");
    }
    // the bytes as they are, so that what they mean can be found out at home: do something in the car, then see which one changed
    if let Some(car) = &t.raw_car {
        let mut a = format!("\"car\":\"{}\"", hex(car));
        if let Some(e) = &t.raw_extra { a.push_str(&format!(",\"extra\":\"{}\"", hex(e))) }
        if let Some(v) = t.settings.as_ref().map(settings::json).filter(|s| !s.is_empty()) { a.push(','); a.push_str(&v) }
        let sum = unit::checksum([a.as_bytes(), &[]]);
        a.push_str(",\"icon\":\"mdi:magnify\",\"friendly_name\":\"Car values (for finding out)\"");
        add("sensor", "car_values", format!("\"{sum:08x}\""), a);
    }
    all
}

/// Publish one snapshot, only what the car told, and then what may come late: places from before, and the log. Returns the first error, so the caller can show the link state.
pub fn publish(cfg: &Config, t: &Telemetry, items: &[Item], late: &[Item]) -> Result<(), http::Error> {
    let (host, tls) = cfg.server();
    let c = &mut http::Client::new(host, cfg.port, tls, 8000);
    if let Some((lat, lon)) = t.position {
        // Any entity with latitude/longitude attributes shows on the HA map; source_type gps marks it a tracker.
        // The state cannot say more than "not_home": the app does not know where home is, and "home" at all times could
        // open a door. For arriving, use a zone trigger in Home Assistant: it goes by the coordinates.
        let body = format!(
            "{{\"state\":\"not_home\",\"attributes\":{{\"source_type\":\"gps\",\"latitude\":{lat:.6},\"longitude\":{lon:.6},\"gps_accuracy\":15,\"friendly_name\":\"Volvo\"}}}}"
        );
        post(c, cfg, &format!("device_tracker.{}_gps", cfg.prefix), &body)?;
    }
    // from the position, see src/motion.rs
    if let Some(v) = t.speed_kmh {
        sensor(c, cfg, "speed", &format!("{v:.0}"), "\"unit_of_measurement\":\"km/h\",\"icon\":\"mdi:speedometer\",\"friendly_name\":\"Speed\"")?;
    }
    if let Some(v) = t.heading_deg {
        sensor(c, cfg, "heading", &format!("{v:.0}"), "\"unit_of_measurement\":\"\\u00b0\",\"icon\":\"mdi:compass\",\"friendly_name\":\"Heading\"")?;
    }
    // only in the demo as yet: where the car keeps the gear is not known (src/telemetry.rs)
    if let Some(g) = t.gear {
        sensor(c, cfg, "gear", &format!("\"{}\"", g.label()), "\"icon\":\"mdi:car-shift-pattern\",\"friendly_name\":\"Gear\"")?;
    }
    for i in items { post(c, cfg, &i.entity, &i.json)? }
    for i in late {
        // one that Home Assistant does not like is passed over: these must not hold up the rest for ever
        match post(c, cfg, &i.entity, &i.json) { Ok(()) | Err(http::Error::Status(_)) => {} Err(e) => return Err(e) }
    }
    Ok(())
}

/// `state` and `attributes` are JSON.
fn sensor(c: &mut http::Client, cfg: &Config, name: &str, state: &str, attributes: &str) -> Result<(), http::Error> {
    post(c, cfg, &format!("sensor.{}_{name}", cfg.prefix), &format!("{{\"state\":{state},\"attributes\":{{{attributes}}}}}"))
}

fn post(c: &mut http::Client, cfg: &Config, entity: &str, json: &str) -> Result<(), http::Error> {
    match c.post_json(&format!("/api/states/{entity}"), &cfg.token, json.as_bytes())? {
        200..=299 => Ok(()),
        n => Err(http::Error::Status(n)),
    }
}

pub enum Check { Good, NotHomeAssistant, WrongToken, NotAdmin, Failed(http::Error) }

/// Whether publishing would work, without changing anything in Home Assistant: `/api/` answers to every good token, and
/// `/api/template`, as the states that `publish` sends, to an administrator's only.
pub fn check(cfg: &Config) -> Check {
    let (host, tls) = cfg.server();
    let c = &mut http::Client::new(host, cfg.port, tls, 8000);
    match c.get("/api/", &cfg.token) {
        Ok((200..=299, b)) if http::find(&b, b"API running").is_some() => {}
        Ok((200..=399 | 404 | 405, _)) => return Check::NotHomeAssistant,
        Ok((401, _)) => return Check::WrongToken,
        Ok((n, _)) => return Check::Failed(http::Error::Status(n)),
        Err(e) => return Check::Failed(e),
    }
    match c.post_json("/api/template", &cfg.token, b"{\"template\":\"ok\"}") {
        Ok(200..=299) => Check::Good,
        Ok(401) => Check::NotAdmin,
        Ok(n) => Check::Failed(http::Error::Status(n)),
        Err(e) => Check::Failed(e),
    }
}
