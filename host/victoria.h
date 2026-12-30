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

/* For src/oil.rs: the messages that the car sends to the unit's programs. listen: 1 if it does from now on. Call it once.
 * oil: how many messages of any kind have come, and the last oil level: its byte, and above that a number that is another one
 * for each; -1: none yet. Both on the GUI thread. */
int ihu_x_messages_listen(void);
int32_t ihu_x_messages_oil(uint32_t *count);

/* For src/signals.rs: which other messages to keep, by number, the lowest first, no more than 160; the list has to stay where it is.
 * signal: the first eight bytes of the last one of number `which` in that list, and how long it was; 0: none yet. */
void ihu_x_messages_want(const uint16_t *numbers, int32_t n);
int32_t ihu_x_messages_signal(int32_t which, uint8_t *bytes);

/* For src/voltage.rs. send: begins (end 0) or ends (1) measurement 0 or 1; what the library said, -1: the unit does not have it.
 * It sends nothing else, whatever it is given. answer: tenths of a volt, as ihu_x_messages_oil gives the oil; -1: none yet. */
int32_t ihu_x_voltage_send(int32_t which, int32_t end);
int32_t ihu_x_voltage_answer(int32_t which);
/* For src/rear.rs: the heating of the rear window on (1) or off (0); what the library said, -1: the unit does not have it. */
int32_t ihu_x_rear_window(int32_t on);

/* For src/probe.rs: four things that QtVictoriaIF.dll can be asked for. what: 0 the power mode, 1 word; 1 the movement sensor, 3:
 * yaw, roll, pitch; 2 the arrival, 14, as QtArbiter sends it: result (its low byte), year, month, day, hour, minute, second, hours and
 * minutes left, -, distance (a double), its unit, -; 3 the mileage, 3: direction, speed, mileage. ask: 1 if it was asked for. Once
 * for each. again: asks again for those that are told only once. answer: copies UNIT_WORDS words, and returns a number that is
 * another one for each answer; 0: none yet. The GUI thread only. */
enum { UNIT_WORDS = 14 };
int ihu_x_unit_ask(int32_t what);
void ihu_x_unit_again(void);
uint32_t ihu_x_unit_answer(int32_t what, uint32_t *words);

/* Latest GNSS fix delivered to the callback (QVICIFLocation vtable slot 1): VICTORIA_GNSS_LEN raw bytes,
 * i32 longitude @0 and i32 latitude @4 in thousandths of an arcsecond, then fields not known for sure.
 * Returns a number that is another one for every fix; 0 means "no fix yet / unavailable". */
uint32_t ihu_x_victoria_gnss(uint8_t *gnss);

#ifdef __cplusplus
}
#endif
