/* SPDX-License-Identifier: GPL-3.0-only
 *
 * permit.cpp - leave to go onto the network. The unit's firewall refuses an app's connections (error 10013) until the
 * destination is known. src/lib.rs asks here only after such a refusal, one way after the other, the mildest first:
 *   1, 2  the address is registered with the unit's own network framework, QVICIFStreamCore, as the unit's apps do:
 *         1 in the form that was seen to work in a car, 2 with Home Assistant's own port
 *   3     firewall rules for this host's addresses and port. They end with the program, and nothing of them stays behind
 * The order of the framework's calls: Homebrew's docs/network-requirements.md. The rule: firewall.c of Android Auto+
 * (aaayd, GPL 3.0), here with the address as a condition too. All of it on the thread of the window. */
#include <ihu/ihu.h>
#include <stddef.h>
#include <stdint.h>
#include "host.h"

template <class F> static void find(F &to, HANDLE dll, const wchar_t *name) { to = dll ? (F)GetProcAddressW(dll, name) : 0; }

/* ---- 1 and 2: the unit's framework ---- */

struct Text { const char *p; unsigned n; };            /* QVICIF_Common_String, handed over by address */
static struct {
  void *(*instance)();
  int (*set_on)(void *, void *callback, unsigned short);
  int (*set_off)(void *);
  int (*connect)(void *, Text *url, unsigned short, int, Text *);
  int (*control)(void *, int what);                    /* 0 start, 1 stop */
} core;
static void *held;                                     /* the framework's object, while something is registered */

static void nothing(void *) {}
static void answer(void *, int status, const void *, unsigned) { ihu_log(L"[net] the framework answers: %d (0 is good)", status); }
static const void *const callback_table[8] = { (void *)nothing, (void *)nothing, (void *)answer, (void *)nothing, (void *)nothing, (void *)nothing, (void *)nothing, (void *)nothing };
static struct { const void *const *table; } callback = { callback_table };

static unsigned put(char *d, unsigned at, unsigned cap, const char *s) { while (*s && at + 1 < cap) d[at++] = *s++; d[at] = 0; return at; }

extern "C" void host_permit_release(void)
{
  if (!held) return;
  core.control(held, 1);
  core.set_off(held);
  held = 0;
}

static int register_with_unit(const char *host, int port, bool https)
{
  static bool looked;
  if (!looked) {
    looked = true;
    HANDLE d = LoadLibraryW(L"QtVictoriaIF.dll");
    find(core.instance, d, L"?GetInstance@QVICIFStreamCore@@SAPAV1@XZ");
    find(core.set_on, d, L"?SetOnEventCallback@QVICIFStreamCore@@QAA_NPAVAbstractQVICIFStreamCoreCallback@@G@Z");
    find(core.set_off, d, L"?SetOffEventCallback@QVICIFStreamCore@@QAA_NXZ");
    find(core.connect, d, L"?RequestStreamConnection@QVICIFStreamCore@@QBA?AW4QVICIF_RES_TYPE@1@UQVICIF_Common_String@@GW4QVICIF_STREAM_TYPE@1@0@Z");
    find(core.control, d, L"?RequestStreamControl@QVICIFStreamCore@@QBA?AW4QVICIF_RES_TYPE@1@W4QVICIF_CONTROL_TYPE@1@@Z");
  }
  if (!core.instance || !core.set_on || !core.set_off || !core.connect || !core.control) { ihu_log(L"[net] this unit has no StreamCore"); return 0; }
  host_permit_release();
  static char url[320];                                /* who knows how long the framework looks at it */
  char number[8];
  int i = 7;
  number[i] = 0;
  for (unsigned v = (unsigned)port; i > 0 && (v || i == 7); v /= 10) number[--i] = (char)('0' + v % 10);
  unsigned n = put(url, 0, sizeof url, https ? "https://" : "http://");
  n = put(url, n, sizeof url, host);
  n = put(url, n, sizeof url, ":");
  n = put(url, n, sizeof url, number + i);
  n = put(url, n, sizeof url, "/");
  void *o = core.instance();
  if (!o || !(core.set_on(o, &callback, 100) & 0xff)) { ihu_log(L"[net] the framework is not to be had"); return 0; }
  held = o;
  static Text u, none = { "", 0 };
  u.p = url; u.n = n;
  int asked = core.connect(o, &u, 1, 0, &none), started = asked == 1 ? core.control(o, 0) : 0;
  ihu_log(L"[net] the address is registered with the unit: %d %d (1 is good)", asked, started);
  if (asked == 1 && started == 1) return 1;
  host_permit_release();
  return 0;
}

