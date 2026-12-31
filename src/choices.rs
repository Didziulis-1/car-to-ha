// SPDX-License-Identifier: GPL-3.0-only
//! More of what the driver has set, from the same library as src/settings.rs: only its Get functions, as numbers. What most of them
//! mean is not known yet. They are what is stored, which need not be what the car does at the moment: see `fan` for two that are.
//!
//! They were never asked for before 0.9.9. So they come after src/settings.rs has gone well, and have a count of their own of the
//! starts that went wrong: should one of them end the app, the tyres and the set temperature are not lost with them.

use alloc::{format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::{settings, telemetry::now, unit};

extern "C" {
    fn ihu_x_settings_function(name: *const u8) -> *mut core::ffi::c_void;
    fn ihu_x_settings_ask(functions: *const *mut core::ffi::c_void, n: i32, out: *mut u32);
}

/// Its name in Home Assistant, on the screen, and in the library. All give a byte, but for `speed_limit`.
struct Choice { key: &'static str, name: &'static str, get: &'static str }
const fn c(key: &'static str, name: &'static str, get: &'static str) -> Choice { Choice { key, name, get } }
const ALL: [Choice; 40] = [
    c("fan_level", "Fan", "FanLevelFrontSetting"),
    c("air_conditioning", "Air conditioning", "AirconditionerSetting"),
    c("auto_climate", "Automatic climate", "AutoclimateSetting"),
    c("air_windscreen", "Air to the windscreen", "AirDistDefrostSetting"),
    c("air_vents", "Air to the vents", "AirDistVentSetting"),
    c("air_floor", "Air to the floor", "AirDistFloorSetting"),
    c("recirculation", "Recirculation", "ManualRecircSetting"),
    c("recirculation_timer", "Recirculation timer", "RecircTimerSetting"),
    c("air_quality_sensor", "Air quality sensor", "AirQualitySensorSetting"),
    c("temperature_sync", "Same temperature for all", "TempSyncSetting"),
    c("third_row_climate", "Third row climate", "ThirdRowClimateStatus"),
    c("additional_heater", "Additional heater", "AdditionalHeaterSettings"),
    c("heater_auto_start", "Heater, starts itself", "HeaterAutoStartSetting"),
    c("seat_heat_driver", "Seat heating, driver", "SeatHeatDriverSetting"),
    c("seat_vent_driver", "Seat ventilation, driver", "SeatVentDriver"),
    c("seat_heat_auto_driver", "Driver's seat, starts itself", "SeatHeatAutoStartDriver"),
    c("seat_heat_auto_passenger", "Passenger's, starts itself", "SeatHeatAutoStartPassenger"),
    c("wheel_heat", "Steering wheel heating", "SteeringWheelHeat"),
    c("wheel_heat_auto", "Wheel, starts itself", "SteeringWheelHeatAutostart"),
    c("defrost_front_auto", "Front defroster, itself", "AutoFrontDefrosterSetting"),
    c("defrost_rear_auto", "Rear defroster, itself", "AutoRearDefrosterSetting"),
    c("profile", "Driver profile", "ProfileKeyID"),
    c("start_stop", "Start/Stop", "EngineStartStopSettings"),
    c("lock_when_driving", "Lock when driving off", "SpeedLockingSetting"),
    c("keyless_unlocking", "Keyless unlocking", "KeylessUnlockingSetting"),
    c("remote_unlocking", "Remote unlocking", "RemoteUnlockingSetting"),
    c("speed_alert", "Speed alert", "SpeedAlertSettings"),
    c("speed_alert_offset", "Speed alert, offset", "SpeedAlertOffset"),
    c("speed_limit", "Speed limit", "SpeedLimit"),
    c("ambient_light", "Ambient light", "AmbiencelightIntensitySetting"),
    c("ambient_light_colour", "Ambient light, colour", "AmbienceLightLevelTemperatureSetting"),
    c("mood_light", "Mood light", "MoodLightIntensitySetting"),
    c("mood_light_colour", "Mood light, colour", "MoodlightColorTemperature"),
    c("daytime_lights", "Daytime lights", "DaytimeRunningLightSetting"),
    c("approach_light", "Approach light", "ApproachLightSetting"),
    c("home_safe_light", "Home safe light", "HomeSafeLightSetting"),
    c("steering", "Steering", "SteeringMode"),
    c("suspension", "Suspension", "SuspensionControlSetting"),
    c("powertrain", "Powertrain", "PowertrainSettings"),
    c("brakes", "Brakes", "BrakeSettings"),
];
const SHORT: usize = 28;                // speed_limit gives 16 bits
const TRIES: &str = "choice-tries.txt";
const WELL_MS: u32 = 8000;
const EVERY_MS: u32 = 2000;

/// The place in `ALL`, and the number. Only what this unit has.
pub type Values = Vec<(usize, i32)>;
struct State { stage: u8, began: u32, looked: u32, functions: Vec<*mut core::ffi::c_void>, values: Values, lines: u32, news: bool }
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(RefCell::new(State { stage: 0, began: 0, looked: 0, functions: Vec::new(), values: Vec::new(), lines: 0, news: false }));

/// The library answers these too, and has for a while.
pub fn well() -> bool { STATE.0.borrow().stage == 2 }
pub fn values() -> Values { STATE.0.borrow().values.clone() }
/// These two were tried in a car: they are what is set at the moment, 0 for off, up to 6 and 3. The fan's is 0 too while the climate or the ignition is off.
pub fn fan(v: &Values) -> Option<i32> { get(v, "fan_level") }
pub fn seat_heat_driver(v: &Values) -> Option<i32> { get(v, "seat_heat_driver") }
/// 255 is none, as in src/settings.rs.
pub fn get(v: &Values, key: &str) -> Option<i32> { v.iter().find(|(i, n)| ALL[*i].key == key && *n != 255).map(|(_, n)| *n) }
/// Once after one of them has changed: worth telling soon.
pub fn news() -> bool { core::mem::take(&mut STATE.0.borrow_mut().news) }
pub fn lines(v: &Values) -> impl Iterator<Item = (&'static str, i32)> + '_ { v.iter().map(|(i, n)| (ALL[*i].name, *n)) }

/// "name":number, with a comma between them
pub fn json(v: &Values) -> String {
    let mut s = String::new();
    for (i, n) in v {
        if !s.is_empty() { s.push(',') }
        s.push_str(&format!("\"{}\":{n}", ALL[*i].key));
    }
    s
}

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    let (s, t) = (&mut *STATE.0.borrow_mut(), now());
    match s.stage {
        0 if settings::well() => {
            let version = env!("CARGO_PKG_VERSION");
            let tries = [2, 1].into_iter().find(|n| unit::read(TRIES).is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
            s.stage = 3;
            if tries == 2 { return log("[choice] left out: it did not go well twice") }
            unit::write(TRIES, format!("{version} {}", tries + 1).as_bytes());
            log("[choice] asks what the driver has set"); // the last line, should it end the app
            s.functions = ALL.iter().enumerate().map(|(i, c)| {
                let name = format!("?Get{}@APS_UserDataSetting@@QAA{}XZ\0", c.get, if i == SHORT { 'F' } else { 'E' });
                unsafe { ihu_x_settings_function(name.as_ptr()) }
            }).collect();
            if s.functions.iter().any(|f| !f.is_null()) { (s.stage, s.began, s.looked) = (1, t, t.wrapping_sub(EVERY_MS)) }
        }
        1 if !s.values.is_empty() && t.wrapping_sub(s.began) >= WELL_MS => {
            unit::write(TRIES, b"well");
            log("[choice] goes well");
            s.stage = 2;
        }
        _ => {}
    }
    if (1..=2).contains(&s.stage) && t.wrapping_sub(s.looked) >= EVERY_MS {
        s.looked = t;
        let mut out = [0u32; ALL.len()];
        unsafe { ihu_x_settings_ask(s.functions.as_ptr(), ALL.len() as i32, out.as_mut_ptr()) }
        // what comes above the byte, or the 16 bits, is rubbish
        let new: Values = (0..ALL.len()).filter(|i| !s.functions[*i].is_null()).map(|i| (i, if i == SHORT { out[i] as i16 as i32 } else { (out[i] & 0xFF) as i32 })).collect();
        if new == s.values { return }
        if s.lines < 1000 {
            s.lines += 1;
            if s.values.is_empty() { log(&format!("[choice] {}", json(&new))) } else {
                let changed: Vec<String> = s.values.iter().zip(&new).filter(|(a, b)| a != b).map(|(a, b)| format!("{} {} -> {}", ALL[a.0].key, a.1, b.1)).collect();
                log(&format!("[choice] changed: {}", changed.join(", ")));
            }
            s.news = true; // not for ever, should one of them never be still
        }
        s.values = new;
    }
}
