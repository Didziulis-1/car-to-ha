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
static void    *g_vic;                     /* QtVictoriaIF.dll */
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
    g_vic = dll;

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

/* ---- AppSettingLib.dll: what the driver has set, and the fuel used. Only its Get functions are called. ----
 * That these are worth asking for is a finding of nis057489's Volvo Remote Access; the names are those the library exports. */
static void (*g_set_make)(void *), (*g_set_unmake)(void *);
static int (*g_set_get[7])(void *);
static int (*g_set_tyre)(void *, int);
static void *g_set_dll;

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
    return g_set_make && g_set_unmake;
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
void *ihu_x_settings_find(const char *name)              /* the same, without a line in the log for each */
{
    wchar_t w[160];
    return g_set_dll ? (void *)GetProcAddressW(g_set_dll, widen(name, w, 160)) : 0;
}

void ihu_x_settings_ask(void *const *functions, int32_t n, uint32_t *out)
{
    if (!g_set_make || !g_set_unmake) return;
    memset(g_room, 0, ROOM);
    g_set_make(g_room);
    for (int i = 0; i < n; i++) if (functions[i]) out[i] = ((uint32_t (*)(void *))functions[i])(g_room);
    g_set_unmake(g_room);
}

/* How the car is equipped: the same for an APS_SystemSetting, whose Get functions are those of a class it is made of. QtVictoriaIF.dll
 * of a 3.0 makes it and asks it in the same way. */
int ihu_x_system_ask(void *const *functions, int32_t n, uint32_t *out)
{
    if (!g_set_dll) return 0;
    void (*make)(void *) = (void (*)(void *))proc(g_set_dll, "??0APS_SystemSetting@@QAA@XZ");
    void (*unmake)(void *) = (void (*)(void *))proc(g_set_dll, "??1APS_SystemSetting@@UAA@XZ");
    if (!make || !unmake) return 0;
    memset(g_room, 0, ROOM);
    make(g_room);
    for (int i = 0; i < n; i++) if (functions[i]) out[i] = ((uint32_t (*)(void *))functions[i])(g_room);
    unmake(g_room);
    return 1;
}

/* ---- What two of the unit's own programs have in their memory. ----
 * The car tells these numbers to one program each and no library hands them on: the car's messages reach only the programs that the
 * unit has a list of. So that program's memory is looked at from outside, with the system's ReadProcessMemory. Nothing is written,
 * sent or asked for: the program does not notice. The function that writes is not even here.
 *
 * All this holds for one very version of each program. So before anything else the places in its code that say so are compared, an
 * address among them: another version, or one that lies elsewhere, does not have the same words there, and is left alone. */
struct Process { uint32_t size, usage, id, heap, module, threads, parent; int32_t priority; uint32_t flags; wchar_t exe[260]; uint32_t base, key; };
static_assert(sizeof(Process) == 564, "PROCESSENTRY32 of Windows CE");
static void *(*g_programs)(uint32_t, uint32_t);
static int   (*g_programs_end)(void *);
static int   (*g_program_first)(void *, Process *);
static int   (*g_program_next)(void *, Process *);
static void *(*g_program_open)(uint32_t, int, uint32_t);
static int   (*g_program_read)(void *, const void *, void *, uint32_t, uint32_t *);

int ihu_x_vehicle_ready(void)
{
    if (g_program_read) return 1;
    wchar_t w[32];
    void *list = LoadLibraryW(widen("toolhelp.dll", w, 32)), *core = LoadLibraryW(widen("coredll.dll", w, 32));
    if (!list || !core) return 0;
    *(void **)&g_programs      = proc(list, "CreateToolhelp32Snapshot");
    *(void **)&g_programs_end  = proc(list, "CloseToolhelp32Snapshot");
    *(void **)&g_program_first = proc(list, "Process32First");
    *(void **)&g_program_next  = proc(list, "Process32Next");
    *(void **)&g_program_open  = proc(core, "OpenProcess");
    void *read = proc(core, "ReadProcessMemory");
    if (!g_programs || !g_programs_end || !g_program_first || !g_program_next || !g_program_open || !read) return 0;
    *(void **)&g_program_read = read;                    /* the last: the others are there if this one is */
    return 1;
}