/* ---- 3: the rule ---- */

struct Guid { uint32_t a; uint16_t b, c; uint8_t d[8]; };
struct Value { uint32_t type; union { uint32_t u; const void *p; }; };        /* 1 uint8, 2 uint16, 3 uint32, 4 pointer to uint64 */
struct Condition { Guid field; uint32_t match; Value value; };                /* match 0: equal */
struct Filter {
  Guid key; const wchar_t *name, *text; uint32_t flags; const void *provider; uint32_t blob[2];
  Guid layer, sublayer; Value weight; uint32_t nconds; Condition *conds; uint32_t action; Guid callout;
  uint32_t pad, context[4]; void *reserved; uint32_t pad2, id[2]; Value effective;
};
struct Sublayer { Guid key; const wchar_t *name, *text; uint32_t flags; const void *provider; uint32_t blob[2]; uint16_t weight, pad; };
struct Session { Guid key; const wchar_t *name, *text; uint32_t flags, wait, pid; const void *sid; const wchar_t *user; int kernel; };
static_assert(sizeof(Condition) == 28 && sizeof(Filter) == 152 && sizeof(Sublayer) == 44 && sizeof(Session) == 48, "fwpmtypes.h, 32 bits");
static_assert(offsetof(Filter, weight) == 72 && offsetof(Filter, action) == 88 && offsetof(Filter, id) == 136, "fwpmtypes.h, 32 bits");

static const Guid CONNECT_V4 = { 0xc38d57d1, 0x05a7, 0x4c33, { 0x90, 0x4f, 0x7f, 0xbc, 0xee, 0xe6, 0x0e, 0x82 } };
static const Guid PROTOCOL = { 0x3971ef2b, 0x623e, 0x4f9a, { 0x8c, 0xb1, 0x6e, 0x79, 0xb8, 0x06, 0xb9, 0xa7 } };
static const Guid REMOTE_PORT = { 0xc35a604d, 0xd22b, 0x4e1a, { 0x91, 0xb4, 0x68, 0xf6, 0x74, 0xee, 0x67, 0x4b } };
static const Guid REMOTE_ADDRESS = { 0xb235ae9a, 0x1d64, 0x49b8, { 0xa4, 0x4c, 0x5f, 0xf3, 0xd9, 0x09, 0x50, 0x45 } };
static const Guid CAR = { 0x7e1fa2c4, 0x36b8, 0x4d0f, { 0x9a, 0x53, 0x48, 0x41, 0x33, 0x30, 0x01, 0xe7 } };
static const Guid OURS = { 0x7e1fa2c4, 0x36b8, 0x4d0f, { 0x9a, 0x53, 0x48, 0x41, 0x33, 0x30, 0x00, 0xe7 } };     /* every app needs its own */

static bool at_home(uint32_t ip) { return ip >> 24 == 10 || ip >> 16 == 0xC0A8 || ip >> 20 == 0xAC1; }

static bool in_car(uint32_t ip) { return ip >> 17 == 0x6309; }      /* 198.18.0.0/15 */
static HANDLE for_home, for_car;                       /* open: the rules are in force */

static DWORD (*close_it)(HANDLE);
static void end_rules(HANDLE &engine) { if (engine && close_it) close_it(engine); engine = 0; }

