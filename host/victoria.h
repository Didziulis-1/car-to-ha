/* SPDX-License-Identifier: MIT
 *
 * victoria.h - the thin C boundary between the Rust port and Volvo's QtVictoriaIF.dll,
 * the IHU's vehicle-interface library. The struct layouts and the GNSS callback ABI here
 * were reverse-engineered from QtVictoriaIF.dll; see docs/victoria-telemetry.md.
 *
 * Only this layer is C++ (it links the C++ DLL and drives its callback vtables). Everything
 * above it - decoding, scaling, units, the HTTP/HA client, the UI - lives in the Rust port,
 * which calls the ihu_x_victoria_* functions below. Off-unit (PC simulator) these report
 * "no data" so the Rust simulator source takes over.
 */
#pragma once
#include <stdint.h>

/* ---- reverse-engineered on-the-wire struct sizes (bytes) ---- */
enum {
    VICTORIA_CARSIGNAL_INFO_LEN = 40,  /* QVICIF_CarSignal_Info      (sharedRegion+0x2f0) */
    VICTORIA_CARSIGNAL_EXT_LEN  = 14,  /* QVICIF_CarSignal_Info_Extension (region+0x318)  */
    VICTORIA_GNSS_LEN           = 24,  /* QVICIF_GNSS_Info, passed to the callback by value */
};