/* The number of the program with that name, given in small letters; 0: it does not run. */
static uint32_t program(const char *name)
{
    Process p;                                           /* not static: two threads may be here */
    memset(&p, 0, sizeof p);
    void *all = g_programs(0x2 | 0x40000000, 0);         /* the programs, without their heaps */
    if (!all || all == (void *)(uintptr_t)0xFFFFFFFFu) return 0;
    uint32_t id = 0;
    p.size = sizeof p;
    for (int ok = g_program_first(all, &p); ok && !id; ok = g_program_next(all, &p)) {
        int i = 0;
        while (name[i] && (p.exe[i] >= 'A' && p.exe[i] <= 'Z' ? p.exe[i] + 32 : p.exe[i]) == name[i]) i++;
        if (!name[i] && !p.exe[i]) id = p.id;
    }
    g_programs_end(all);
    return id;
}

static bool look(void *in, uint32_t at, uint32_t *word)
{
    uint32_t n = 0;
    return g_program_read(in, (const void *)(uintptr_t)at, word, 4, &n) && n == 4;
}

/* Opens the program if it runs and has these words, for looking only: VEHICLE_READ, and then `in` is to be closed. */
static int32_t open_known(const char *name, const uint32_t (*known)[2], int n, void **in, uint32_t *error)
{
    *error = 0;
    if (!g_program_read) return VEHICLE_FAILED;
    uint32_t id = program(name);
    if (!id) return VEHICLE_NOT_THERE;
    void *p = g_program_open(0, 0, id);                  /* Windows CE wants no rights named; if this one does, only to look */
    if (!p) p = g_program_open(0x0410, 0, id);
    if (!p) { *error = GetLastError(); return VEHICLE_REFUSED; }
    int32_t said = VEHICLE_READ;
    for (int i = 0; i < n && said == VEHICLE_READ; i++) {
        uint32_t word = 0;
        if (!look(p, known[i][0], &word)) { *error = GetLastError(); said = VEHICLE_FAILED; }
        else if (word != known[i][1]) { *error = known[i][0]; said = VEHICLE_ANOTHER; }
    }
    if (said == VEHICLE_READ) *in = p; else CloseHandle(p);
    return said;
}
static bool may_be(uint32_t pointer) { return pointer >= 0x10000 && pointer < 0x7FFF0000 && pointer % 4 == 0; }

/* VehicleFunction.exe of a 3.0, 1,034,240 bytes: a pointer at 0xDBFDC, 0 until it is made, leads to a table of whole numbers. Number
 * 0x70 is the oil level in per cent, -1 before one came, and 0x6A the warning that there is little fuel, 0 or 1. */
int32_t ihu_x_vehicle_read(int32_t *oil, int32_t *low_fuel, uint32_t *error)
{
    static const uint32_t KNOWN[][2] = {
        { 0x12730, 0xE59F4050 }, { 0x12734, 0xE5940000 }, { 0x12788, 0x000DBFDC },   /* the table is where 0xDBFDC points */
        { 0x13E0C, 0xE5953000 }, { 0x13E10, 0xE7803106 },                           /* a number is put at four times its place */
        { 0x796B4, 0xE1A030C3 }, { 0x796F4, 0xE3A01070 }, { 0x796F8, 0xEBFE69C0 },   /* the oil level: halved, place 0x70 */
        { 0x79320, 0xE3A0106A }, { 0x79324, 0xEBFE6AB5 },                           /* the warning: place 0x6A */
    };
    void *in = 0;
    int32_t said = open_known("vehiclefunction.exe", KNOWN, sizeof KNOWN / sizeof *KNOWN, &in, error);
    if (said != VEHICLE_READ) return said;
    uint32_t table = 0, first = 0, second = 0;
    if (!look(in, 0xDBFDC, &table)) { *error = GetLastError(); said = VEHICLE_FAILED; }
    else if (!table) said = VEHICLE_NOT_YET;
    else if (!may_be(table)) { *error = 0xDBFDC; said = VEHICLE_ASTRAY; }
    else if (!look(in, table + 4 * 0x70, &first) || !look(in, table + 4 * 0x6A, &second)) { *error = GetLastError(); said = VEHICLE_FAILED; }
    CloseHandle(in);
    *oil = (int32_t)first;
    *low_fuel = (int32_t)second;
    return said;
}

