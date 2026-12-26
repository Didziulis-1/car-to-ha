/* SPDX-License-Identifier: MIT
 *
 * victoria.cpp - thin C++ glue to Volvo's QtVictoriaIF.dll. See host/victoria.h and
 * docs/victoria-telemetry.md for the reverse-engineered API, struct layouts and ABI.
 *
 * QtVictoriaIF is bound at RUNTIME (LoadLibrary + GetProcAddress), not statically imported,
 * for two reasons:
 *   1. The same .exe runs on the unit (DLL present) and in the PC simulator (DLL absent).
 *      Dynamic binding lets it load either way and degrade cleanly when the DLL is missing -
 *      the Rust side then uses its own simulator source.
 *   2. We have no QtVictoriaIF headers, so we call the mangled exports by name.
 *
 * Everything here is deliberately minimal: fetch raw bytes, hand them to Rust. No decoding,
 * scaling or unit conversion happens in C++ (that is src/telemetry.rs).
 */
#include <ihu/ihu.h>
#include "victoria.h"

/* On WinCE, LoadLibrary/GetProcAddress take WIDE names. We keep the mangled export names as
 * plain ASCII and widen them at runtime (ce.h makes wchar_t a 16-bit unsigned short), so we
 * don't depend on the L"" literal width in this MSVC-target translation unit. */
static LPCWSTR widen(const char *s, wchar_t *buf, int cap)
{
    int i = 0;
    for (; s[i] && i < cap - 1; i++) buf[i] = (wchar_t)(unsigned char)s[i];
    buf[i] = 0;
    return buf;
}

typedef void *(*fn_instance)(void);        /* static GetInstance() -> object*            */
typedef void  (*fn_init)(void *self);      /* void Initialize()              (this=r0)   */
typedef void *(*fn_getinfo)(void *self, void *out); /* struct GetInfo() (this=r0, sret=r1) */
typedef int   (*fn_setcb)(void *self, void *cb);    /* bool SetOnEventCallback(cb*)        */
typedef int   (*fn_reqgnss)(void *self, int flag);  /* bool RequestGNSSData(bool)          */

/* ---- the GNSS callback object we hand to QVICIFLocation -------------------------------
 * AbstractQVICIFLocationCallback is a C++ class whose vtable is: [0] dtor, [1] onGnss (the
 * pure-virtual we must override). notifyGnssCallback invokes slot 1 as
 *   cb(this, w0,w1,w2,w3,w4,w5, SatInfo* sats, int n)
 * with the 24-byte QVICIF_GNSS_Info expanded into the six words w0..w5 (see the RE doc).
 * We build a matching object by hand: a struct whose first word is a pointer to a 2-entry
 * vtable. On ARM a vtable slot is just a function with `this` as its first argument, so plain
 * C functions work. We never heap-allocate it, so the dtor is a no-op that never frees. */
static const void *g_gnss_vtable[2];
struct GnssCb { const void **vptr; };
static GnssCb g_gnss_cb;

static volatile uint32_t g_gnss_seq;       /* bumped on every fix; 0 = none yet */
static uint8_t g_gnss_latest[VICTORIA_GNSS_LEN];

static void *gnss_dtor(void *self, unsigned flags) { (void)flags; return self; } /* never deletes */

static void gnss_on(void *self,
                    uint32_t w0, uint32_t w1, uint32_t w2,
                    uint32_t w3, uint32_t w4, uint32_t w5,
                    void *sats, int n)
{
    (void)self; (void)sats; (void)n;
    uint32_t words[6] = { w0, w1, w2, w3, w4, w5 };
    memcpy(g_gnss_latest, words, VICTORIA_GNSS_LEN);
    uint32_t s = g_gnss_seq + 1;
    if (s == 0) s = 1;                     /* keep 0 meaning "no fix" */
    g_gnss_seq = s;
}

/* ---- bound entry points ---- */
static int      g_ready;                   /* 1 once Victoria is bound and initialized */
static void    *g_carsignal;               /* QVICIFCarSignal*  */
static fn_getinfo g_getinfo;
static fn_getinfo g_getinfoext;

static void *proc(void *dll, const char *name)
{
    wchar_t w[128];
    return GetProcAddressW(dll, widen(name, w, 128));
}

int ihu_x_victoria_init(void)
{
    if (g_ready) return 1;

    wchar_t wname[32];
    void *dll = LoadLibraryW(widen("QtVictoriaIF.dll", wname, 32));
    if (!dll) return 0;                     /* simulator / DLL absent -> Rust uses its sim source */

    /* --- CarSignal: synchronous, polled via GetInfo/GetInfoExtension --- */
    fn_instance csGetInstance = (fn_instance)proc(dll, "?GetInstance@QVICIFCarSignal@@SAPAV1@XZ");
    fn_init     csInit        = (fn_init)    proc(dll, "?Initialize@QVICIFCarSignal@@QAAXXZ");
    g_getinfo    = (fn_getinfo)proc(dll, "?GetInfo@QVICIFCarSignal@@QBA?AUQVICIF_CarSignal_Info@@XZ");
    g_getinfoext = (fn_getinfo)proc(dll, "?GetInfoExtension@QVICIFCarSignal@@QBA?AUQVICIF_CarSignal_Info_Extension@@XZ");
    if (csGetInstance && csInit) {
        g_carsignal = csGetInstance();
        if (g_carsignal) csInit(g_carsignal);
    }

    /* --- Location: asynchronous GNSS via the callback object --- */
    fn_instance locGetInstance = (fn_instance)proc(dll, "?GetInstance@QVICIFLocation@@SAPAV1@XZ");
    fn_init     locInit        = (fn_init)    proc(dll, "?Initialize@QVICIFLocation@@QAAXXZ");
    fn_setcb    locSetCb       = (fn_setcb)   proc(dll, "?SetOnEventCallback@QVICIFLocation@@QAA_NPAVAbstractQVICIFLocationCallback@@@Z");
    fn_reqgnss  locReqGnss     = (fn_reqgnss) proc(dll, "?RequestGNSSData@QVICIFLocation@@QBA_N_N@Z");
    if (locGetInstance && locInit && locSetCb && locReqGnss) {
        void *loc = locGetInstance();
        if (loc) {
            locInit(loc);
            g_gnss_vtable[0] = (const void *)gnss_dtor;
            g_gnss_vtable[1] = (const void *)gnss_on;
            g_gnss_cb.vptr = g_gnss_vtable;
            locSetCb(loc, &g_gnss_cb);
            locReqGnss(loc, 1);             /* start the GNSS stream */
        }
    }

    g_ready = 1;
    return 1;
}

int ihu_x_victoria_car_signal(uint8_t *info, uint8_t *ext)
{
    if (!g_ready || !g_carsignal || !g_getinfo) return 0;
    g_getinfo(g_carsignal, info);           /* GetInfo writes VICTORIA_CARSIGNAL_INFO_LEN bytes */
    if (ext) {
        if (g_getinfoext) g_getinfoext(g_carsignal, ext);
        else memset(ext, 0, VICTORIA_CARSIGNAL_EXT_LEN);
    }
    return 1;
}

uint32_t ihu_x_victoria_gnss(uint8_t *gnss)
{
    uint32_t seq = g_gnss_seq;
    if (seq == 0) return 0;
    memcpy(gnss, g_gnss_latest, VICTORIA_GNSS_LEN);
    return seq;
}
