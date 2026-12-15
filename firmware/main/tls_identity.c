// The board's TLS identity: see tls_identity.h. The first half builds on the host too.
#include "tls_identity.h"

#include <stdio.h>
#include <string.h>

#include "mbedtls/md.h"
#include "mbedtls/pk.h"
#include "mbedtls/x509_crt.h"
#include "psa/crypto.h"

void tls_fingerprint_text(const uint8_t sha256[32], char out[TLS_FP_TEXT_LEN])
{
    static const char HEX[] = "0123456789ABCDEF";
    size_t o = 0;
    for (int i = 0; i < TLS_FP_BYTES; i++) {
        if (i > 0 && i % 2 == 0) out[o++] = ' ';
        out[o++] = HEX[sha256[i] >> 4];
        out[o++] = HEX[sha256[i] & 15];
    }
    out[o] = 0;
}

int tls_sha256(const uint8_t *der, size_t len, uint8_t out[32])
{
    size_t got = 0;
    if (psa_crypto_init() != PSA_SUCCESS) return -1;
    psa_status_t st = psa_hash_compute(PSA_ALG_SHA_256, der, len, out, 32, &got);
    return st != PSA_SUCCESS ? (int)st : got == 32 ? 0 : -1;
}

// A hostname that is safe inside "CN=..." (mbedTLS parses that string): letters, digits, '-'.
static bool plain_name(const char *s)
{
    if (!s || !*s || strlen(s) > 63) return false;
    for (; *s; s++) {
        char c = *s;
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-')) return false;
    }
    return true;
}

// mbedTLS writes DER at the end of the buffer and returns its length: move it to the start.
static int to_front(uint8_t *buf, size_t cap, int n, size_t *len)
{
    if (n <= 0) return n == 0 ? -1 : n;
    memmove(buf, buf + cap - (size_t)n, (size_t)n);
    *len = (size_t)n;
    return 0;
}

int tls_identity_make(const char *hostname, uint8_t *key, size_t key_cap, size_t *key_len,
                      uint8_t *crt, size_t crt_cap, size_t *crt_len)
{
    if (!plain_name(hostname)) hostname = "bureau";
    char subject[80], local[72];
    snprintf(subject, sizeof(subject), "CN=%s", hostname);
    snprintf(local, sizeof(local), "%s.local", hostname);

    psa_key_attributes_t attr = PSA_KEY_ATTRIBUTES_INIT;
    psa_set_key_type(&attr, PSA_KEY_TYPE_ECC_KEY_PAIR(PSA_ECC_FAMILY_SECP_R1));
    psa_set_key_bits(&attr, 256);
    psa_set_key_usage_flags(&attr, PSA_KEY_USAGE_SIGN_HASH | PSA_KEY_USAGE_SIGN_MESSAGE | PSA_KEY_USAGE_EXPORT);
    psa_set_key_algorithm(&attr, PSA_ALG_ECDSA(PSA_ALG_SHA_256));
    mbedtls_svc_key_id_t id = MBEDTLS_SVC_KEY_ID_INIT;
    mbedtls_pk_context pk;
    mbedtls_x509write_cert w;
    mbedtls_pk_init(&pk);
    mbedtls_x509write_crt_init(&w);

    // Two names: <hostname>.local, and the fixed one the companion checks.
    mbedtls_x509_san_list fixed = {0}, mdns = {0};
    mdns.node.type = MBEDTLS_X509_SAN_DNS_NAME;
    mdns.node.san.unstructured_name.p = (unsigned char *)local;
    mdns.node.san.unstructured_name.len = strlen(local);
    mdns.next = &fixed;
    fixed.node.type = MBEDTLS_X509_SAN_DNS_NAME;
    fixed.node.san.unstructured_name.p = (unsigned char *)TLS_SERVER_NAME;
    fixed.node.san.unstructured_name.len = strlen(TLS_SERVER_NAME);

    uint8_t serial[16];
    int ret = (int)psa_crypto_init();
    if (ret == PSA_SUCCESS) ret = (int)psa_generate_key(&attr, &id);
    if (ret == PSA_SUCCESS) ret = mbedtls_pk_copy_from_psa(id, &pk);
    if (ret == 0) ret = (int)psa_generate_random(serial, sizeof(serial));
    if (ret == 0) {
        serial[0] = (uint8_t)((serial[0] & 0x3f) | 0x40);   // positive, and no leading zero byte
        mbedtls_x509write_crt_set_version(&w, MBEDTLS_X509_CRT_VERSION_3);
        mbedtls_x509write_crt_set_md_alg(&w, MBEDTLS_MD_SHA256);
        mbedtls_x509write_crt_set_subject_key(&w, &pk);
        mbedtls_x509write_crt_set_issuer_key(&w, &pk);   // self-signed
        ret = mbedtls_x509write_crt_set_serial_raw(&w, serial, sizeof(serial));
    }
    if (ret == 0) ret = mbedtls_x509write_crt_set_subject_name(&w, subject);
    if (ret == 0) ret = mbedtls_x509write_crt_set_issuer_name(&w, subject);
    if (ret == 0) ret = mbedtls_x509write_crt_set_validity(&w, TLS_NOT_BEFORE, TLS_NOT_AFTER);
    if (ret == 0) ret = mbedtls_x509write_crt_set_basic_constraints(&w, 0, -1);
    if (ret == 0) ret = mbedtls_x509write_crt_set_key_usage(&w, MBEDTLS_X509_KU_DIGITAL_SIGNATURE);
    if (ret == 0) ret = mbedtls_x509write_crt_set_subject_alternative_name(&w, &mdns);
    if (ret == 0) ret = to_front(crt, crt_cap, mbedtls_x509write_crt_der(&w, crt, crt_cap), crt_len);
    if (ret == 0) ret = to_front(key, key_cap, mbedtls_pk_write_key_der(&pk, key, key_cap), key_len);

    mbedtls_x509write_crt_free(&w);
    mbedtls_pk_free(&pk);
    psa_destroy_key(id);
    return ret;
}

