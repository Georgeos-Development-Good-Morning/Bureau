// See nvs_blob.h. (tls_identity.c writes two values that belong together in one commit of its own.)
#include "nvs_blob.h"

#include "esp_log.h"
#include "nvs.h"

static const char *TAG = "nvs_blob";

bool nvs_blob_save(const char *key, const void *data, size_t len, const char *what)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage: %s not saved", what);
        return false;
    }
    bool ok = nvs_set_blob(h, key, data, len) == ESP_OK && nvs_commit(h) == ESP_OK;
    if (!ok) ESP_LOGW(TAG, "%s not saved", what);
    nvs_close(h);
    return ok;
}