/* Telematics.exe of a 3.0, 1,845,248 bytes: the messages DB87 and DB88 bring the days and the distance until the service, two bytes
 * each, the high one first, with a sign. It keeps them in its BookingList, 0 at first. The way there goes over four objects, each of
 * which begins with the address of its class's functions. Two of the steps were not seen to be made, only used. So each object is
 * compared with the class that it has to be before the next step is taken, and nothing is taken if one is something else. */
int32_t ihu_x_service_read(int32_t *days, int32_t *distance, uint32_t *error)
{
    static const uint32_t KNOWN[][2] = {
        { 0xC5BC4, 0xE59F3004 }, { 0xC5BC8, 0xE5930000 }, { 0xC5BD0, 0x001A540C },   /* the service is where 0x1A540C points */
        { 0xB7F64, 0xE5900014 }, { 0x1380C, 0xE590302C }, { 0x33334, 0xE59032CC },   /* the three steps from there */
        { 0x309A8, 0xE30D3B87 }, { 0x309B4, 0xE30D3B88 },                           /* the two messages */
        { 0x26870, 0xE5801030 }, { 0x26878, 0xE5801034 },                           /* where it puts the two numbers */
    };
    static const uint32_t STEPS[][2] = {                     /* from the object before, and the class of the one there */
        { 0x1A540C, 0x160014 }, { 0x14, 0x120824 }, { 0x2C, 0x131544 }, { 0x2CC, 0x12C7CC },
    };
    void *in = 0;
    int32_t said = open_known("telematics.exe", KNOWN, sizeof KNOWN / sizeof *KNOWN, &in, error);
    if (said != VEHICLE_READ) return said;
    uint32_t object = 0, first = 0, second = 0;
    for (const auto &step : STEPS) {
        uint32_t next = 0, is = 0;
        if (!look(in, object + step[0], &next)) { *error = GetLastError(); said = VEHICLE_FAILED; break; }
        if (!next) { said = VEHICLE_NOT_YET; break; }
        if (!may_be(next)) { *error = step[1]; said = VEHICLE_ASTRAY; break; }
        if (!look(in, next, &is)) { *error = GetLastError(); said = VEHICLE_FAILED; break; }
        if (is != step[1]) { *error = step[1]; said = VEHICLE_ASTRAY; break; }
        object = next;
    }
    if (said == VEHICLE_READ && (!look(in, object + 0x30, &first) || !look(in, object + 0x34, &second))) { *error = GetLastError(); said = VEHICLE_FAILED; }
    CloseHandle(in);
    /* a number with a sign, of two bytes: anything else is none of the car's */
    if (said == VEHICLE_READ && ((int32_t)first != (int16_t)first || (int32_t)second != (int16_t)second)) { *error = 0x12C7CC; said = VEHICLE_ASTRAY; }
    *days = (int32_t)first;
    *distance = (int32_t)second;
    return said;
}

/* One word, for a line of the list. Each step: from the object before, or from 0, to where a pointer is, and the first word of what it
 * points to, 0 if that is not known. */
int32_t ihu_x_list_read(const char *name, const uint32_t (*known)[2], int32_t n_known, const uint32_t (*steps)[2], int32_t n_steps, uint32_t place, uint32_t *word, uint32_t *error)
{
    void *in = 0;
    int32_t said = open_known(name, known, n_known, &in, error);
    if (said != VEHICLE_READ) return said;
    uint32_t object = 0;
    for (int i = 0; i < n_steps && said == VEHICLE_READ; i++) {
        uint32_t next = 0, is = 0;
        if (!look(in, object + steps[i][0], &next)) { *error = GetLastError(); said = VEHICLE_FAILED; }
        else if (!next) said = VEHICLE_NOT_YET;
        else if (!may_be(next)) { *error = steps[i][1]; said = VEHICLE_ASTRAY; }
        else if (steps[i][1] && !look(in, next, &is)) { *error = GetLastError(); said = VEHICLE_FAILED; }
        else if (is != steps[i][1]) { *error = steps[i][1]; said = VEHICLE_ASTRAY; }
        object = next;
    }
    if (said == VEHICLE_READ && !look(in, object + place, word)) { *error = GetLastError(); said = VEHICLE_FAILED; }
    CloseHandle(in);
    return said;
}

