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
static const void *g_gnss_vtable[8];
struct GnssCb { const void **vptr; };
static GnssCb g_gnss_cb;

static uint32_t g_gnss_seq;                /* +2 for every fix, odd while one is written; 0 = none yet */
static uint8_t g_gnss_latest[VICTORIA_GNSS_LEN];
static volatile int g_satellites;

static void *gnss_dtor(void *self, unsigned flags) { (void)flags; return self; } /* never deletes */

/* A thread of the library's own calls this: g_gnss_seq is odd while the words are written. */
static void gnss_on(void *self,
                    uint32_t w0, uint32_t w1, uint32_t w2,
                    uint32_t w3, uint32_t w4, uint32_t w5,
                    void *sats, int n)
{
    (void)self; (void)sats;
    g_satellites = n;
    uint32_t words[6] = { w0, w1, w2, w3, w4, w5 };
    uint32_t s = g_gnss_seq;
    __atomic_store_n(&g_gnss_seq, s + 1, __ATOMIC_SEQ_CST);
    memcpy(g_gnss_latest, words, VICTORIA_GNSS_LEN);
    __atomic_store_n(&g_gnss_seq, s + 2, __ATOMIC_SEQ_CST);
}
static void gnss_other(void *self) { (void)self; }      /* a unit whose callback class has more entries */

/* ---- bound entry points ---- */
static HANDLE   g_dll;
static int      g_ready;                   /* 1 once Victoria is bound and initialized */
static void    *g_carsignal;               /* QVICIFCarSignal*  */
static fn_getinfo g_getinfo;
static fn_getinfo g_getinfoext;

static int g_info_len, g_ext_len;          /* how much this unit's functions really write */

static void *proc(void *dll, const char *name)
{
    wchar_t w[160];
    void *p = GetProcAddressW(dll, widen(name, w, 160));
    ihu_log(L"[car] %s %s", p ? L"has" : L"misses", w);
    return p;
}

/* The caller gives the memory for a struct that a function returns. The sizes were read out of a 3.2's library, and another
 * version may write more, over whatever lies behind. So the unit writes into this, which has plenty of room, and only then
 * is the part that is expected handed on. The GUI thread only. */
enum { ROOM = 8192 };
static uint32_t g_room[ROOM / 4] __attribute__((aligned(8)));

/* How many bytes it writes: the last one that differs from the filling, with two fillings, as one may be the value itself. */
static int written(void *object, fn_getinfo get)
{
    int most = 0;
    for (int fill = 0x5A; fill <= 0xA5; fill += 0xA5 - 0x5A) {
        uint8_t *b = (uint8_t *)g_room;
        int n = ROOM;
        memset(b, fill, ROOM);
        get(object, b);
        while (n > 0 && b[n - 1] == fill) n--;
        if (n > most) most = n;
    }
    return most;
}

