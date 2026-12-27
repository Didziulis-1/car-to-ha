/* SPDX-License-Identifier: GPL-3.0-only */
#pragma once
#include <stddef.h>
#include <stdint.h>
typedef int (*tls_read_fn)(void *arg, unsigned char *bytes, size_t n);         /* bytes got, at least 1, or -1 */
typedef int (*tls_write_fn)(void *arg, const unsigned char *bytes, size_t n);
void *host_tls_open(const char *name, tls_read_fn read, tls_write_fn write, void *arg, int *why);  /* or 0, and BearSSL's error */
int host_tls_write(void *t, const void *bytes, unsigned n);    /* 1 if all of it is sent */
int host_tls_read(void *t, void *bytes, unsigned n);           /* bytes, 0 the server has closed, -1 error */
int host_tls_error(void *t);
void host_tls_close(void *t);
/* from the unit: tls_ihu.c; tests/tls-live.c has its own */
int tls_random(void *bytes, unsigned n);                       /* 1 ok */
void tls_clock(uint32_t *days, uint32_t *seconds);             /* days since 1 January of the year 0, UTC */
void *tls_alloc(size_t n);                                     /* zeroed */
void tls_free(void *p);
