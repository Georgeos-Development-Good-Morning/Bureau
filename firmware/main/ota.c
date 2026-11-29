// The flash has two firmware slots (see partitions.csv). An update is written
// to the one not in use, checked, and made the slot to start from; then the
// board restarts. The bootloader's rollback (CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE)
// brings the old slot back if the new firmware never confirms itself.
//
// Built with the sdkconfig.signed profile (CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT),
// esp_ota_end() also checks an RSA-3072 signature: only images signed with the
// key that signed the running firmware are accepted. No eFuses are involved, so
// USB flashing always recovers. See docs/SECURITY.md.
#include "ota.h"

#include <stdlib.h>
#include <string.h>

#include "display.h"
#include "esp_app_desc.h"
#include "esp_app_format.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "pair.h"
#include "net.h"
#include "sdkconfig.h"
#include "ui.h"

static const char *TAG = "ota";

#define CHUNK 4096
#define MAX_TIMEOUTS 6        // x the signed-in socket's 12 s receive timeout (hub_server.c): ~72 s of silence
#define CONFIRM_AFTER_S 30    // a new firmware must run this long, on Wi-Fi, before it is kept
// Enough of the image to read its app description (esp_app_desc_t).
#define DESC_END (sizeof(esp_image_header_t) + sizeof(esp_image_segment_header_t) + sizeof(esp_app_desc_t))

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

// A Bureau image? esp_ota_end() checks the chip and the image's integrity but
// would happily accept firmware from any other ESP-IDF project.
static bool same_project(const char *img, size_t len)
{
    if (len < DESC_END) return false;
    esp_app_desc_t desc;
    memcpy(&desc, img + sizeof(esp_image_header_t) + sizeof(esp_image_segment_header_t), sizeof(desc));
    const esp_app_desc_t *mine = esp_app_get_description();
    return desc.magic_word == ESP_APP_DESC_MAGIC_WORD &&
           strncmp(desc.project_name, mine->project_name, sizeof(desc.project_name)) == 0;
}

// The image's version against this firmware's (both from their app descriptors). An older
// image is refused, so a token holder can't quietly install a release with a known bug.
static bool version_ok(const char *img, size_t len)
{
    if (len < DESC_END) return false;
    esp_app_desc_t desc;
    memcpy(&desc, img + sizeof(esp_image_header_t) + sizeof(esp_image_segment_header_t), sizeof(desc));
    char theirs[sizeof(desc.version) + 1] = "", ours[sizeof(desc.version) + 1] = "";
    memcpy(theirs, desc.version, sizeof(desc.version));
    memcpy(ours, esp_app_get_description()->version, sizeof(desc.version));
    return hub_version_not_older(theirs, ours);
}

#ifdef CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT
#define INVALID_IMAGE "not signed with this board's key (or damaged)"
#else
#define INVALID_IMAGE "not valid firmware"
#endif

