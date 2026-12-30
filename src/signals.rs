// SPDX-License-Identifier: GPL-3.0-only
//! The messages that the car sends to the unit's programs, as far as their numbers are known. src/oil.rs listens; this keeps the last
//! of each. Nothing is asked for and nothing is sent. The names are those that VehicleFunction.exe of a 3.0 has for them, but for a
//! few, from Enzo-Amorim's list of a 3.2's messages (sensus-apps, MIT): 1290, 5383 to 5389, 538A, 538C,
//! 538D, 5481, 8585, 9D8B, A395 to A397, A486 to A494, A88E, A899, A89A, A982, AC80 to AC87, AD94, AD95, AE80, B097, B389, B38E, B680,
//! B681, C380. Of those with a side, such as AC81, only the last that came is here, for whichever side it was.
//! DLNA.exe of a 3.0 reads A982, AD94 and AD95 in the same way, and A28B, whose meaning is not known.
//! What most of the bytes mean is not known, so they are handed on as they come. The message with the VIN is not among them.

use alloc::{format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::telemetry::{now, source, Source};

extern "C" {
    fn ihu_x_messages_want(numbers: *const u16, n: i32);
    fn ihu_x_messages_signal(which: i32, bytes: *mut u8) -> i32;
}

/// By number, as host/victoria.cpp looks them up by halves.
const ALL: [(u16, &str); 149] = [
    (0x1290, "average_speed"), (0x5383, "gear_selector"), (0x5386, "doors"), (0x5387, "mirrors"), (0x5388, "park_assist_active"), (0x5389, "trailer"),
    (0x538A, "gear_direction"), (0x538C, "cross_traffic_alert_on"), (0x538D, "cross_traffic_side"), (0x5481, "parking_sensors_active"),
    (0x5495, "cross_traffic_alert_status"), (0x8585, "car_state"), (0x9D8B, "low_battery_12v"), (0xA28B, "unknown_a28b"), (0xA395, "windows"),
    (0xA396, "roof"), (0xA397, "air_quality"), (0xA485, "third_row_seat_fold"), (0xA486, "seat_position"), (0xA489, "driver_seat_menu"),
    (0xA48A, "passenger_seat_menu"), (0xA48B, "passenger_seat_from_driver_side"), (0xA48C, "driver_massage_menu"), (0xA48D, "passenger_massage_menu"),
    (0xA48E, "driver_massage_again"), (0xA48F, "passenger_massage_again"), (0xA493, "driver_seat_switch"), (0xA494, "passenger_seat_switch"),
    (0xA880, "windscreen_defroster"), (0xA885, "rear_defroster_button"), (0xA886, "rear_window_defroster"), (0xA887, "front_defroster_button"),
    (0xA88B, "mirror_defroster"), (0xA88E, "climate_automatic"), (0xA88F, "climate_timers"), (0xA890, "parking_climate_warning"),
    (0xA891, "parking_climate_active"), (0xA892, "acc_cancel_warning"), (0xA893, "acc_brake_capacity_warning"),
    (0xA894, "climate_after_driving_available"), (0xA895, "passenger_seat_occupancy"), (0xA896, "clean_zone"), (0xA897, "pre_cleaning_active"),
    (0xA898, "pre_cleaning_notification"), (0xA899, "climate_air"), (0xA89A, "clean_zone_level"), (0xA980, "passive_arming_deactivation_reset"),
    (0xA981, "car_mode_change"), (0xA982, "usage_mode"), (0xA983, "manual_trailer_lamp_activation"), (0xA984, "esc_sport_state_change"),
    (0xA985, "vehicle_speed"), (0xA987, "acc_active_signal"), (0xA988, "acc_brake_release_warning"), (0xA989, "acc_and_tja_hands_off_warning"),
    (0xA99A, "tja_drive_steer_warning"), (0xA99B, "lane_keeping_aid_status"), (0xA99C, "lane_departure_warning_status"),
    (0xA99D, "lateral_movement_warning"), (0xA99E, "steer_warning"), (0xA99F, "distance_alert_status"), (0xAC80, "rear_temperature"),
    (0xAC81, "rear_seat_heat"), (0xAC82, "rear_fan"), (0xAC83, "rear_temperature_may_change"), (0xAC84, "rear_seat_heat_may_change"),
    (0xAC85, "rear_fan_may_change"), (0xAC86, "second_row_seat_heat_possible"), (0xAC87, "rear_seat_ventilation"),
    (0xAD80, "drive_mode_rotary_button_press"), (0xAD81, "drive_mode_rotary_button_position"), (0xAD82, "drive_mode_rotary_button_direction"),
    (0xAD83, "drive_mode_awd_for_phev"), (0xAD84, "drive_mode_save_for_later_for_phev"), (0xAD85, "drive_mode_pure_for_phev"),
    (0xAD86, "drive_mode_power_for_phev"), (0xAD87, "curve_speed_warning_audible_feedback"), (0xAD88, "curve_speed_warning_status"),
    (0xAD89, "driver_impairment_monitor_audible_feedback"), (0xAD8A, "driver_impairment_monitor_indication"),
    (0xAD8B, "road_friction_audible_feedback"), (0xAD8C, "road_friction_indication"), (0xAD8D, "private_locking_reminder"),
    (0xAD8E, "private_locking_reset"), (0xAD8F, "vehicle_motion"), (0xAD90, "drive_mode_button_press"), (0xAD91, "passanger_airbag_switch"),
    (0xAD92, "turn_indicator"), (0xAD93, "vehicle_door_locked"), (0xAD94, "total_distance"), (0xAD95, "main_ecu_voltage_supply"),
    (0xAD96, "day_or_night"), (0xAD97, "symbol_illumination_level"), (0xAD98, "display_illumination_transition"), (0xAD99, "power_level"),
    (0xAD9A, "wiper_stack_wiper_position"), (0xAD9B, "memory_switch_confirmation"), (0xAD9C, "tsi_speed_limit_warning"),
    (0xAD9D, "tsi_no_entry_warning"), (0xAE80, "parking_brake"), (0xAE84, "notification_number"), (0xAE85, "tpms_calibration_progress"),
    (0xAE86, "tire_pressure_front_left"), (0xAE87, "tire_pressure_front_right"), (0xAE88, "tire_pressure_rear_left"),
    (0xAE89, "tire_pressure_rear_right"), (0xAE92, "drive_mode_xc_propulsion"), (0xAE93, "driver_performance_level_signal"),
    (0xAE95, "engine_start_stop_inhibition"), (0xAE96, "manual_trailer_lamp_availability"), (0xAE97, "trailer_direction_indication"),
    (0xAE99, "fuel_level_indication"), (0xAE9A, "fuel_level_warning"), (0xAE9B, "third_row_right_seat_belt"), (0xAE9C, "third_row_left_seat_belt"),
    (0xAE9E, "power_flow_indication"), (0xAF80, "engine_raw_fuel_consumption"), (0xAF81, "engine_filtered_fuel_consumption"),
    (0xAF82, "fuel_heater_fuel_consumption"), (0xAF83, "fuel_heater_fuel_consumption_durgcyc"), (0xAF84, "distance_travelled"),
    (0xAF85, "energy_consumption"), (0xAF86, "energy_regeneration"), (0xAF87, "new_trip_condition"), (0xAF88, "front_axel_warning"),
    (0xAF89, "rear_axel_warning"), (0xAF8A, "tire_pressure_data"), (0xB082, "pane_error_state_signal_lcma_on"),
    (0xB086, "traffic_sign_information_signal"), (0xB087, "curve_speed_adapt_signal"), (0xB088, "speedlimit_adapt_signal"),
    (0xB089, "cruise_control_signal_status"), (0xB08A, "adjust_speed_limit_signal_status"), (0xB08B, "trailer_lamp_check_status"),
    (0xB08C, "i_tpms_calibration_warning_status"), (0xB08D, "i_tpms_calibration_status"), (0xB08E, "i_tpms_system_status"),
    (0xB090, "propulsion_block_for_charge_signal"), (0xB091, "propulsion_block_for_hold_signal"), (0xB092, "hv_battery_usage_mode_active_signal"),
    (0xB094, "scr_indication_status"), (0xB095, "scr_max_filling_volume"), (0xB096, "scr_tank_volume"), (0xB097, "range_forecast_sharing"),
    (0xB389, "speed_for_the_screen"), (0xB38E, "distance_to_empty"), (0xB680, "head_up_display"), (0xB681, "head_up_display_on"),
    (0xC380, "wireless_charger"),
];
static NUMBERS: [u16; ALL.len()] = {
    let mut n = [0; ALL.len()];
    let mut i = 0;
    while i < ALL.len() { n[i] = ALL[i].0; i += 1 }
    n
};
const LOOK_MS: u32 = 1000;
/// All of them together are a few kilobytes, and one or the other always changes.
const TELL_MS: u32 = 60_000;
/// Some change all the time: of each only so many changes go to the log.
const MOST_LINES: u8 = 40;
/// But of the climate, the seats, the parking brake, the trailer and the drive mode so many: they change when somebody changes them, and which
/// button changes which is to be found out.
const MOST_BY_HAND: u8 = 200;
const fn by_hand(number: u16) -> bool { matches!(number, 0x5389 | 0xA485..=0xA494 | 0xA880..=0xA898 | 0xA984 | 0xAD80..=0xAD86 | 0xAC80..=0xAC87 | 0xAD90 | 0xAE80 | 0xAE92) && !matches!(number, 0xA892 | 0xA893 | 0xA895) }

/// The first eight bytes, and how many there were.
#[derive(Clone, Copy, PartialEq, Default)]
struct Bytes { len: i32, b: [u8; 8] }
impl Bytes {
    fn some(&self) -> &[u8] { &self.b[..self.len.clamp(0, 8) as usize] }
    fn hex(&self) -> String { crate::telemetry::hex(self.some()) }
}
struct State { wanted: bool, looked: u32, last: Vec<Bytes>, lines: [u8; ALL.len()], told: u32, json: String, news: bool }
struct Shared(RefCell<State>);
unsafe impl Sync for Shared {} // the GUI thread only
static STATE: Shared = Shared(RefCell::new(State { wanted: false, looked: 0, last: Vec::new(), lines: [0; ALL.len()], told: 0, json: String::new(), news: false }));

fn get(number: u16) -> Option<Bytes> {
    let i = NUMBERS.binary_search(&number).ok()?;
    STATE.0.borrow().last.get(i).copied().filter(|b| b.len > 0)
}
fn byte(number: u16) -> Option<u8> { get(number).map(|b| b.b[0]) }

/// In km. On a 3.2 it is three bytes, the lowest first; whether they are whole kilometres was a guess there.
pub fn odometer() -> Option<u32> {
    let b = get(0xAD94).filter(|b| b.len == 3)?.b;
    Some(b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16).filter(|n| (1..2_000_000).contains(n))
}
/// The 12 volt supply of the unit, as it comes and in volts: DLNA.exe of a 3.0 takes it times 10 / 25, which
/// fits tenths turned into quarters of a volt, but that is not proven, so only what a car's battery may have.
pub fn supply() -> Option<(u8, f64)> { byte(0xAD95).filter(|n| (80..=170).contains(n)).map(|n| (n, n as f64 / 10.0)) }
/// These as they come, with what VehicleFunction.exe and DLNA.exe of a 3.0 take for good. Of the selector on a 3.2 1 was D, 2 was R,
/// and 0 and 3 P or N.
pub fn selector() -> Option<u8> { byte(0x5383) }
pub fn usage() -> Option<u8> { upto(0xA982, 4) }
pub fn passenger_seat() -> Option<u8> { upto(0xA895, 3) }
pub fn parking_climate() -> Option<u8> { upto(0xA891, 1) }
/// Likely the drive mode that is chosen, 0 to 7; which number is which mode is not known.
pub fn drive_mode() -> Option<u8> { upto(0xAE92, 7) }
pub fn esc_sport() -> Option<u8> { upto(0xA984, 4) }
/// On a 3.2 likely the parking brake: 0, or 1 to 3.
pub fn parking_brake() -> Option<u8> { upto(0xAE80, 3) }
pub fn trailer() -> Option<u8> { byte(0x5389) }
/// 0 to 2; what 1 and 2 are is not known.
pub fn windscreen_defroster() -> Option<u8> { upto(0xA880, 2) }
pub fn clean_zone() -> Option<u8> { upto(0xA896, 2) }
/// As it came: 0 off, 1 on, and up to 5.
pub fn rear_answer() -> Option<u8> { byte(0xA886) }
pub fn rear_defroster() -> Option<bool> { upto(0xA886, 1).map(|n| n == 1) }
pub fn mirror_defroster() -> Option<bool> { upto(0xA88B, 1).map(|n| n == 1) }
/// Only a diesel has any: 255 is none.
pub fn adblue() -> Option<u8> { upto(0xB096, 31) }
fn upto(number: u16, most: u8) -> Option<u8> { byte(number).filter(|n| *n <= most) }
/// The state, 0 to 3, of which 3 is perhaps locked, and what has likely caused it, 0 to 8.
pub fn lock() -> Option<(u8, u8)> { get(0xAD93).filter(|b| b.len >= 2 && b.b[0] <= 3).map(|b| (b.b[0], b.b[1])) }
/// The warning that there is little fuel. How much there is does not come.
pub fn low_fuel() -> Option<bool> { upto(0xAE9A, 1).map(|n| n == 1) }
/// The car's own speed in km/h. The program takes no more than 125 for good, so what it makes of it is likely metres per second.
pub fn speed() -> Option<f64> {
    let b = get(0xA985).filter(|b| b.len >= 2)?.b;
    Some((b[0] as f64 * 256.0 + b[1] as f64) * 0.00391).filter(|v| *v <= 125.0).map(|v| v * 3.6)
}
/// Of the tyre `i` as in `settings::tyres`: with 3 the unit does not take the pressure that comes with it.
pub fn tyre_state(i: usize) -> Option<u8> { get(0xAE86 + i as u16).filter(|b| b.len >= 2 && b.b[1] <= 3).map(|b| b.b[1]) }

/// Once after the doors were locked or unlocked, the gear is another one, or one of those that are changed by hand (`by_hand`).
pub fn news() -> bool { core::mem::take(&mut STATE.0.borrow_mut().news) }

/// All that came, as it was a minute ago at most: "name":value, with a comma between them, one byte as a number and more of them in
/// hexadecimal. Empty: none came.
pub fn json() -> String { STATE.0.borrow().json.clone() }
fn all(last: &[Bytes]) -> String {
    let all: Vec<String> = last.iter().zip(&ALL).filter(|(b, _)| b.len > 0)
        .map(|(b, a)| if b.len == 1 { format!("\"{}\":{}", a.1, b.b[0]) } else { format!("\"{}\":\"{}\"", a.1, b.hex()) }).collect();
    all.join(",")
}

/// Call on every beat, before `oil::beat`, which begins to listen.
pub fn beat(log: &dyn Fn(&str)) {
    if source() != Source::Car { return }
    let (s, t) = (&mut *STATE.0.borrow_mut(), now());
    if !s.wanted {
        s.wanted = true;
        s.last = alloc::vec![Bytes::default(); ALL.len()];
        unsafe { ihu_x_messages_want(NUMBERS.as_ptr(), NUMBERS.len() as i32) }
    }
    if t.wrapping_sub(s.looked) < LOOK_MS { return }
    s.looked = t;
    for (i, (number, name)) in ALL.iter().enumerate() {
        let mut new = Bytes::default();
        new.len = unsafe { ihu_x_messages_signal(i as i32, new.b.as_mut_ptr()) };
        if new.len <= 0 || new == s.last[i] { continue }
        let most = if by_hand(*number) { MOST_BY_HAND } else { MOST_LINES };
        if s.lines[i] < most { s.lines[i] += 1; log(&format!("[msg] {number:04X} {name}: {} ({} bytes)", new.hex(), new.len)) }
        s.last[i] = new;
        s.news |= matches!(*number, 0xAD93 | 0x5383) || by_hand(*number);
    }
    if s.told == 0 || t.wrapping_sub(s.told) >= TELL_MS {
        s.json = all(&s.last);
        if !s.json.is_empty() { s.told = t.max(1) }
    }
}