#ifdef __cplusplus
extern "C" {
#endif

/* Create/Initialize the CarSignal and Location singletons and register the GNSS callback. Logs what the unit has.
 * Returns 1 if the car gives anything at all, 0 if not: the library is missing, or nothing in it answers. */
int ihu_x_victoria_init(void);

/* Poll the synchronous CarSignal shared-memory snapshot: VICTORIA_CARSIGNAL_INFO_LEN raw bytes.
 * Returns 1 if a reading was copied, 0 if there is none or this unit's struct has another size than a 3.2's.
 * Raw bytes only; the Rust side (src/telemetry.rs) decodes fields and units. The GUI thread only. */
int ihu_x_victoria_car_signal(uint8_t *info);

/* The same for GetInfoExtension: VICTORIA_CARSIGNAL_EXT_LEN raw bytes, for the log. */
int ihu_x_victoria_car_extra(uint8_t *extra);

/* How many satellites came with the latest position. */
int ihu_x_victoria_satellites(void);

/* For src/settings.rs: another library of the unit. open: 1 if it can be read. read: SETTINGS_LEN numbers, SETTINGS_NONE for
 * those this unit does not have. The GUI thread only. */
enum { SETTINGS_LEN = 11, SETTINGS_NONE = -2147483647 - 1 };
int ihu_x_settings_open(void);
void ihu_x_settings_read(int32_t *out);
/* For src/choices.rs: a function of that library, 0 if it has none of that name; and what n of them give for one object. Only for
 * those that take nothing and return what fits a register. Those that are 0 are passed over. */
void *ihu_x_settings_function(const char *name);
void *ihu_x_settings_find(const char *name);             /* for src/more.rs: the same, not logged */
void ihu_x_settings_ask(void *const *functions, int32_t n, uint32_t *out);
/* For src/more.rs: as ihu_x_settings_ask, of the car's equipment. 0: this unit does not have it. */
int ihu_x_system_ask(void *const *functions, int32_t n, uint32_t *out);

/* For src/oil.rs and src/service.rs: two numbers each out of the memory of the unit's own VehicleFunction.exe and Telematics.exe, which
 * are only looked at. ready: 1 if this unit has what that needs; call it on the GUI thread, before the others. The other two say what
 * came of it, and the numbers hold only with VEHICLE_READ. oil: per cent, -1: none came yet. low_fuel: 1 or 0. days and distance until
 * the service, 0 before they came. error: the system's; with VEHICLE_ANOTHER the place that differs; with VEHICLE_ASTRAY where a step
 * should have led. On any thread, but each on one at a time. */
enum { VEHICLE_READ = 1, VEHICLE_NOT_YET = 0, VEHICLE_NOT_THERE = -1, VEHICLE_REFUSED = -2, VEHICLE_ANOTHER = -3, VEHICLE_FAILED = -4, VEHICLE_ASTRAY = -5 };
int ihu_x_vehicle_ready(void);
int32_t ihu_x_vehicle_read(int32_t *oil, int32_t *low_fuel, uint32_t *error);
int32_t ihu_x_service_read(int32_t *days, int32_t *distance, uint32_t *error);

/* For src/list.rs: the word at `place` after these steps, with the same answers. */
int32_t ihu_x_list_read(const char *name, const uint32_t (*known)[2], int32_t n_known, const uint32_t (*steps)[2], int32_t n_steps, uint32_t place, uint32_t *word, uint32_t *error);

/* For src/controls.rs: one of the things in `control` of victoria.cpp, set to this. What the library said, 0 if it went; -1: the
 * unit does not have it; -2: not something that may be sent. 10 is not on and off: 0 ends the greatest defrosting, 1 makes the air's
 * direction automatic. The GUI thread only. */
int32_t ihu_x_control(int32_t which, int32_t value);

/* For src/probe.rs: four things that QtVictoriaIF.dll can be asked for. what: 0 the power mode, 1 word; 1 the movement sensor, 3:
 * yaw, roll, pitch; 2 the arrival, 14, as QtArbiter sends it: result (its low byte), year, month, day, hour, minute, second, hours and
 * minutes left, -, distance (a double), its unit, -; 3 the mileage, 3: direction, speed, mileage. ask: 1 if it was asked for. Once
 * for each. again: asks again for those that are told only once. answer: copies UNIT_WORDS words, and returns a number that is
 * another one for each answer; 0: none yet. The GUI thread only. */
enum { UNIT_WORDS = 14 };
int ihu_x_unit_ask(int32_t what);
void ihu_x_unit_again(void);
uint32_t ihu_x_unit_answer(int32_t what, uint32_t *words);

/* The speed of ihu_x_unit_ask(3) once more: 0, and about a second later 1. 1: done; -1: that was not asked for before. The GUI thread only. */
int32_t ihu_x_speed_again(int32_t on);

/* For src/say.rs, on the GUI thread only. Each makes what it needs at its first use. 1: the library took it; 0: it refused; -1: this unit
 * does not have it.
 * sound: 1 to 11, -2 for anything else. now_playing: UTF-8 with a final 0, at most 63 bytes, "" for none.
 * speech: start, wait for `started`, read, wait for `read`, end. start: -3 if the unit has no speech in its language. language: the one
 * that start took, -1 before. read: UTF-8, `length` bytes without a final 0, at most 1023. state: what the library said since the last
 * start, -1: nothing yet. started: 0 it goes, 1 it does not, or no longer: also after the end, or if something else takes the sound.
 * read: 0, 1 or 2, when the voice has finished. 2 is anything unknown, and what comes if it never said so. */
int32_t ihu_x_sound(int32_t type);
int32_t ihu_x_now_playing(const char *text);
int32_t ihu_x_speech_start(void);
int32_t ihu_x_speech_language(void);
int32_t ihu_x_speech_read(const char *text, int32_t length);
int32_t ihu_x_speech_end(void);
int32_t ihu_x_speech_state(int32_t *started, int32_t *read);

/* Latest GNSS fix delivered to the callback (QVICIFLocation vtable slot 1): VICTORIA_GNSS_LEN raw bytes,
 * i32 longitude @0 and i32 latitude @4 in thousandths of an arcsecond, then fields not known for sure.
 * Returns a number that is another one for every fix; 0 means "no fix yet / unavailable". */
uint32_t ihu_x_victoria_gnss(uint8_t *gnss);

#ifdef __cplusplus
}
#endif
