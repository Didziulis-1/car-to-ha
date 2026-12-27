/* SPDX-License-Identifier: GPL-3.0-only
 * tls_ihu.c - what tls.c needs of the unit */
#include <ihu/ihu.h>
#include "tls.h"

void *tls_alloc(size_t n) { return ihu_alloc(n); }
void tls_free(void *p) { ihu_free(p); }

int tls_random(void *bytes, unsigned n)
{
  HANDLE core = LoadLibraryW(L"coredll.dll");
  BOOL (*generate)(DWORD, BYTE *) = core ? (BOOL (*)(DWORD, BYTE *))GetProcAddressW(core, L"CeGenRandom") : 0;
  return generate && generate(n, bytes);
}

void tls_clock(uint32_t *days, uint32_t *seconds)
{
  struct { WORD year, month, weekday, day, hour, minute, second, ms; } t = { 0 };
  static const WORD before[12] = { 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334 };
  HANDLE core = LoadLibraryW(L"coredll.dll");
  void (*get)(void *) = core ? (void (*)(void *))GetProcAddressW(core, L"GetSystemTime") : 0;
  if (get) get(&t);
  if (t.month < 1 || t.month > 12) t.month = 1;        /* no clock: the year 0, for which no certificate is good */
  uint32_t y = t.year, past = y ? y - 1 : 0;
  *days = y * 365 + (y ? past / 4 - past / 100 + past / 400 + 1 : 0) + before[t.month - 1] + (t.day ? t.day - 1u : 0);
  if (t.month > 2 && !(y % 4) && (y % 100 || !(y % 400))) ++*days;
  *seconds = t.hour * 3600u + t.minute * 60u + t.second;
}
