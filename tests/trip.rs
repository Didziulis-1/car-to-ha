// SPDX-License-Identifier: GPL-3.0-only
//! The trip and the calendar on the PC: rustc --test tests/trip.rs --extern libm=..., see handoff/wsl/test.sh or `make trip-test`.
extern crate alloc;
#[path = "../src/trip.rs"] mod trip;
use trip::{iso, utc, Report, Trip};

const T0: u32 = 1_798_440_000;

/// A drive to the east at 60 degrees north, a position each second: (seconds, km/h) after one another.
fn drive(t: &mut Trip, start_s: u32, legs: &[(u32, f64)]) -> (u32, Vec<u32>) {
    let (mut s, mut x, mut stood) = (start_s, 0.0, vec![]);
    for (n, kmh) in legs {
        for _ in 0..*n {
            s += 1;
            x += kmh / 3.6;
            if t.fix(s * 1000, T0 + s, 60.0, 25.0 + x / (111_195.0 * 0.5), Some(*kmh as f32)) { stood.push(s) }
        }
    }
    (s, stood)
}

#[test] fn a_trip() {
    let mut t = Trip::new();
    let (_, stood) = drive(&mut t, 0, &[(30, 0.0), (100, 72.0), (60, 0.0)]);
    assert!((t.report.metres - 2000.0).abs() < 40.0, "{:?}", t.report);
    assert!((t.report.seconds - 100.0).abs() < 3.0, "{:?}", t.report);
    assert_eq!((t.report.parked, stood), (T0 + 130, vec![150]));
}
#[test] fn a_red_light_and_a_short_pause_belong_to_it() {
    let mut t = Trip::new();
    let (s, stood) = drive(&mut t, 0, &[(100, 36.0), (15, 0.0), (100, 36.0), (300, 0.0), (100, 36.0), (30, 0.0)]);
    assert!((t.report.metres - 3000.0).abs() < 60.0, "{:?}", t.report);
    assert_eq!(stood.len(), 2);
    drive(&mut t, s, &[(700, 0.0), (50, 36.0)]);
    assert!((t.report.metres - 500.0).abs() < 30.0, "a new one: {:?}", t.report);
    assert_eq!(t.report.parked, T0 + s - 30);
}
#[test] fn nothing_is_lost_at_the_stops() {
    let mut t = Trip::new();
    let one: &[(u32, f64)] = &[(25, 0.0), (2, 3.0), (3, 7.0), (20, 36.0), (3, 7.0), (2, 3.0)];
    drive(&mut t, 0, &one.repeat(20));
    let whole = 20.0 * (2.0 * (2.0 * 3.0 + 3.0 * 7.0) + 20.0 * 36.0) / 3.6;
    assert!((t.report.metres - whole).abs() < 0.02 * whole, "{whole}: {:?}", t.report);
}
#[test] fn an_old_position_at_the_start() {
    let mut t = Trip::new();
    t.fix(1000, T0 + 1, 60.1, 25.0, Some(0.0));
    drive(&mut t, 1, &[(100, 36.0)]);
    assert!((t.report.metres - 1000.0).abs() < 30.0, "{:?}", t.report);
}
#[test] fn a_parked_car_wanders() {
    let mut t = Trip::new();
    for s in 1..600u32 { assert!(!t.fix(s * 1000, T0 + s, 60.0 + (s % 7) as f64 * 1e-5, 25.0, Some(3.7))); }
    assert_eq!(t.report, Report::default());
}
#[test] fn no_time_and_jumps() {
    let mut t = Trip::new();
    assert!(!t.fix(1000, 0, 60.0, 25.0, Some(50.0)));
    assert_eq!(t.report, Report::default());
    drive(&mut t, 0, &[(20, 36.0)]);
    let before = t.report.metres;
    t.fix(21_000, T0 + 21, 61.0, 25.0, Some(50.0));
    assert_eq!(t.report.metres, before);
}
#[test] fn over_a_restart() {
    let mut t = Trip::new();
    let (s, _) = drive(&mut t, 0, &[(100, 36.0)]);
    let kept = Report::from_record(t.report.to_record().as_bytes()).unwrap();
    let mut t = Trip::new();
    t.report = kept;
    drive(&mut t, s + 60, &[(100, 36.0)]);
    assert!((t.report.metres - 2000.0).abs() < 60.0, "{:?}", t.report);
    for bad in [&b""[..], b"1 2 3", b"a b c d", b"1 2 3 -4", b"\xff"] { assert!(Report::from_record(bad).is_none()) }
}
#[test] fn the_way_between() {
    let m = trip::metres_between((60.0, 25.0), (60.001, 25.0));
    assert!((m - 111.2).abs() < 0.1, "{m}");
    assert!((trip::metres_between((60.0, 25.0), (60.0, 25.002)) - 111.2).abs() < 0.1);
}
#[test] fn the_calendar() {
    assert_eq!(utc(&[26, 12, 28, 6, 40, 38]), 1_798_440_038);
    assert_eq!(iso(1_798_440_038), "2026-12-28T06:40:38+00:00");
    for bad in [[0u8, 0, 0, 0, 0, 0], [26, 13, 1, 0, 0, 0], [26, 1, 1, 24, 0, 0], [26, 1, 0, 0, 0, 0]] { assert_eq!(utc(&bad), 0) }
    assert_eq!(utc(&[26, 1]), 0);
    // every day from 2020 to 2099, one after the other
    let mut want = 18_262 * 86_400u32 + 3_723;
    for y in 20..100u8 { for m in 1..=12u8 {
        let days = match m { 2 => if y % 4 == 0 { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, _ => 31 };
        for d in 1..=days {
            assert_eq!(utc(&[y, m, d, 1, 2, 3]), want);
            assert_eq!(iso(want), format!("20{y:02}-{m:02}-{d:02}T01:02:03+00:00"));
            want += 86_400;
        }
    } }
}
