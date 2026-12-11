// The board's own TLS identity: an ECDSA P-256 key and a self-signed certificate.
//
// Made once, on the first boot that needs it, and kept in NVS ("bureau": tls_key, tls_crt, both
// DER). The HTTPS server presents it; `bureau pair` saves the certificate and from then on the
// companion trusts that certificate alone (docs/WSS_PLAN.md, decisions 1 to 4). There is no
// certificate authority: the fingerprint shown on the board is how a person checks, at pairing,
// that the computer saw this board and not something in between.
//
// The certificate's dates are fixed (TLS_NOT_BEFORE..TLS_NOT_AFTER), never read from the clock:
// the board has no clock chip and may make it before SNTP has answered. Its names are
// DNS:<hostname>.local and the fixed DNS:TLS_SERVER_NAME, which the companion checks whatever
// address it connected to (the board's IP comes from DHCP).
//
// tls_identity_make() and tls_fingerprint_text() also build on the host (TLS_IDENTITY_HOST_TEST,
// firmware/tests/test_tls_identity.c); the rest is the board's storage.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define TLS_SERVER_NAME "bureau-board.invalid"   // in every board's certificate; see above
#define TLS_NOT_BEFORE  "20260101000000"
#define TLS_NOT_AFTER   "21251231235959"
#define TLS_KEY_MAX     200    // a P-256 key in DER is about 121 bytes
#define TLS_CERT_MAX    1024   // the certificate in DER is about 500
#define TLS_FP_BYTES    8      // how much of the SHA-256 a person compares
#define TLS_FP_TEXT_LEN 20     // "AB12 CD34 EF56 7890" and its 0

// The first TLS_FP_BYTES of a certificate's SHA-256 as four groups of four upper-case hex digits.
void tls_fingerprint_text(const uint8_t sha256[32], char out[TLS_FP_TEXT_LEN]);

// A new key and self-signed certificate for `hostname` (the board's mDNS name, without
// ".local"), both DER, written to the start of each buffer. 0 on success, else an mbedTLS / PSA
// error. Needs psa_crypto_init() to work (it calls it).
int tls_identity_make(const char *hostname, uint8_t *key, size_t key_cap, size_t *key_len,
                      uint8_t *crt, size_t crt_cap, size_t *crt_len);

// SHA-256 of `der`. 0 on success.
int tls_sha256(const uint8_t *der, size_t len, uint8_t out[32]);

#ifndef TLS_IDENTITY_HOST_TEST
// Loads the identity from NVS, or makes and saves one. Call once at start, after nvs_flash_init()
// and after Wi-Fi has started (the RNG is only truly random with the radio on), before the web
// server starts. False: no identity (the HTTPS server then doesn't start).
bool tls_identity_init(void);

// The certificate and key (DER), or NULL before / without tls_identity_init(). Never change
// while the board runs: a new identity takes a restart.
const uint8_t *tls_identity_cert(size_t *len);
const uint8_t *tls_identity_key(size_t *len);

// The certificate's fingerprint as tls_fingerprint_text() writes it; "" without an identity.
const char *tls_identity_fingerprint(void);

// Erases the saved identity, then forgets the paired credentials. On success, the caller
// restarts to create a new identity. On failure the saved identity may be half erased and
// pairing is off until the board restarts; paired computers are forgotten only once it is gone.
bool tls_identity_renew(void);
// Pairing needs a saved identity and a usable fingerprint.
bool tls_identity_pairing_ready(void);
#endif
