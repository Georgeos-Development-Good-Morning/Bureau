// The flash has two firmware slots (see partitions.csv). An update is written
// to the one not in use, checked, and made the slot to start from; then the
// board restarts. The bootloader's rollback (CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE)
// brings the old slot back if the new firmware never confirms itself.
#include "ota.h"

#include <stdlib.h>
#include <string.h>

#include "display.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "hub_server.h"
#include "net.h"
#include "ui.h"

static const char *TAG = "ota";

#define CHUNK 4096

static void show(int pct)
{
    display_lock();
    ui_show_update(pct);
    display_unlock();
}

static esp_err_t fail(httpd_req_t *req, httpd_err_code_t code, const char *why)
{
    ESP_LOGW(TAG, "update refused: %s", why);
    show(-1);
    return httpd_resp_send_err(req, code, why);
}

static esp_err_t update_handler(httpd_req_t *req)
{
    char token[80] = "";
    if (httpd_req_get_hdr_value_str(req, "X-Bureau-Token", token, sizeof(token)) != ESP_OK ||
        !hub_server_token_ok(token)) {
        return fail(req, HTTPD_401_UNAUTHORIZED, "bad token");
    }
    const esp_partition_t *slot = esp_ota_get_next_update_partition(NULL);
    if (!slot) return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "no spare firmware slot");
    if (req->content_len == 0 || req->content_len > slot->size) {
        return fail(req, HTTPD_400_BAD_REQUEST, "wrong size for a firmware file");
    }
    char *buf = heap_caps_malloc(CHUNK, MALLOC_CAP_SPIRAM);
    if (!buf) return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");

    esp_ota_handle_t handle = 0;
    esp_err_t err = esp_ota_begin(slot, OTA_SIZE_UNKNOWN, &handle);
    size_t done = 0;
    int shown = -1;
    while (err == ESP_OK && done < req->content_len) {
        size_t want = req->content_len - done;
        int got = httpd_req_recv(req, buf, want < CHUNK ? want : CHUNK);
        if (got == HTTPD_SOCK_ERR_TIMEOUT) continue;  // slow network: keep waiting
        if (got <= 0) {
            err = ESP_FAIL;
            break;
        }
        err = esp_ota_write(handle, buf, (size_t)got);
        done += (size_t)got;
        int pct = (int)(100ULL * done / req->content_len);
        if (pct != shown) show(shown = pct);
    }
    free(buf);

    if (err != ESP_OK) {
        if (handle) esp_ota_abort(handle);
        return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "upload failed");
    }
    // esp_ota_end checks that what arrived really is firmware for this chip.
    if (esp_ota_end(handle) != ESP_OK) return fail(req, HTTPD_400_BAD_REQUEST, "not valid firmware");
    if (esp_ota_set_boot_partition(slot) != ESP_OK) {
        return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "couldn't switch firmware slot");
    }

    ESP_LOGI(TAG, "update written to %s (%u bytes), restarting", slot->label, (unsigned)done);
    httpd_resp_sendstr(req, "updated; the board is restarting\n");
    vTaskDelay(pdMS_TO_TICKS(800));  // let the reply leave before the radio goes down
    esp_restart();
    return ESP_OK;
}

void ota_register(httpd_handle_t server)
{
    static const httpd_uri_t update = {.uri = "/update", .method = HTTP_POST, .handler = update_handler};
    httpd_register_uri_handler(server, &update);
}

static void confirm_task(void *arg)
{
    // Being back on Wi-Fi means another update can be sent, so this firmware
    // is safe to keep. If that never happens, the slot stays "unconfirmed" and
    // the bootloader goes back to the old firmware at the next restart.
    while (!net_connected()) vTaskDelay(pdMS_TO_TICKS(1000));
    if (esp_ota_mark_app_valid_cancel_rollback() == ESP_OK) ESP_LOGI(TAG, "firmware confirmed");
    vTaskDelete(NULL);
}

void ota_confirm_when_healthy(void)
{
    xTaskCreate(confirm_task, "ota_confirm", 3072, NULL, 2, NULL);
}