/* ---- The tests that send, src/controls.rs: all that this app sends to the car's side of the unit. ----
 * These are commands that VehicleFunction.exe of a 3.0 sends for the same things, with the same bytes. A80A, A80B, A807, A105, A801 and
 * A802 work in a car (31 December 2026). A101, A103 and A804 showed nothing there, though that program sends just these bytes: it only
 * keeps the new value as well, and the screen shows what it keeps, not what was sent. A806 is not the automatic climate but the
 * greatest defrosting (that program sends it for the button of the windscreen's defroster), so it is only ever switched off here.
 * There is no function here that sends whatever it is given: only what `control` makes can go out. 0 is what the library says if it went.
 *
 * The channel to the second processor is opened by an NDeviceLibInitializer, which the unit's own programs make, Initialize() and
 * keep for as long as they run. So is this one, but only at the first test. The car's answer goes to VehicleFunction.exe alone. */
static int control(int32_t which, int32_t v, uint8_t *d, uint32_t *number)
{
    /* the numbers that a car with GetHvacVariants other than 6 gets for the fan's 0 to 6, and the directions of the air: the sum of
     * 1 the floor, 2 the vents and 4 the windscreen, or 0 for automatic */
    static const uint8_t fan[7] = { 0, 9, 10, 11, 12, 13, 14 }, air[8] = { 7, 0, 1, 4, 2, 3, 5, 6 };
    bool two = v == 0 || v == 1;
    switch (which) {
    case 0: if (!two) return 0; *number = 0xA80A; d[0] = (uint8_t)v; return 1;                      /* the rear window's heating */
    case 1: case 2:                                                                                /* a front seat's: level, seat */
        if (v < 0 || v > 3) return 0;
        *number = 0xA804; d[0] = (uint8_t)v; d[1] = (uint8_t)(which - 1); return 2;
    case 3: if (!two) return 0; *number = 0xA807; d[0] = (uint8_t)v; return 1;                      /* the windscreen's */
    case 4: if (!two) return 0; *number = 0xA80B; d[0] = (uint8_t)v; return 1;                      /* goes with A80A: the mirrors' */
    case 5: if (v < 0 || v > 6) return 0; *number = 0xA105; d[0] = fan[v]; return 1;
    case 6:                                                    /* the driver's temperature: 4 to 24 are 17 to 27 degrees; not LO or HI */
        if (v < 4 || v > 24) return 0;
        *number = 0xA103; d[0] = (uint8_t)v; d[1] = 0; d[2] = 0; return 3;
    case 7: if (v < 0 || v > 7) return 0; *number = 0xA801; d[0] = air[v]; return 1;
    case 8: if (!two) return 0; *number = 0xA101; d[0] = (uint8_t)v; return 1;                      /* air conditioning */
    case 9: if (!two) return 0; *number = 0xA802; d[0] = v ? 2 : 0; return 1;                       /* recirculation */
    case 10:       /* there is no command for the automatic climate. Two of those that its button sends: 0 ends the greatest defrosting, 1 lets the air go by itself */
        if (!two) return 0;
        *number = v ? 0xA801 : 0xA806; d[0] = v ? air[0] : 0; return 1;
    }
    return 0;
}

int32_t ihu_x_control(int32_t which, int32_t value)
{
    typedef int (*fn_send)(void *, uint32_t, void *, uint32_t);
    static uint32_t opener[64] __attribute__((aligned(8)));   /* never destroyed */
    static uint32_t object[16] __attribute__((aligned(8)));   /* it has 8 bytes */
    static fn_send real;
    static uint8_t data[4];
    uint32_t number = 0;
    if (!g_ready) return -1;
    int n = control(which, value, data, &number);
    if (!n) return -2;
    if (!real) {
        wchar_t w[32];
        void *dll = LoadLibraryW(widen("NDeviceLib.dll", w, 32));
        if (!dll) return -1;
        void (*open_make)(void *) = (void (*)(void *))proc(dll, "??0NDeviceLibInitializer@@QAA@XZ");
        void (*open)(void *) = (void (*)(void *))proc(dll, "?Initialize@NDeviceLibInitializer@@QAAXXZ");
        void (*make)(void *) = (void (*)(void *))proc(dll, "??0NSubCpuSystem@@QAA@XZ");
        fn_send f = (fn_send)proc(dll, "?SendCmd@NSubCpuSystem@@QAA?AW4NSUBCPU_SEND_RET@@KPAXK@Z");
        if (!open_make || !open || !make || !f) return -1;
        open_make(opener);
        open(opener);
        make(object);
        real = f;
    }
    return real(object, number, data, n) & 0xffff;
}

