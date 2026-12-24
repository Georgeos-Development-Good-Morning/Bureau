// Interrupt the changes to NVS between revocation and key rotation, then boot again.
#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "nvs.h"
#include "pair.h"
#include "pair_store.h"

static bool tokens, key, cert, bound, fail_forget, fail_commit, fail_read;
static uint8_t binding[32];
static int commits;

esp_err_t nvs_open(const char *ns, int mode, nvs_handle_t *h)
{
    *h = 1;
    return ESP_OK;
}
void nvs_close(nvs_handle_t h) { }
esp_err_t nvs_get_blob(nvs_handle_t h, const char *name, void *out, size_t *len)
{
    assert(strcmp(name, "paired_cert") == 0 && *len == sizeof(binding));
    if (fail_read) return ESP_FAIL;
    if (!bound) return ESP_ERR_NVS_NOT_FOUND;
    memcpy(out, binding, *len);
    return ESP_OK;
}
esp_err_t nvs_set_blob(nvs_handle_t h, const char *name, const void *data, size_t len)
{
    assert(strcmp(name, "paired_cert") == 0 && len == sizeof(binding));
    memcpy(binding, data, len);
    bound = true;
    return ESP_OK;
}
esp_err_t nvs_commit(nvs_handle_t h)
{
    commits++;
    return fail_commit ? ESP_FAIL : ESP_OK;
}
esp_err_t nvs_erase_key(nvs_handle_t h, const char *name)
{
    if (strcmp(name, "paired") == 0) tokens = false;
    else {
        assert(!tokens);
        if (strcmp(name, "tls_key") == 0) key = false;
        else if (strcmp(name, "tls_crt") == 0) cert = false;
        else assert(false);
    }
    return ESP_OK;
}
bool pair_forget_all(void)
{
    if (fail_forget) return false;
    tokens = false;
    return true;
}

// The new identity reaches flash: by then the old list must be gone and the new one bound.
static uint8_t made[32];
static bool save_ok = true;
static bool save_identity(void)
{
    assert(!tokens && bound && memcmp(binding, made, sizeof(made)) == 0);
    if (!save_ok) return false;
    key = cert = true;
    return true;
}
static bool never_saved(void) { assert(false); return false; }

static void test_adopt(void)
{
    memset(made, 7, sizeof(made));
    tokens = true;
    key = cert = false;
    fail_read = true;  // not bound: the new identity is not kept, so the next boot starts over
    assert(!pair_store_adopt(made, false, never_saved) && !key && !cert);
    fail_read = false;
    fail_commit = true;
    assert(!pair_store_adopt(made, false, never_saved) && !key && !cert);
    fail_commit = false;
    tokens = true;  // the erase may not have survived
    save_ok = false;
    assert(!pair_store_adopt(made, false, save_identity));
    save_ok = true;
    assert(pair_store_adopt(made, false, save_identity) && key && cert && !tokens);
    tokens = true;  // paired since
    assert(pair_store_adopt(made, true, never_saved) && tokens);
}

int main(void)
{
    uint8_t a[32] = {1}, b[32] = {1};
    b[31] = 2;  // even if the displayed prefix is identical
    tokens = key = cert = true;
    assert(pair_store_bind(a, true) && tokens && commits == 1);  // legacy upgrade
    assert(pair_store_bind(a, true) && tokens && commits == 1);  // no write on ordinary boot
    fail_read = true;
    assert(!pair_store_bind(a, true) && tokens);
    fail_read = false;
    fail_forget = true;
    assert(!pair_store_renew() && key && cert && tokens);
    fail_forget = false;
    fail_commit = true;
    assert(!pair_store_bind(b, true) && memcmp(binding, a, sizeof(a)) == 0);
    fail_commit = false;
    tokens = true;  // the erase may not have survived
    assert(pair_store_bind(b, true) && !tokens);
    tokens = true;
    assert(pair_store_renew() && !key && !cert && !tokens);
    tokens = true;
    bound = false;  // unbound legacy list, key lost or erased by an earlier firmware
    assert(pair_store_bind(a, false) && !tokens);
    test_adopt();
    puts("test_pair_store: passed");
    return 0;
}
