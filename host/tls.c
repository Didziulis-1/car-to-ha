/* SPDX-License-Identifier: GPL-3.0-only
 *
 * tls.c - https, on BearSSL (third_party/bearssl, MIT). TLS 1.2 with a fresh key per connection only, and the server
 * has to show a certificate for its name from one of the authorities of roots.h. There is no way to switch that off.
 * For src/http.rs, on its second thread; the bytes go through the two functions it gives. */
#include "tls.h"
#include "bearssl.h"
#include "roots.h"
#include <string.h>

typedef struct {
  br_ssl_client_context client;
  br_x509_minimal_context x509;
  br_sslio_context io;
  unsigned char room[BR_SSL_BUFSIZE_BIDI];
} tls;

static const uint16_t suites[] = {                     /* the processor has no AES of its own: ChaCha20 first */
  BR_TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256, BR_TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
  BR_TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, BR_TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
  BR_TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384, BR_TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
};

void *host_tls_open(const char *name, tls_read_fn read, tls_write_fn write, void *arg, int *why)
{
  unsigned char seed[48];
  uint32_t days, seconds;
  tls *t;
  *why = BR_ERR_NO_RANDOM;                             /* without good random numbers: no connection */
  if (!tls_random(seed, sizeof seed)) return 0;
  t = tls_alloc(sizeof *t);
  if (!t) return 0;
  br_ssl_client_init_full(&t->client, &t->x509, ROOTS, ROOTS_NUM);
  br_ssl_engine_set_versions(&t->client.eng, BR_TLS12, BR_TLS12);
  br_ssl_engine_set_suites(&t->client.eng, suites, sizeof suites / sizeof *suites);
  br_x509_minimal_set_hash(&t->x509, br_md5_ID, 0);    /* no certificate that is signed with these */
  br_x509_minimal_set_hash(&t->x509, br_sha1_ID, 0);
  tls_clock(&days, &seconds);
  br_x509_minimal_set_time(&t->x509, days, seconds);
  br_ssl_engine_set_buffer(&t->client.eng, t->room, sizeof t->room, 1);
  br_ssl_engine_inject_entropy(&t->client.eng, seed, sizeof seed);
  memset(seed, 0, sizeof seed);
  if (br_ssl_client_reset(&t->client, name, 0)) {
    br_sslio_init(&t->io, &t->client.eng, read, arg, write, arg);
    if (!br_sslio_flush(&t->io) && (br_ssl_engine_current_state(&t->client.eng) & BR_SSL_SENDAPP)) { *why = 0; return t; }
  }
  *why = br_ssl_engine_last_error(&t->client.eng);
  if (!*why) *why = BR_ERR_IO;
  host_tls_close(t);
  return 0;
}

int host_tls_write(void *p, const void *bytes, unsigned n)
{
  tls *t = p;
  return !br_sslio_write_all(&t->io, bytes, n) && !br_sslio_flush(&t->io);
}

int host_tls_read(void *p, void *bytes, unsigned n)
{
  tls *t = p;
  int got = br_sslio_read(&t->io, bytes, n);
  return got > 0 ? got : br_ssl_engine_last_error(&t->client.eng) ? -1 : 0;
}

int host_tls_error(void *p) { return br_ssl_engine_last_error(&((tls *)p)->client.eng); }

/* No goodbye to the server: it would mean waiting for its answer. An answer is only believed whole (src/http.rs). */
void host_tls_close(void *p)
{
  volatile unsigned char *b = p;
  size_t i;
  for (i = 0; i < sizeof(tls); i++) b[i] = 0;          /* the keys, and the token on its way out */
  tls_free(p);
}