/* ---- What else QtVictoriaIF.dll can be asked for. ----
 * Read out of the QtVictoriaIF.dll of a 3.0; which entry of a callback's functions gets what, out of IVIExtension.dll and
 * qtsensors_victoria.dll too, which use them. A struct is handed over by value: its first three words in r1 to r3, the rest on the
 * stack. So a function that takes as many words gets it. A thread of the library's own calls them. */
struct Answer { uint32_t seq, words[UNIT_WORDS]; };      /* seq: as g_gnss_seq */
static Answer g_answers[4];

static void answered(int what, const uint32_t *words, int n)
{
    Answer *a = &g_answers[what];
    uint32_t s = a->seq;
    __atomic_store_n(&a->seq, s + 1, __ATOMIC_SEQ_CST);
    memcpy(a->words, words, n * 4);
    __atomic_store_n(&a->seq, s + 2, __ATOMIC_SEQ_CST);
}

uint32_t ihu_x_unit_answer(int32_t what, uint32_t *words)
{
    Answer *a = &g_answers[what];
    for (int i = 0; i < 50; i++) {
        uint32_t seq = __atomic_load_n(&a->seq, __ATOMIC_SEQ_CST);
        if (!seq) return 0;
        if (!(seq & 1)) {
            memcpy(words, a->words, sizeof a->words);
            __atomic_thread_fence(__ATOMIC_SEQ_CST);
            if (__atomic_load_n(&a->seq, __ATOMIC_SEQ_CST) == seq) return seq;
        }
        Sleep(1);
    }
    return 0;
}

static void power_on(void *self, uint32_t mode) { (void)self; answered(0, &mode, 1); }
static void move_on(void *self, uint32_t yaw, uint32_t roll, uint32_t pitch)
{
    (void)self;
    uint32_t w[3] = { yaw, roll, pitch };
    answered(1, w, 3);
}
static void arrival_on(void *self, uint32_t w0, uint32_t w1, uint32_t w2, uint32_t w3, uint32_t w4, uint32_t w5, uint32_t w6,
                       uint32_t w7, uint32_t w8, uint32_t w9, uint32_t w10, uint32_t w11, uint32_t w12, uint32_t w13)
{
    (void)self;
    uint32_t w[14] = { w0, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10, w11, w12, w13 };
    answered(2, w, 14);
}

/* A callback object for `what`, with `on` as its function number `at`. */
static const void *g_unit_vtables[4][16];                /* 0 to 2: as `what` of ihu_x_unit_ask; 3: the speech */
static GnssCb g_unit_cbs[4];
static GnssCb *callback(int what, int at, const void *on)
{
    for (int i = 0; i < 16; i++) g_unit_vtables[what][i] = (const void *)gnss_other;
    g_unit_vtables[what][0] = (const void *)gnss_dtor;
    g_unit_vtables[what][at] = on;
    g_unit_cbs[what].vptr = g_unit_vtables[what];
    return &g_unit_cbs[what];
}

/* The mileage reaches the library, and the library drops it: its own callback has only the place, the direction and the speed. So it
 * is taken one step before, where the library's receiver, one object in its data, gets the message: the object is given a copy of
 * its table of functions in which number 5 is nav_on, which passes everything on. This is in the memory of this program alone.
 * Only for the very library of which this is known: where six of its functions, the table and the function lie is compared first. */
enum { TABLE = 65, RECEIVER = 0x82C1C, RECEIVER_TABLE = 0x5D844, NAV = 5, NAV_AT = 0x25374 };
typedef void (*fn_nav)(void *, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t);
static uint32_t g_nav_table[TABLE];
static fn_nav g_nav_real;

static void nav_on(void *self, uint32_t h0, uint32_t h1, uint32_t h2, uint32_t direction, uint32_t speed, uint32_t mileage,
                   uint32_t longitude, uint32_t latitude)
{
    uint32_t w[3] = { (uint32_t)(int32_t)(int16_t)direction, (uint32_t)(int32_t)(int16_t)speed, mileage };
    answered(3, w, 3);
    g_nav_real(self, h0, h1, h2, direction, speed, mileage, longitude, latitude);
}