int ihu_x_victoria_init(void)
{
    if (g_ready) return 1;

    wchar_t wname[32];
    void *dll = LoadLibraryW(widen("QtVictoriaIF.dll", wname, 32));
    if (!dll) { ihu_log(L"[car] QtVictoriaIF.dll: error %u", GetLastError()); return 0; }
    g_dll = dll;

    /* --- CarSignal: synchronous, polled via GetInfo/GetInfoExtension --- */
    fn_instance csGetInstance = (fn_instance)proc(dll, "?GetInstance@QVICIFCarSignal@@SAPAV1@XZ");
    fn_init     csInit        = (fn_init)    proc(dll, "?Initialize@QVICIFCarSignal@@QAAXXZ");
    g_getinfo    = (fn_getinfo)proc(dll, "?GetInfo@QVICIFCarSignal@@QBA?AUQVICIF_CarSignal_Info@@XZ");
    g_getinfoext = (fn_getinfo)proc(dll, "?GetInfoExtension@QVICIFCarSignal@@QBA?AUQVICIF_CarSignal_Info_Extension@@XZ");
    if (csGetInstance && csInit && g_getinfo) {
        g_carsignal = csGetInstance();
        ihu_log(L"[car] signals: object %d", g_carsignal != 0);
        if (g_carsignal) {
            csInit(g_carsignal);
            g_info_len = written(g_carsignal, g_getinfo);
            if (g_getinfoext) g_ext_len = written(g_carsignal, g_getinfoext);
            ihu_log(L"[car] signals: %d bytes and %d, a 3.2 has %d and %d", g_info_len, g_ext_len, (int)VICTORIA_CARSIGNAL_INFO_LEN, (int)VICTORIA_CARSIGNAL_EXT_LEN);
        }
    }

    /* --- Location: asynchronous GNSS via the callback object --- */
    int asked = 0;
    fn_instance locGetInstance = (fn_instance)proc(dll, "?GetInstance@QVICIFLocation@@SAPAV1@XZ");
    fn_init     locInit        = (fn_init)    proc(dll, "?Initialize@QVICIFLocation@@QAAXXZ");
    fn_setcb    locSetCb       = (fn_setcb)   proc(dll, "?SetOnEventCallback@QVICIFLocation@@QAA_NPAVAbstractQVICIFLocationCallback@@@Z");
    fn_reqgnss  locReqGnss     = (fn_reqgnss) proc(dll, "?RequestGNSSData@QVICIFLocation@@QBA_N_N@Z");
    if (locGetInstance && locInit && locSetCb && locReqGnss) {
        void *loc = locGetInstance();
        if (loc) {
            locInit(loc);
            for (int i = 0; i < 8; i++) g_gnss_vtable[i] = (const void *)gnss_other;
            g_gnss_vtable[0] = (const void *)gnss_dtor;
            g_gnss_vtable[1] = (const void *)gnss_on;
            g_gnss_cb.vptr = g_gnss_vtable;
            int set = locSetCb(loc, &g_gnss_cb) & 0xff;     /* a bool: only the low byte counts */
            asked = locReqGnss(loc, 1) & 0xff;              /* start the GNSS stream */
            ihu_log(L"[car] asked for the position: %d %d", set, asked);
            asked = asked && set;
        }
    }

    g_ready = g_info_len > 0 || asked;
    return g_ready;
}

int ihu_x_victoria_car_signal(uint8_t *info)
{
    /* another size means another layout: nothing in it can be trusted to be where it is on a 3.2 */
    if (!g_carsignal || g_info_len != VICTORIA_CARSIGNAL_INFO_LEN) return 0;
    g_getinfo(g_carsignal, g_room);
    memcpy(info, g_room, VICTORIA_CARSIGNAL_INFO_LEN);
    return 1;
}

int ihu_x_victoria_car_extra(uint8_t *extra)
{
    if (!g_carsignal || !g_getinfoext || g_ext_len < 1 || g_ext_len > VICTORIA_CARSIGNAL_EXT_LEN) return 0;
    g_getinfoext(g_carsignal, g_room);
    memcpy(extra, g_room, VICTORIA_CARSIGNAL_EXT_LEN);
    return 1;
}

int ihu_x_victoria_satellites(void) { return g_satellites; }

int ihu_x_victoria_file(uint8_t *bytes, uint32_t n)
{
    wchar_t path[260];
    DWORD got = 0;
    if (!g_dll || !GetModuleFileNameW(g_dll, path, 260)) return -1;
    path[259] = 0;
    HANDLE f = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, 0, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, 0);
    if (f == INVALID_HANDLE_VALUE) { ihu_log(L"[more] %s: error %u", path, GetLastError()); return -1; }
    int size = (int)GetFileSize(f, 0);
    if (n && (!ReadFile(f, bytes, n, &got, 0) || got != n)) size = -1;
    CloseHandle(f);
    return size;
}

/* For src/find.rs, on a second thread: files of the unit are read as files and never loaded, their code does not run. */
int ihu_x_file(const uint16_t *path, uint32_t *attributes, uint32_t from, uint8_t *bytes, uint32_t n)
{
    DWORD got = 0;
    *attributes = GetFileAttributesW((LPCWSTR)path);
    if (*attributes == 0xFFFFFFFF) return -2;
    HANDLE f = CreateFileW((LPCWSTR)path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, 0, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, 0);
    if (f == INVALID_HANDLE_VALUE) return -9 - (int)GetLastError();
    int size = (int)GetFileSize(f, 0);
    if (n) {
        if (from) SetFilePointer(f, (LONG)from, 0, FILE_BEGIN);
        if (!ReadFile(f, bytes, n, &got, 0) || got != n) size = -1;
    }
    CloseHandle(f);
    return size;
}

