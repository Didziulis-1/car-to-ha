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

/* Create/Initialize the CarSignal and Location singletons and register the GNSS callback.
 * Returns 1 on the unit (Victoria present), 0 off-unit or if initialization fails.
 * Safe to call more than once; only the first call does work. */
int ihu_x_victoria_init(void);

/* Poll the synchronous CarSignal shared-memory snapshot.
 *   info  -> VICTORIA_CARSIGNAL_INFO_LEN raw bytes (QVICIF_CarSignal_Info)
 *   ext   -> VICTORIA_CARSIGNAL_EXT_LEN  raw bytes (QVICIF_CarSignal_Info_Extension), may be 0
 * Returns 1 if a reading was copied, 0 if Victoria is unavailable. Raw bytes only; the Rust
 * side (src/telemetry.rs) decodes fields and units. */
int ihu_x_victoria_car_signal(uint8_t *info, uint8_t *ext);

/* Latest GNSS fix delivered to the callback (QVICIFLocation vtable slot 1).
 *   gnss  -> VICTORIA_GNSS_LEN raw bytes (QVICIF_GNSS_Info: u32 lat@0, u32 lon@4, then u16/u8 fields)
 * Returns a monotonically increasing sequence number (the host bumps it on each new fix) so the
 * Rust side can tell a fresh fix from a repeat; 0 means "no fix yet / unavailable". */
uint32_t ihu_x_victoria_gnss(uint8_t *gnss);

#ifdef __cplusplus
}
#endif