#ifndef TLS_IDENTITY_HOST_TEST
// ---- on the board -----------------------------------------------------------------------------
#include "esp_log.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "pair.h"
#include "esp_timer.h"
#include "nvs.h"
#include "sdkconfig.h"

static const char *TAG = "tls";

// Written once by tls_identity_init() (before the web server exists), read-only afterwards.
static uint8_t s_key[TLS_KEY_MAX], s_crt[TLS_CERT_MAX];
static size_t s_key_len, s_crt_len;
static char s_fp[TLS_FP_TEXT_LEN];
static bool s_persisted;

static bool load(void)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return false;
    size_t kl = sizeof(s_key), cl = sizeof(s_crt);
    bool ok = nvs_get_blob(h, "tls_key", s_key, &kl) == ESP_OK && nvs_get_blob(h, "tls_crt", s_crt, &cl) == ESP_OK &&
              kl > 0 && cl > 0;
    nvs_close(h);
    if (!ok) return false;
    // Only use what still parses as a matching pair: a damaged blob means a new identity.
    mbedtls_pk_context pk;
    mbedtls_x509_crt crt;
    mbedtls_pk_init(&pk);
    mbedtls_x509_crt_init(&crt);
    ok = mbedtls_pk_parse_key(&pk, s_key, kl, NULL, 0) == 0 && mbedtls_x509_crt_parse_der(&crt, s_crt, cl) == 0 &&
         mbedtls_pk_check_pair(&crt.pk, &pk) == 0;
    mbedtls_x509_crt_free(&crt);
    mbedtls_pk_free(&pk);
    if (!ok) {
        ESP_LOGW(TAG, "saved identity doesn't parse: making a new one");
        return false;
    }
    s_key_len = kl;
    s_crt_len = cl;
    return true;
}

// Written once per identity: at the first start, or after tls_identity_renew() and its restart.
static bool save(void)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) return false;
    bool ok = nvs_set_blob(h, "tls_key", s_key, s_key_len) == ESP_OK &&
              nvs_set_blob(h, "tls_crt", s_crt, s_crt_len) == ESP_OK && nvs_commit(h) == ESP_OK;
    nvs_close(h);
    return ok;
}

bool tls_identity_init(void)
{
    s_persisted = load();
    if (!s_persisted) {
        hub_memzero(s_key, sizeof(s_key));
        int64_t t0 = esp_timer_get_time();
        int ret = tls_identity_make(CONFIG_BUREAU_HOSTNAME, s_key, sizeof(s_key), &s_key_len, s_crt, sizeof(s_crt),
                                    &s_crt_len);
        if (ret != 0) {
            ESP_LOGE(TAG, "couldn't make an identity (%d): no HTTPS", ret);
            hub_memzero(s_key, sizeof(s_key));
            s_key_len = s_crt_len = 0;
            return false;
        }
        ESP_LOGI(TAG, "new identity in %lld ms (key %u B, certificate %u B)", (esp_timer_get_time() - t0) / 1000,
                 (unsigned)s_key_len, (unsigned)s_crt_len);
        s_persisted = save();
        if (!s_persisted) ESP_LOGE(TAG, "identity not saved: pairing disabled");
    }
    uint8_t sum[32];
    if (tls_sha256(s_crt, s_crt_len, sum) == 0) {
        tls_fingerprint_text(sum, s_fp);
        ESP_LOGI(TAG, "certificate fingerprint %s", s_fp);   // public, like the certificate itself
    } else {
        ESP_LOGE(TAG, "could not compute certificate fingerprint: pairing disabled");
    }
    return true;
}

const uint8_t *tls_identity_cert(size_t *len)
{
    *len = s_crt_len;
    return s_crt_len ? s_crt : NULL;
}

const uint8_t *tls_identity_key(size_t *len)
{
    *len = s_key_len;
    return s_key_len ? s_key : NULL;
}

const char *tls_identity_fingerprint(void) { return s_fp; }

bool tls_identity_pairing_ready(void)
{
    return __atomic_load_n(&s_persisted, __ATOMIC_ACQUIRE) && s_fp[0];
}

bool tls_identity_renew(void)
{
    // The saved identity goes first: if it can't be erased, the paired computers are kept (they
    // still trust the certificate being served) rather than left unpaired with the old one.
    // If the erase works but forgetting them can't be saved, false: they are denied all the same,
    // pair.c goes on trying to save that, and pairing stays off until a restart.
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) return false;  // nothing changed
    esp_err_t key = nvs_erase_key(h, "tls_key");
    esp_err_t crt = nvs_erase_key(h, "tls_crt");
    bool erased = (key == ESP_OK || key == ESP_ERR_NVS_NOT_FOUND) &&
                  (crt == ESP_OK || crt == ESP_ERR_NVS_NOT_FOUND) && nvs_commit(h) == ESP_OK;
    nvs_close(h);
    // From here what is saved may no longer be what is served (half erased, or gone): no new
    // pairing until the restart makes and saves a new identity.
    __atomic_store_n(&s_persisted, false, __ATOMIC_RELEASE);
    bool forgotten = erased && pair_forget_all();
    hub_server_revalidate();
    return forgotten;
}
#endif