static bool take_mileage(void)
{
    static const struct { const char *name; uint32_t at; } known[6] = {
        { "?GetInstance@QVICIFCarStat@@SAPAV1@XZ", 0x15004 }, { "?Initialize@QVICIFCarStat@@QAAXXZ", 0x2D378 },
        { "?RequestNotificationSetCarStat@QVICIFCarStat@@QBAXW4QVICIF_NOTIFICATION_SET@1@@Z", 0x2D4C4 },
        { "?RequestPowerModeStatus@QVICIFCarSignal@@QBAXXZ", 0x2FB98 },
        { "?RequestLocDiagInfo@QVICIFSensor@@QBA_N_N@Z", 0x47174 }, { "?GetInstance@QVICIFSensor@@SAPAV1@XZ", 0x151B4 } };
    uint32_t base = 0;
    for (int i = 0; i < 6; i++) {
        uint32_t p = (uint32_t)(uintptr_t)proc(g_vic, known[i].name);
        if (!p || (base && p - known[i].at != base)) { ihu_log(L"[unit] another library: no mileage"); return false; }
        base = p - known[i].at;
    }
    uint32_t *object = (uint32_t *)(uintptr_t)(base + RECEIVER);
    const uint32_t *table = (const uint32_t *)(uintptr_t)(base + RECEIVER_TABLE);
    if (*object != base + RECEIVER_TABLE || table[NAV] != base + NAV_AT) { ihu_log(L"[unit] another receiver: no mileage"); return false; }
    memcpy(g_nav_table, table, sizeof g_nav_table);
    g_nav_real = (fn_nav)(uintptr_t)table[NAV];
    g_nav_table[NAV] = (uint32_t)(uintptr_t)nav_on;
    __atomic_store_n(object, (uint32_t)(uintptr_t)g_nav_table, __ATOMIC_SEQ_CST);
    return true;
}

static void *made(const char *instance, const char *init)
{
    fn_instance get = (fn_instance)proc(g_vic, instance);
    fn_init     go  = (fn_init)    proc(g_vic, init);
    void *o = get && go ? get() : 0;
    if (o) go(o);                                        /* does nothing if it was done before */
    return o;
}
static void *car_stat(void) { return made("?GetInstance@QVICIFCarStat@@SAPAV1@XZ", "?Initialize@QVICIFCarStat@@QAAXXZ"); }

static fn_init g_ask_power, g_ask_arrival;               /* void Request...() */
static void *g_carstat;
static void *g_navstat;                                  /* the same object, once the speed was asked for */
static void (*g_notify)(void *, int);

int ihu_x_unit_ask(int32_t what)
{
    if (!g_vic) return 0;
    if (what == 0) {
        fn_setcb add = (fn_setcb)proc(g_vic, "?AddEventCallback@QVICIFCarSignal@@QAA_NPBVAbstractQVICIFCarSignalCallBack@@@Z");
        fn_init  ask = (fn_init) proc(g_vic, "?RequestPowerModeStatus@QVICIFCarSignal@@QBAXXZ");
        if (!g_carsignal || !add || !ask || !(add(g_carsignal, callback(0, 3, (const void *)power_on)) & 0xff)) return 0;
        g_ask_power = ask;
        ask(g_carsignal);
        return 1;
    }
    if (what == 1) {
        void *sensor = made("?GetInstance@QVICIFSensor@@SAPAV1@XZ", "?Initialize@QVICIFSensor@@QAAXXZ");
        fn_setcb   set = (fn_setcb)  proc(g_vic, "?SetOnEventCallback@QVICIFSensor@@QAA_NPAVAbstractQVICIFSensorCallback@@@Z");
        fn_reqgnss ask = (fn_reqgnss)proc(g_vic, "?RequestLocDiagInfo@QVICIFSensor@@QBA_N_N@Z");
        return sensor && set && ask && (set(sensor, callback(1, 1, (const void *)move_on)) & 0xff) && (ask(sensor, 1) & 0xff);
    }
    if (what == 2) {
        g_carstat = car_stat();
        fn_setcb add = (fn_setcb)proc(g_vic, "?AddEventCallback@QVICIFCarStat@@QAA_NPBVAbstractQVICIFCarStatCallBack@@@Z");
        fn_init  ask = (fn_init) proc(g_vic, "?RequestDestinationInfomation@QVICIFCarStat@@QBAXXZ");
        if (!g_carstat || !add || !ask || !(add(g_carstat, callback(2, 2, (const void *)arrival_on)) & 0xff)) return 0;
        g_ask_arrival = ask;
        ask(g_carstat);
        return 1;
    }
    void *stat = car_stat();
    void (*notify)(void *, int) = (void (*)(void *, int))proc(g_vic, "?RequestNotificationSetCarStat@QVICIFCarStat@@QBAXW4QVICIF_NOTIFICATION_SET@1@@Z");
    if (!stat || !notify || !take_mileage()) return 0;
    notify(stat, 1);                                     /* 1: on */
    g_navstat = stat;
    g_notify = notify;
    return 1;
}