/* For these addresses and this port, nothing else. */
static int rules(HANDLE &engine, const Guid &own, int port, const uint32_t *ips, int n)
{
  DWORD (*open_it)(const wchar_t *, uint32_t, void *, const void *, HANDLE *);
  DWORD (*add_layer)(HANDLE, const Sublayer *, void *);
  DWORD (*add_rule)(HANDLE, const Filter *, void *, void *);
  static const uint32_t high[2] = { 0xffffffffu, 0xffffffffu };
  static Session session;
  static Sublayer layer;
  static Filter filter;
  static Condition when[3];
  uint32_t id[2] = { 0, 0 };
  HANDLE d = LoadLibraryW(L"fwpuclnt.dll");
  find(open_it, d, L"FwpmEngineOpen0"); find(close_it, d, L"FwpmEngineClose0");
  find(add_layer, d, L"FwpmSubLayerAdd0"); find(add_rule, d, L"FwpmFilterAdd0");
  if (!open_it || !close_it || !add_layer || !add_rule) { ihu_log(L"[net] the firewall is not to be had"); return 0; }
  end_rules(engine);                                   /* the rule before, for another address */
  static const wchar_t name[] = L"Car to HA";
  memset(&session, 0, sizeof session); memset(&layer, 0, sizeof layer); memset(&filter, 0, sizeof filter); memset(when, 0, sizeof when);
  session.name = session.text = name; session.flags = 1;       /* dynamic: gone with the program */
  DWORD e = open_it(0, 10, 0, &session, &engine);
  if (e) { engine = 0; ihu_log(L"[net] the firewall cannot be spoken to: %x", e); return 0; }
  layer.key = own; layer.name = layer.text = name; layer.weight = 0xffff;
  e = add_layer(engine, &layer, 0);
  if (e == 0x80320009u) e = 0;                         /* there already */
  if (!e) {
    when[0].field = PROTOCOL; when[0].value.type = 1; when[0].value.u = 6;
    when[1].field = REMOTE_PORT; when[1].value.type = 2; when[1].value.u = (uint32_t)port;
    when[2].field = REMOTE_ADDRESS; when[2].value.type = 3;
    filter.name = filter.text = name;
    filter.flags = 8;                                  /* without it a block of the unit's own wins */
    filter.layer = CONNECT_V4; filter.sublayer = own;
    filter.weight.type = 4; filter.weight.p = high;
    filter.nconds = 3; filter.conds = when;
    filter.action = 0x1002;                            /* permit */
    for (int i = 0; i < n && !e; i++) {
      when[2].value.u = ips[i];
      e = add_rule(engine, &filter, 0, id);
    }
  }
  ihu_log(L"[net] rules for %s addresses (%d) and port: %x (0 is good)", &engine == &for_car ? L"the car's own" : L"Home Assistant's", n, e);
  if (e) end_rules(engine);
  return !e;
}

/* Out on the internet only where the connection is encrypted. */
static int rule(int port, bool tls, const uint32_t *ips, int n)
{
  uint32_t good[8];
  int m = 0;
  for (int i = 0; i < n && m < 8; i++) if (ips[i] && (tls || at_home(ips[i]))) good[m++] = ips[i];
  if (!m) { ihu_log(L"[net] no rule: http is for a home network only"); return 0; }
  return rules(for_home, OURS, port, good, m);
}

/* For "Check car" (src/gateway.rs), only while it runs: the way to the car's own gateway. Home Assistant's rules stay as they are. */
extern "C" int host_car_permit(int port, const uint32_t *ips, int n)
{
  if (!n) { end_rules(for_car); return 1; }
  for (int i = 0; i < n; i++) if (!in_car(ips[i])) return 0;
  return rules(for_car, CAR, port, ips, n);
}

/* ---- the unit's networks: GetAdaptersInfo. Offsets of IP_ADAPTER_INFO, iptypes.h, 32 bits ---- */

static uint32_t dotted(const char *s)
{
  uint32_t ip = 0, part = 0;
  for (int i = 0; i < 16 && s[i]; i++) if (s[i] == '.') { ip = ip << 8 | part; part = 0; } else part = part * 10 + (uint32_t)(s[i] - '0');
  return ip << 8 | (part & 255);
}
extern "C" int host_networks(uint32_t *out, int most)
{
  static uint8_t buf[16384] __attribute__((aligned(8)));
  DWORD (*get)(void *, DWORD *);
  DWORD size = sizeof buf;
  find(get, LoadLibraryW(L"iphlpapi.dll"), L"GetAdaptersInfo");
  DWORD e = get ? get(buf, &size) : 1;
  if (e) { ihu_log(L"[net] the unit does not tell its networks: %u", e); return -1; }
  int n = 0;
  for (const uint8_t *a = buf; a && n < most; a = *(const uint8_t *const *)a, n++) {
    out[3 * n] = dotted((const char *)a + 432);
    out[3 * n + 1] = dotted((const char *)a + 448);
    out[3 * n + 2] = dotted((const char *)a + 472);
  }
  return n;
}

/* 1: done, and after two seconds a connection may be tried. 0: this way is not to be had here. No address is ever logged.
 * ips: what the host's name stood for, or the address itself. What 1 or 2 have registered stays while 3 is tried: a car
 * was seen to let all of a name's addresses through only with both (Homebrew's docs/network-requirements.md). */
extern "C" int host_permit(int way, const char *host, int port, int tls, const uint32_t *ips, int n)
{
  if (way == 3) return rule(port, tls != 0, ips, n);
  if (way == 1) return register_with_unit(host, 443, true);
  return tls && port == 443 ? 0 : register_with_unit(host, port, tls != 0);      /* 0: the same as way 1 */
}