int ihu_x_list(const uint16_t *pattern, void (*tell)(void *, const uint16_t *, uint32_t), void *to)
{
    WIN32_FIND_DATAW fd;
    int n = 0;
    HANDLE h = FindFirstFileW((LPCWSTR)pattern, &fd);
    if (h == INVALID_HANDLE_VALUE) return -1;
    do { tell(to, (const uint16_t *)fd.cFileName, fd.dwFileAttributes); n++; } while (FindNextFileW(h, &fd));
    FindClose(h);
    return n;
}

int ihu_x_victoria_folder(uint16_t *path, uint32_t n)
{
    int len = 0;
    if (!g_dll || !GetModuleFileNameW(g_dll, (wchar_t *)path, n)) return 0;
    path[n - 1] = 0;
    for (int i = 0; path[i]; i++) if (path[i] == '\\') len = i + 1;
    return len;
}

void *ihu_x_victoria_function(const uint16_t *name) { return g_dll ? GetProcAddressW(g_dll, (LPCWSTR)name) : 0; }

void *ihu_x_victoria_object(const uint16_t *get_instance, const uint16_t *initialize)
{
    fn_instance get = (fn_instance)ihu_x_victoria_function(get_instance);
    fn_init init = (fn_init)ihu_x_victoria_function(initialize);
    void *o = get && init ? get() : 0;
    if (o && o != g_carsignal) init(o);                  /* that one is initialized already */
    return o;
}

int ihu_x_victoria_struct(void *object, void *function, uint8_t *out, uint32_t n)
{
    int len = written(object, (fn_getinfo)function);
    memcpy(out, g_room, (uint32_t)len < n ? (uint32_t)len : n);
    return len;
}

uint32_t ihu_x_victoria_number(void *object, void *function) { return ((uint32_t (*)(void *))function)(object); }

/* ---- AppSettingLib.dll: what the driver has set, and the fuel used. Only its Get functions are called, but for the tests of src/trial.rs. ----
 * That these are worth asking for is a finding of nis057489's Volvo Remote Access; the names are those the library exports. */
static void (*g_set_make)(void *), (*g_set_unmake)(void *);
static int (*g_set_get[7])(void *);
static int (*g_set_tyre)(void *, int);
static void *g_set_dll;
static void *volatile g_set_code;                       /* a function of it, once it is loaded */

int ihu_x_settings_open(void)
{
    /* H int, E a byte, F a short: what they return, as the names say */
    static const char *const names[7] = {
        "?GetAvgFuelConsumption@APS_UserDataSetting@@QAAHXZ", "?GetCurrentFuelConsumption@APS_UserDataSetting@@QAAHXZ",
        "?GetFuelConsumptionUnit@APS_UserDataSetting@@QAAEXZ", "?GetSpeedUnit@APS_UserDataSetting@@QAAEXZ",
        "?GetDistanceLongUnit@APS_UserDataSetting@@QAAEXZ", "?GetTempUnit@APS_UserDataSetting@@QAAEXZ", "?GetTempDriver@APS_UserDataSetting@@QAAFXZ" };
    wchar_t w[32];
    void *dll = LoadLibraryW(widen("AppSettingLib.dll", w, 32));
    if (!dll) { ihu_log(L"[set] AppSettingLib.dll: error %u", GetLastError()); return 0; }
    g_set_dll = dll;
    g_set_make = (void (*)(void *))proc(dll, "??0APS_UserDataSetting@@QAA@XZ");
    g_set_unmake = (void (*)(void *))proc(dll, "??1APS_UserDataSetting@@UAA@XZ");
    for (int i = 0; i < 7; i++) g_set_get[i] = (int (*)(void *))proc(dll, names[i]);
    g_set_tyre = (int (*)(void *, int))proc(dll, "?GetTirePressure@APS_UserDataSetting@@QAAEE@Z");
    g_set_code = (void *)g_set_make;
    return g_set_make && g_set_unmake;
}