void ihu_x_unit_again(void)
{
    if (g_ask_power) g_ask_power(g_carsignal);
    if (g_ask_arrival) g_ask_arrival(g_carstat);
}

/* QtArbiter counts who wants the speed: only the first one's 1 makes it ask the navigation, and only the last one's 0 makes it stop. So a
 * second 1 does nothing, and 0 and then 1 asks anew, unless another program wants it too. */
int32_t ihu_x_speed_again(int32_t on)
{
    if (!g_navstat || (on != 0 && on != 1)) return -1;
    g_notify(g_navstat, on);
    return 1;
}

/* ---- src/say.rs: a sound, a text on the driver display, and a message read aloud. ----
 * Read out of the same library, and out of the IVIExtension.dll and QtArbiter.exe of a 3.0. A bool is the low byte. That the library took
 * something says only that it was sent to QtArbiter. */
typedef int (*fn_number)(void *self, int number);

int32_t ihu_x_sound(int32_t type)
{
    static void *ui;
    static fn_number play;
    if (type < 1 || type > 11) return -2;                /* QtArbiter knows no others */
    if (!g_vic) return -1;
    if (!play) {
        ui = made("?GetInstance@QVICIFBuiltInSystemUI@@SAPAV1@XZ", "?Initialize@QVICIFBuiltInSystemUI@@QAAXXZ");
        fn_number f = (fn_number)proc(g_vic, "?RequestPlaySystemSound@QVICIFBuiltInSystemUI@@QBA_NW4QVICIF_SOUND_TYPE@1@@Z");
        if (!ui || !f) return -1;
        play = f;
    }
    return (play(ui, type) & 0xff) != 0;
}

/* A QVICIF_Common_String is handed over by value, but it is a class that copies itself: so the caller makes the copy and what goes into
 * the register or onto the stack is its address. The library reads all five that way. The length counts the final 0, as IVIExtension.dll
 * does it. The library keeps none of them. */
struct Text { const char *text; uint32_t length; };
static_assert(sizeof(Text) == 8, "QVICIF_Common_String");

int32_t ihu_x_now_playing(const char *text)
{
    typedef int (*fn_playing)(void *self, const Text *, const Text *, const Text *, const Text *, const Text *);
    static void *dim;
    static fn_playing set;
    static char room[5][64];                             /* the library copies up to 64 bytes of each for its log */
    if (!g_vic) return -1;
    if (!set) {
        dim = made("?GetInstance@QVICIFBuiltInDIM@@SAPAV1@XZ", "?Initialize@QVICIFBuiltInDIM@@QAAXXZ");
        fn_playing f = (fn_playing)proc(g_vic, "?RequestSetNowPlayingInfo@QVICIFBuiltInDIM@@QBA_NUQVICIF_Common_String@@0000@Z");
        if (!dim || !f) return -1;
        set = f;
    }
    memset(room, 0, sizeof room);
    uint32_t n = 0;
    for (; text && text[n] && n < sizeof room[0] - 1; n++) room[0][n] = text[n];
    /* four lines of text, and the path of a picture */
    Text t[5] = { { room[0], n + 1 }, { room[1], 1 }, { room[2], 1 }, { room[3], 1 }, { room[4], 1 } };
    return (set(dim, &t[0], &t[1], &t[2], &t[3], &t[4]) & 0xff) != 0;
}

/* The speech: a thread of the library's own calls the two. The first also says it if the sound is taken away later, and after the end. */
static int32_t g_speech_started = -1, g_speech_read = -1, g_speech_language = -1;
static void speech_started(void *self, int32_t result) { (void)self; __atomic_store_n(&g_speech_started, result, __ATOMIC_SEQ_CST); }
static void speech_read(void *self, uint32_t sequence, int32_t result)
{
    (void)self; (void)sequence;
    __atomic_store_n(&g_speech_read, result, __ATOMIC_SEQ_CST);
}

