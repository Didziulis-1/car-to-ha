/* SPDX-License-Identifier: GPL-3.0-only
 * tls-live.c - host/tls.c on a PC, against a real server: tls-live NAME [PATH]. Asks for a page, without a token. */
#define _GNU_SOURCE
#include "../host/tls.h"
#include <netdb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <time.h>
#include <unistd.h>
void *tls_alloc(size_t n) { return calloc(1, n); }
void tls_free(void *p) { free(p); }
int tls_random(void *b, unsigned n) { return getrandom(b, n, 0) == (ssize_t)n; }
void tls_clock(uint32_t *d, uint32_t *s) { time_t t = time(0); *d = (uint32_t)(t / 86400) + 719528; *s = (uint32_t)(t % 86400); }
static int rd(void *a, unsigned char *b, size_t n) { ssize_t r = read(*(int *)a, b, n); return r > 0 ? (int)r : -1; }
static int wr(void *a, const unsigned char *b, size_t n) { ssize_t r = write(*(int *)a, b, n); return r > 0 ? (int)r : -1; }
int main(int c, char **v)
{
  struct addrinfo *ai, h = { .ai_family = AF_INET, .ai_socktype = SOCK_STREAM };
  char b[2048];
  int s, why, n;
  if (c < 2 || getaddrinfo(v[1], "443", &h, &ai)) return 2;
  s = socket(AF_INET, SOCK_STREAM, 0);
  if (connect(s, ai->ai_addr, ai->ai_addrlen)) return 2;
  void *t = host_tls_open(v[1], rd, wr, &s, &why);
  if (!t) { printf("%s: refused, error %d\n", v[1], why); return 1; }
  n = snprintf(b, sizeof b, "GET %s HTTP/1.1\r\nHost: %s\r\nUser-Agent: CarToHA\r\nAccept: */*\r\nConnection: close\r\n\r\n", c > 2 ? v[2] : "/", v[1]);
  if (!host_tls_write(t, b, (unsigned)n) || (n = host_tls_read(t, b, sizeof b - 1)) <= 0) { printf("%s: error %d\n", v[1], host_tls_error(t)); return 1; }
  b[n] = 0;
  *strchr(b, '\r') = 0;
  printf("%s: good certificate, %s\n", v[1], b);
  host_tls_close(t);
  return 0;
}
