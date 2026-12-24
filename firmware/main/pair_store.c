#include "pair_store.h"

#include <string.h>

#include "nvs.h"
#include "pair.h"

static bool erase(nvs_handle_t h, const char *key)
{
    esp_err_t err = nvs_erase_key(h, key);
    return err == ESP_OK || err == ESP_ERR_NVS_NOT_FOUND;
}

bool pair_store_bind(const uint8_t fingerprint[32], bool loaded)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) return false;
    uint8_t saved[32];
    size_t len = sizeof(saved);
    esp_err_t err = nvs_get_blob(h, "paired_cert", saved, &len);
    bool match = err == ESP_OK && len == sizeof(saved) && memcmp(saved, fingerprint, len) == 0;
    bool ok = err == ESP_OK || err == ESP_ERR_NVS_NOT_FOUND;
    // Keep the list format readable on rollback. A separate commit makes loss of power
    // between erasing the old list and binding the new identity safe.
    if (ok && (!loaded || (!match && err != ESP_ERR_NVS_NOT_FOUND))) {
        ok = erase(h, "paired") && nvs_commit(h) == ESP_OK;
    }
    if (ok && !match) {
        ok = nvs_set_blob(h, "paired_cert", fingerprint, sizeof(saved)) == ESP_OK && nvs_commit(h) == ESP_OK;
    }
    nvs_close(h);
    return ok;
}

bool pair_store_adopt(const uint8_t fingerprint[32], bool loaded, bool (*save)(void))
{
    return pair_store_bind(fingerprint, loaded) && (loaded || save());
}

bool pair_store_renew(void)
{
    if (!pair_forget_all()) return false;
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) return false;
    bool ok = erase(h, "tls_key") && erase(h, "tls_crt") && nvs_commit(h) == ESP_OK;
    nvs_close(h);
    return ok;
}