static void *g_speech;                                   /* there only if everything below is */
static fn_number g_speech_start;
static int (*g_speech_say)(void *, int, const char *, uint32_t);
static int (*g_speech_end)(void *);

static bool speech_ready(void)
{
    if (g_speech) return true;
    if (!g_vic) return false;
    void *speech = made("?GetInstance@QVICIFBuiltInSpeech@@SAPAV1@XZ", "?Initialize@QVICIFBuiltInSpeech@@QAAXXZ");
    fn_setcb add = (fn_setcb)proc(g_vic, "?AddEventCallback@QVICIFBuiltInSpeech@@QAA_NPBVAbstractQVICIFBuiltInSpeechCallBack@@@Z");
    g_speech_start = (fn_number)proc(g_vic, "?RequestStartTextToSpeech@QVICIFBuiltInSpeech@@QBA_NW4QVICIF_SPEECH_LANGUAGE@QVICIFCommon@@@Z");
    g_speech_say = (int (*)(void *, int, const char *, uint32_t))proc(g_vic, "?RequestReadTextToSpeech@QVICIFBuiltInSpeech@@QBA_NEPBDI@Z");
    g_speech_end = (int (*)(void *))proc(g_vic, "?RequestEndTextToSpeech@QVICIFBuiltInSpeech@@QBA_NXZ");
    if (!speech || !add || !g_speech_start || !g_speech_say || !g_speech_end) return false;
    GnssCb *cb = callback(3, 1, (const void *)speech_started);
    g_unit_vtables[3][2] = (const void *)speech_read;
    if (!(add(speech, cb) & 0xff)) return false;
    g_speech = speech;
    return true;
}

int32_t ihu_x_speech_start(void)
{
    if (!speech_ready()) return -1;
    void *info = made("?GetInstance@QVICIFHUInfo@@SAPAV1@XZ", "?Initialize@QVICIFHUInfo@@QAAXXZ");
    int (*system)(void *) = (int (*)(void *))proc(g_vic, "?RequestGetSystemLanguage@QVICIFHUInfo@@QBA?AW4QVICIF_SYSTEM_LANGUAGE@QVICIFCommon@@XZ");
    fn_number spoken = (fn_number)proc(g_vic, "?RequestGetSpeechLanguage@QVICIFHUInfo@@QBA?AW4QVICIF_SPEECH_LANGUAGE@QVICIFCommon@@W4QVICIF_SYSTEM_LANGUAGE@3@@Z");
    if (!info || !system || !spoken) return -1;
    int now = system(info), language = now == 0xff ? 0xff : spoken(info, now);
    ihu_log(L"[say] language of the unit %d, of the speech %d", now, language);
    if (language < 0 || language >= 0xff) return -3;     /* 0xFF: none */
    g_speech_language = language;
    __atomic_store_n(&g_speech_started, -1, __ATOMIC_SEQ_CST);     /* before it is asked: the answer may come at once */
    __atomic_store_n(&g_speech_read, -1, __ATOMIC_SEQ_CST);
    return (g_speech_start(g_speech, language) & 0xff) != 0;
}

int32_t ihu_x_speech_language(void) { return g_speech_language; }

int32_t ihu_x_speech_read(const char *text, int32_t length)
{
    static uint8_t sequence;
    static char room[1024];
    if (!g_speech) return -1;
    if (!text || length < 1) return 0;
    if (length > (int32_t)sizeof room - 1) return 0;     /* the caller cuts it, at the end of a character */
    memset(room, 0, sizeof room);
    memcpy(room, text, length);
    sequence++;
    return (g_speech_say(g_speech, sequence, room, length + 1) & 0xff) != 0;       /* with the final 0, as IVIExtension.dll does it */
}

int32_t ihu_x_speech_end(void) { return g_speech ? (g_speech_end(g_speech) & 0xff) != 0 : -1; }

int32_t ihu_x_speech_state(int32_t *started, int32_t *read)
{
    *started = __atomic_load_n(&g_speech_started, __ATOMIC_SEQ_CST);
    *read = __atomic_load_n(&g_speech_read, __ATOMIC_SEQ_CST);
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
