// The board's TLS identity (main/tls_identity.c): the key and self-signed certificate it makes,
// read back with mbedTLS, and the fingerprint a person compares. Writes two identities to
// build/tls_{test,other}.{crt,key}.der for the Rust TLS test (companion-rs, tls_board_identities.rs),
// which runs real handshakes with them.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "mbedtls/pk.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"
#include "tls_identity.h"

static int s_checks, s_fails;
#define CHECK(c)                                                                  \
    do {                                                                          \
        s_checks++;                                                               \
        if (!(c)) {                                                               \
            s_fails++;                                                            \
            fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #c); \
        }                                                                         \
    } while (0)

static bool has_dns(const mbedtls_x509_crt *crt, const char *name)
{
    for (const mbedtls_x509_sequence *s = &crt->subject_alt_names; s && s->buf.p; s = s->next) {
        mbedtls_x509_subject_alternative_name san;
        if (mbedtls_x509_parse_subject_alt_name(&s->buf, &san) != 0) continue;
        bool hit = san.type == MBEDTLS_X509_SAN_DNS_NAME && san.san.unstructured_name.len == strlen(name) &&
                   memcmp(san.san.unstructured_name.p, name, strlen(name)) == 0;
        mbedtls_x509_free_subject_alt_name(&san);
        if (hit) return true;
    }
    return false;
}

static void write_file(const char *path, const uint8_t *buf, size_t len)
{
    FILE *f = fopen(path, "wb");
    if (!f || fwrite(buf, 1, len, f) != len) {
        fprintf(stderr, "can't write %s\n", path);
        exit(1);
    }
    fclose(f);
}

static void test_fingerprint_text(void)
{
    // SHA-256 of nothing: e3b0c442 98fc1c14 9afbf4c8 ...
    static const uint8_t empty[32] = {0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4};
    char t[TLS_FP_TEXT_LEN];
    memset(t, 'x', sizeof(t));
    tls_fingerprint_text(empty, t);
    CHECK(strcmp(t, "E3B0 C442 98FC 1C14") == 0);
    CHECK(strlen(t) == TLS_FP_TEXT_LEN - 1);
    uint8_t sum[32];
    CHECK(tls_sha256((const uint8_t *)"", 0, sum) == 0 && memcmp(sum, empty, 11) == 0);
}

static void test_identity(const char *hostname, const char *expect_cn, const char *keep_as)
{
    uint8_t key[TLS_KEY_MAX], crt[TLS_CERT_MAX];
    size_t kl = 0, cl = 0;
    CHECK(tls_identity_make(hostname, key, sizeof(key), &kl, crt, sizeof(crt), &cl) == 0);
    CHECK(kl > 100 && kl <= TLS_KEY_MAX);
    CHECK(cl > 300 && cl <= TLS_CERT_MAX);

    mbedtls_x509_crt c;
    mbedtls_pk_context pk;
    mbedtls_x509_crt_init(&c);
    mbedtls_pk_init(&pk);
    CHECK(mbedtls_x509_crt_parse_der(&c, crt, cl) == 0);
    CHECK(mbedtls_pk_parse_key(&pk, key, kl, NULL, 0) == 0);
    CHECK(mbedtls_pk_check_pair(&c.pk, &pk) == 0);
    CHECK(c.version == 3);
    CHECK(mbedtls_pk_get_bitlen(&c.pk) == 256);

    char dn[128];
    CHECK(mbedtls_x509_dn_gets(dn, sizeof(dn), &c.subject) > 0 && strcmp(dn, expect_cn) == 0);
    CHECK(mbedtls_x509_dn_gets(dn, sizeof(dn), &c.issuer) > 0 && strcmp(dn, expect_cn) == 0);
    char local[80];
    snprintf(local, sizeof(local), "%s.local", expect_cn + 3);
    CHECK(has_dns(&c, local));
    CHECK(has_dns(&c, TLS_SERVER_NAME));
    CHECK(!has_dns(&c, "bureau-board"));
    CHECK(c.valid_from.year == 2026 && c.valid_from.mon == 1 && c.valid_from.day == 1);
    CHECK(c.valid_to.year == 2125 && c.valid_to.mon == 12 && c.valid_to.day == 31);
    CHECK(c.MBEDTLS_PRIVATE(ca_istrue) == 0);   // basicConstraints CA:FALSE
    CHECK(c.serial.len == 16 && (c.serial.p[0] & 0x80) == 0 && c.serial.p[0] != 0);

    // Self-signed: it verifies against itself.
    uint32_t flags = 0;
    CHECK(mbedtls_x509_crt_verify(&c, &c, NULL, TLS_SERVER_NAME, &flags, NULL, NULL) == 0 && flags == 0);
    flags = 0;
    CHECK(mbedtls_x509_crt_verify(&c, &c, NULL, "evil.example", &flags, NULL, NULL) != 0);

    if (keep_as) {
        char path[64];
        snprintf(path, sizeof(path), "build/tls_%s.crt.der", keep_as);
        write_file(path, crt, cl);
        snprintf(path, sizeof(path), "build/tls_%s.key.der", keep_as);
        write_file(path, key, kl);
    }
    mbedtls_pk_free(&pk);
    mbedtls_x509_crt_free(&c);
}

static void test_each_identity_is_new(void)
{
    uint8_t k1[TLS_KEY_MAX], c1[TLS_CERT_MAX], k2[TLS_KEY_MAX], c2[TLS_CERT_MAX];
    size_t kl1, cl1, kl2, cl2;
    CHECK(tls_identity_make("bureau", k1, sizeof(k1), &kl1, c1, sizeof(c1), &cl1) == 0);
    CHECK(tls_identity_make("bureau", k2, sizeof(k2), &kl2, c2, sizeof(c2), &cl2) == 0);
    CHECK(kl1 != kl2 || memcmp(k1, k2, kl1) != 0);
    CHECK(cl1 != cl2 || memcmp(c1, c2, cl1) != 0);
}

static void test_small_buffers_fail(void)
{
    uint8_t key[TLS_KEY_MAX], crt[64];
    size_t kl, cl;
    CHECK(tls_identity_make("bureau", key, sizeof(key), &kl, crt, sizeof(crt), &cl) != 0);
    uint8_t key2[16], crt2[TLS_CERT_MAX];
    CHECK(tls_identity_make("bureau", key2, sizeof(key2), &kl, crt2, sizeof(crt2), &cl) != 0);
}

int main(void)
{
    if (psa_crypto_init() != PSA_SUCCESS) {
        fprintf(stderr, "psa_crypto_init failed\n");
        return 1;
    }
    test_fingerprint_text();
    test_identity("bureau", "CN=bureau", "test");
    test_identity("desk-2", "CN=desk-2", "other");
    test_identity("bad,name=x", "CN=bureau", NULL);   // not a plain hostname: the default name
    test_identity("", "CN=bureau", NULL);
    test_each_identity_is_new();
    test_small_buffers_fail();
    if (s_fails) {
        fprintf(stderr, "tls_identity: %d of %d checks failed\n", s_fails, s_checks);
        return 1;
    }
    printf("tls_identity tests passed (%d checks)\n", s_checks);
    return 0;
}