static esp_err_t update_handler(httpd_req_t *req)
{
    char token[80] = "";
    // No web page ever needs this, and browsers always send Origin with a POST:
    // refuse them all, so a page re-pointing its domain at the board (DNS
    // rebinding) can't even try tokens here.
    if (httpd_req_get_hdr_value_len(req, "Origin") != 0) {
        return fail(req, HTTPD_403_FORBIDDEN, "not from a web page");
    }
    if (pair_no_credentials()) {
        // Anyone on the network knows "change-me".
        return fail(req, HTTPD_403_FORBIDDEN, "pair a computer first (bureau pair)");
    }
    if (httpd_req_get_hdr_value_str(req, "X-Bureau-Token", token, sizeof(token)) != ESP_OK ||
        !hub_server_req_token_ok(req, token)) {  // a wrong token pauses this sender only
        return fail(req, HTTPD_401_UNAUTHORIZED, "bad token");
    }
    // X-Bureau-Force: 1 installs an older image on purpose (see version_ok()).
    char force[4] = "";
    bool forced = httpd_req_get_hdr_value_str(req, "X-Bureau-Force", force, sizeof(force)) == ESP_OK &&
                  strcmp(force, "1") == 0;
    hub_server_trust_socket(httpd_req_to_sockfd(req));  // the image may stall over weak Wi-Fi
    const esp_partition_t *slot = esp_ota_get_next_update_partition(NULL);
    if (!slot) return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "no spare firmware slot");
    if (req->content_len < DESC_END || req->content_len > slot->size) {
        return fail(req, HTTPD_400_BAD_REQUEST, "wrong size for a firmware file");
    }
    char *buf = heap_caps_malloc(CHUNK, MALLOC_CAP_SPIRAM);
    if (!buf) return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");

    // Erase as the image arrives, not the whole 7 MB slot up front: that took
    // long enough for the sender to give up.
    esp_ota_handle_t handle = 0;
    esp_err_t err = esp_ota_begin(slot, OTA_WITH_SEQUENTIAL_WRITES, &handle);
    const char *why = "upload failed";
    size_t done = 0, have = 0;
    int shown = -1, timeouts = 0;
    while (err == ESP_OK && done < req->content_len) {
        // The first write waits until the app description is in the buffer.
        size_t want = req->content_len - done - have;
        if (want > CHUNK - have) want = CHUNK - have;
        int got = httpd_req_recv(req, buf + have, want);
        if (got == HTTPD_SOCK_ERR_TIMEOUT) {
            if (++timeouts < MAX_TIMEOUTS) continue;  // slow network: keep waiting a while
            why = "upload stalled";
            err = ESP_ERR_TIMEOUT;
            break;
        }
        if (got <= 0) {
            err = ESP_FAIL;
            break;
        }
        timeouts = 0;
        have += (size_t)got;
        if (done == 0 && have < DESC_END) continue;
        if (done == 0 && !same_project(buf, have)) {
            why = "not Bureau firmware";
            err = ESP_ERR_INVALID_ARG;
            break;
        }
        if (done == 0 && !forced && !version_ok(buf, have)) {
            why = "older than this firmware: install it anyway with bureau update --force";
            err = ESP_ERR_INVALID_ARG;
            break;
        }
        err = esp_ota_write(handle, buf, have);
        done += have;
        have = 0;
        int pct = (int)(100ULL * done / req->content_len);
        if (pct != shown) show(shown = pct);
    }
    free(buf);

    if (err != ESP_OK) {
        if (handle) esp_ota_abort(handle);
        return fail(req, err == ESP_ERR_INVALID_ARG || err == ESP_ERR_OTA_VALIDATE_FAILED
                             ? HTTPD_400_BAD_REQUEST : HTTPD_500_INTERNAL_SERVER_ERROR,
                    err == ESP_ERR_OTA_VALIDATE_FAILED ? INVALID_IMAGE : why);
    }
    // esp_ota_end checks that what arrived really is firmware for this chip,
    // complete and undamaged (checksum and SHA-256). It frees the handle.
    // With the signed profile it also checks the signature against the running firmware's key.
    if (esp_ota_end(handle) != ESP_OK) return fail(req, HTTPD_400_BAD_REQUEST, INVALID_IMAGE);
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
    // Being back on Wi-Fi with the web server up means another update can be
    // sent, so this firmware is safe to keep. It must also have run for a
    // while, so that one which crashes soon after starting is not kept. Until
    // then the slot stays "unconfirmed", and any restart (a crash included)
    // makes the bootloader go back to the old firmware.
    while (!net_connected() || !hub_server_running() ||
           esp_timer_get_time() < (int64_t)CONFIRM_AFTER_S * 1000000) {
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
    if (esp_ota_mark_app_valid_cancel_rollback() == ESP_OK) ESP_LOGI(TAG, "firmware confirmed");
    vTaskDelete(NULL);
}

void ota_confirm_when_healthy(void)
{
    xTaskCreate(confirm_task, "ota_confirm", 3072, NULL, 2, NULL);
}
