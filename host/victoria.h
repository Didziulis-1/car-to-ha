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

/* For src/more.rs, which looks for what else the library has. The GUI thread only.
 * file: reads the library's own file, returns its size, or -1. With n = 0 only the size.
 * object: a class's one object, initialized; 0 if it cannot be had. function: 0 if there is no such name.
 * struct: calls a method that returns a struct; how many bytes it wrote, at most n of them into out.
 * number: calls a method that returns what fits a register. */
int ihu_x_victoria_file(uint8_t *bytes, uint32_t n);
/* The unit's files, never loaded: src/find.rs says what these give. */
int ihu_x_file(const uint16_t *path, uint32_t *attributes, uint32_t from, uint8_t *bytes, uint32_t n);
int ihu_x_list(const uint16_t *pattern, void (*tell)(void *, const uint16_t *, uint32_t), void *to);
int ihu_x_victoria_folder(uint16_t *path, uint32_t n);
void *ihu_x_victoria_object(const uint16_t *get_instance, const uint16_t *initialize);
void *ihu_x_victoria_function(const uint16_t *name);
int ihu_x_victoria_struct(void *object, void *function, uint8_t *out, uint32_t n);
uint32_t ihu_x_victoria_number(void *object, void *function);

/* For src/settings.rs: another library of the unit. open: 1 if it can be read. read: SETTINGS_LEN numbers, SETTINGS_NONE for
 * those this unit does not have. The GUI thread only. */
enum { SETTINGS_LEN = 11, SETTINGS_NONE = -2147483647 - 1 };
int ihu_x_settings_open(void);
/* One page (4096 bytes) of the program's own memory, counted from where that library's code is. 1 or 2: read, in one of two
 * ways; 0: there is nothing to read; -1: the library is not loaded. From any thread. */
int ihu_x_settings_page(int32_t page, uint8_t *bytes);
void ihu_x_settings_read(int32_t *out);
/* For src/choices.rs: a function of that library, 0 if it has none of that name; and what n of them give for one object. Only for
 * those that take nothing and return what fits a register. Those that are 0 are passed over. */
void *ihu_x_settings_function(const char *name);
void ihu_x_settings_ask(void *const *functions, int32_t n, uint32_t *out);
/* For src/trial.rs: calls a Set function of APS_UserDataEditor, that takes one byte or short. 1: it was called. */
int ihu_x_settings_set(void *function, int32_t value);

/* Latest GNSS fix delivered to the callback (QVICIFLocation vtable slot 1): VICTORIA_GNSS_LEN raw bytes,
 * i32 longitude @0 and i32 latitude @4 in thousandths of an arcsecond, then fields not known for sure.
 * Returns a number that is another one for every fix; 0 means "no fix yet / unavailable". */
uint32_t ihu_x_victoria_gnss(uint8_t *gnss);

#ifdef __cplusplus
}
#endif