/* The library is part of the unit's ROM: it cannot be opened as a file, and its headers need not be in the memory. So src/find.rs
 * looks for the names around its code. Both ways of reading say no, instead of failing, where there is nothing. Only this
 * program's own memory, and nothing is written or called. */
int ihu_x_settings_page(int32_t page, uint8_t *bytes)
{
    static BOOL (*read)(HANDLE, const void *, void *, DWORD, DWORD *);
    static BOOL (*bad)(const void *, uint32_t);
    static bool looked;
    if (!g_set_code) return -1;
    if (!looked) {
        HANDLE core = LoadLibraryW(L"coredll.dll");
        read = core ? (BOOL (*)(HANDLE, const void *, void *, DWORD, DWORD *))GetProcAddressW(core, L"ReadProcessMemory") : 0;
        bad = core ? (BOOL (*)(const void *, uint32_t))GetProcAddressW(core, L"IsBadReadPtr") : 0;
        looked = true;
    }
    int64_t at = (int64_t)((uint32_t)g_set_code & ~4095u) + (int64_t)page * 4096;
    if (at < 0x10000 || at >= 0x80000000ll) return 0;       /* the program's half */
    const void *from = (const void *)(uint32_t)at;
    DWORD got = 0;
    if (read && read((HANDLE)66 /* GetCurrentProcess() on CE */, from, bytes, 4096, &got) && got == 4096) return 1;
    if (!bad || bad(from, 4096)) return 0;
    memcpy(bytes, from, 4096);
    return 2;
}

void ihu_x_settings_read(int32_t *out)
{
    memset(g_room, 0, ROOM);                             /* the object's size is not known: it gets plenty */
    g_set_make(g_room);
    for (int i = 0; i < 7; i++) {
        int v = g_set_get[i] ? g_set_get[i](g_room) : 0;
        out[i] = !g_set_get[i] ? SETTINGS_NONE : i < 2 ? v : i < 6 ? (v & 0xff) : (int16_t)v;
    }
    for (int i = 0; i < 4; i++) out[7 + i] = g_set_tyre ? (g_set_tyre(g_room, i) & 0xff) : SETTINGS_NONE;
    g_set_unmake(g_room);
}

void *ihu_x_settings_function(const char *name) { return g_set_dll ? proc(g_set_dll, name) : 0; }

void ihu_x_settings_ask(void *const *functions, int32_t n, uint32_t *out)
{
    if (!g_set_make || !g_set_unmake) return;
    memset(g_room, 0, ROOM);
    g_set_make(g_room);
    for (int i = 0; i < n; i++) if (functions[i]) out[i] = ((uint32_t (*)(void *))functions[i])(g_room);
    g_set_unmake(g_room);
}

/* The only one that changes anything: see src/trial.rs. The object that has the Set functions is another one than that with the Get. */
int ihu_x_settings_set(void *function, int32_t value)
{
    if (!g_set_dll || !function) return 0;
    void (*make)(void *) = (void (*)(void *))proc(g_set_dll, "??0APS_UserDataEditor@@QAA@XZ");
    void (*unmake)(void *) = (void (*)(void *))proc(g_set_dll, "??1APS_UserDataEditor@@UAA@XZ");
    if (!make || !unmake) return 0;
    memset(g_room, 0, ROOM);
    make(g_room);
    ((void (*)(void *, int32_t))function)(g_room, value);
    unmake(g_room);
    return 1;
}

uint32_t ihu_x_victoria_gnss(uint8_t *gnss)
{
    for (int i = 0; i < 50; i++) {
        uint32_t seq = __atomic_load_n(&g_gnss_seq, __ATOMIC_SEQ_CST);
        if (!seq) return 0;
        if (!(seq & 1)) {
            memcpy(gnss, g_gnss_latest, VICTORIA_GNSS_LEN);
            __atomic_thread_fence(__ATOMIC_SEQ_CST);
            if (__atomic_load_n(&g_gnss_seq, __ATOMIC_SEQ_CST) == seq) return seq;
        }
        Sleep(1);
    }
    return 0;
}
