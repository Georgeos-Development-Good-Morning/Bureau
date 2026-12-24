// The flash has two firmware slots (see partitions.csv). An update is written
// to the one not in use, checked, and made the slot to start from; then the
// board restarts. The bootloader's rollback (CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE)
// brings the old slot back if the new firmware never confirms itself.
//
// Built with the sdkconfig.signed profile (CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT),
// esp_ota_end() also checks an RSA-3072 signature: only images signed with the
// key that signed the running firmware are accepted. No eFuses are involved, so
// USB flashing always recovers. See docs/SECURITY.md.
//
// Before an image is taken, someone at the board says yes ("Allow?", ota_ask.h). This file starts
// from there: POST /update takes the image (who may call it is the route gate's business,
// hub_server.c), and a new firmware confirms itself once it has run for a while with a working screen.
#include "ota.h"

#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "display.h"
#include "esp_app_desc.h"
#include "esp_app_format.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_random.h"
#include "esp_system.h"
#include "esp_task_wdt.h"
#include "esp_timer.h"
#include "esp_tls_errors.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "net.h"
#include "ota_ask.h"
#include "ota_check.h"
#include "sdkconfig.h"
#include "psa/crypto.h"
#include "settings.h"
#include "ui.h"

static const char *TAG = "ota";

#define CHUNK 4096
#define TRANSFER_LIMIT_US (180LL * 1000 * 1000)
#define MAX_TIMEOUTS 6        // x the signed-in socket's 12 s receive timeout (hub_server.c): ~72 s of silence
// ota_check.c reads the app description by these offsets: they must be ESP-IDF's.
_Static_assert(sizeof(esp_image_header_t) == OTA_IMAGE_HEADER_LEN, "esp_image_header_t");
_Static_assert(sizeof(esp_image_segment_header_t) == OTA_SEGMENT_HEADER_LEN, "esp_image_segment_header_t");
_Static_assert(sizeof(esp_app_desc_t) == OTA_DESC_LEN, "esp_app_desc_t");
_Static_assert(offsetof(esp_app_desc_t, magic_word) == OTA_DESC_MAGIC_AT, "magic_word");
_Static_assert(offsetof(esp_app_desc_t, version) == OTA_DESC_VERSION_AT, "version");
_Static_assert(sizeof(((esp_app_desc_t *)0)->version) == OTA_DESC_VERSION_LEN, "version size");
_Static_assert(offsetof(esp_app_desc_t, project_name) == OTA_DESC_PROJECT_AT, "project_name");
_Static_assert(sizeof(((esp_app_desc_t *)0)->project_name) == OTA_DESC_PROJECT_LEN, "project_name size");
_Static_assert(ESP_APP_DESC_MAGIC_WORD == OTA_DESC_MAGIC, "ESP_APP_DESC_MAGIC_WORD");
_Static_assert(CHUNK >= OTA_DESC_END, "the first chunk holds the app description");

static volatile bool s_writing;  // an image is being written (by whichever server's task got here first)

// The firmware that runs was just installed and has not been kept yet: any restart now makes the
// bootloader go back to the old one.
static bool on_trial(void)
{
    const esp_partition_t *running = esp_ota_get_running_partition();
    esp_ota_img_states_t st = ESP_OTA_IMG_UNDEFINED;
    return running && esp_ota_get_state_partition(running, &st) == ESP_OK && st == ESP_OTA_IMG_PENDING_VERIFY;
}

static void show(int pct)
{
    display_lock();
    ui_show_update(pct);
    display_unlock();
}

// A request refused before it wrote anything: it never showed the progress sheet, and must not
// hide the one the other server's request may be showing.
static esp_err_t refuse(httpd_req_t *req, httpd_err_code_t code, const char *why)
{
    ESP_LOGW(TAG, "update refused: %s", why);
    httpd_resp_set_hdr(req, "Connection", "close");
    httpd_resp_send_err(req, code, why);
    return ESP_FAIL;  // do not let httpd drain a rejected upload
}

// A request that owned the write (it holds s_writing) failed: the sheet comes down.
static esp_err_t fail_write(httpd_req_t *req, httpd_err_code_t code, const char *why)
{
    show(-1);
    return refuse(req, code, why);
}

#ifdef CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT
#define INVALID_IMAGE "not signed with this board's key (or damaged)"
#else
#define INVALID_IMAGE "not valid firmware"
#endif

static esp_err_t write_image(httpd_req_t *req, const esp_partition_t *slot, const oc_grant_t *grant);

// esp_ota_begin() refused: the running firmware is still on trial (just updated, not yet
// confirmed). Says when to try again. Closed like every other refusal: answering ESP_OK let httpd
// read the rest of the upload (up to a slot's 7 MB) into the void, holding its one task.
static esp_err_t refuse_unconfirmed(httpd_req_t *req)
{
    char why[96];
    snprintf(why, sizeof(why), "the board just updated; try again in %d s\n",
             ota_retry_wait_s(esp_timer_get_time() / 1000000));
    ESP_LOGW(TAG, "update refused: running firmware not confirmed yet");
    httpd_resp_set_status(req, "503 Service Unavailable");
    httpd_resp_set_hdr(req, "Connection", "close");
    httpd_resp_sendstr(req, why);
    return ESP_FAIL;
}

static httpd_err_code_t err_code(int status)
{
    return status == 500 ? HTTPD_500_INTERNAL_SERVER_ERROR : HTTPD_400_BAD_REQUEST;
}

// POST /update: the body is the image. Headers: X-Bureau-Grant (from /update/request),
// X-Bureau-Force: 1 needs a grant that permitted a downgrade.
esp_err_t ota_update_handler(httpd_req_t *req)
{
    const esp_partition_t *slot = esp_ota_get_next_update_partition(NULL);
    ota_admit_in_t in = {
        .pending_verify = on_trial(),
        .have_slot = slot != NULL,
        .slot_size = slot ? slot->size : 0,
        .content_len = req->content_len,
    };
    ota_verdict_t v = ota_admit_decide(&in);
    if (v.status == 503) {
        httpd_resp_set_status(req, "503 Service Unavailable");
        httpd_resp_set_hdr(req, "Connection", "close");
        httpd_resp_sendstr(req, v.why);
        return ESP_FAIL;
    }
    if (v.status) return refuse(req, err_code(v.status), v.why);
    char force[4];
    bool forced = hub_server_req_hdr(req, "X-Bureau-Force", force, sizeof(force)) && strcmp(force, "1") == 0;
    // The socket is signed in (the route gate checked the token, hub_server.c trusted it): the
    // image may stall over weak Wi-Fi for the long receive timeout, without a deadline.
    // One image at a time: with two servers (HTTP and HTTPS) two uploads could otherwise write the
    // same spare slot at once. (Before, the web server's single task made that impossible.)
    if (__atomic_exchange_n(&s_writing, true, __ATOMIC_ACQ_REL)) {
        ESP_LOGW(TAG, "update refused: another update is being installed");
        httpd_resp_set_status(req, "409 Conflict");
        httpd_resp_set_hdr(req, "Connection", "close");
        httpd_resp_sendstr(req, "another update is being installed");
        return ESP_FAIL;
    }
    oc_grant_t grant = {0};
    esp_err_t r = ota_ask_admit(req, forced, &grant) ? write_image(req, slot, &grant) : ESP_FAIL;
    __atomic_store_n(&s_writing, false, __ATOMIC_RELEASE);
    return r;
}

// The socket's receive wait passed with nothing: over HTTPS httpd hands on esp-tls's own code for it.
static bool nothing_came(int got) { return got == HTTPD_SOCK_ERR_TIMEOUT || got == ESP_TLS_ERR_SSL_WANT_READ; }

// The image, chunk by chunk, into `slot`; then the slot to start from, and a restart.
static esp_err_t write_image(httpd_req_t *req, const esp_partition_t *slot, const oc_grant_t *grant)
{
    char *buf = heap_caps_malloc(CHUNK, MALLOC_CAP_SPIRAM);
    if (!buf) return fail_write(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");

    psa_hash_operation_t hash = PSA_HASH_OPERATION_INIT;
    if (psa_crypto_init() != PSA_SUCCESS || psa_hash_setup(&hash, PSA_ALG_SHA_256) != PSA_SUCCESS) {
        psa_hash_abort(&hash);
        free(buf);
        return fail_write(req, HTTPD_500_INTERNAL_SERVER_ERROR, "couldn't hash firmware");
    }
    const int fd = httpd_req_to_sockfd(req);
    const int64_t deadline = esp_timer_get_time() + TRANSFER_LIMIT_US;
    hub_server_recv_deadline(fd, deadline);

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
        if (esp_timer_get_time() >= deadline) {
            why = "upload exceeded the transfer deadline";
            err = ESP_ERR_TIMEOUT;
            break;
        }
        if (nothing_came(got)) {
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
        if (done == 0 && have < OTA_DESC_END) continue;
        if (done == 0) {
            const esp_app_desc_t *mine = esp_app_get_description();
            const char *problem = ota_image_check((const uint8_t *)buf, have, mine->project_name, mine->version, grant);
            if (problem) {
                why = problem;
                err = ESP_ERR_INVALID_ARG;
                break;
            }
        }
        if (psa_hash_update(&hash, (const uint8_t *)buf, have) != PSA_SUCCESS) {
            why = "couldn't hash firmware";
            err = ESP_FAIL;
            break;
        }
        err = esp_ota_write(handle, buf, have);
        done += have;
        have = 0;
        int pct = (int)(100ULL * done / req->content_len);
        if (pct != shown) show(shown = pct);
    }
    hub_server_recv_deadline(fd, 0);
    free(buf);

    uint8_t digest[32];
    size_t hashed = 0;
    if (err == ESP_OK) {
        if (psa_hash_finish(&hash, digest, sizeof(digest), &hashed) != PSA_SUCCESS || hashed != sizeof(digest)) {
            why = "couldn't hash firmware";
            err = ESP_FAIL;
        } else {
            const char *mismatch = ota_digest_check(digest, grant);
            if (mismatch) {
                why = mismatch;
                err = ESP_ERR_INVALID_ARG;
            }
        }
    }
    psa_hash_abort(&hash);

    if (err != ESP_OK) {
        if (handle) esp_ota_abort(handle);
        if (err == ESP_ERR_OTA_ROLLBACK_INVALID_STATE) {
            show(-1);
            return refuse_unconfirmed(req);
        }
        return fail_write(req, err == ESP_ERR_INVALID_ARG || err == ESP_ERR_OTA_VALIDATE_FAILED
                             ? HTTPD_400_BAD_REQUEST : HTTPD_500_INTERNAL_SERVER_ERROR,
                    err == ESP_ERR_OTA_VALIDATE_FAILED ? INVALID_IMAGE : why);
    }
    // esp_ota_end checks that what arrived really is firmware for this chip,
    // complete and undamaged (checksum and SHA-256). It frees the handle.
    // With the signed profile it also checks the signature against the running firmware's key.
    if (esp_ota_end(handle) != ESP_OK) return fail_write(req, HTTPD_400_BAD_REQUEST, INVALID_IMAGE);
    display_lock();
    const char *unsaved = ui_save_all();
    display_unlock();
    if (unsaved) {
        char problem[64];
        snprintf(problem, sizeof(problem), "couldn't save %s", unsaved);
        return fail_write(req, HTTPD_500_INTERNAL_SERVER_ERROR, problem);
    }
    if (esp_ota_set_boot_partition(slot) != ESP_OK) {
        return fail_write(req, HTTPD_500_INTERNAL_SERVER_ERROR, "couldn't switch firmware slot");
    }

    ESP_LOGI(TAG, "update written to %s (%u bytes), restarting", slot->label, (unsigned)done);
    httpd_resp_sendstr(req, "updated; the board is restarting\n");
    vTaskDelay(pdMS_TO_TICKS(800));  // let the reply leave before the radio goes down
    // An edit made in this last second is still held back: save it too (best effort, the image
    // is already chosen).
    display_lock();
    ui_save_all();
    display_unlock();
    esp_restart();
    return ESP_OK;
}

// ESP-IDF's task watchdog watches both cores' idle tasks: it fires when something keeps a core
// busy without a pause, and normally only logs that (CONFIG_ESP_TASK_WDT_PANIC is off; why is in
// docs/ENGINEERING_STATUS.md). On trial it restarts the board, after a time nothing legitimate
// should come near: TLS handshakes and page builds are seconds at most, and no update is written then.
#define TRIAL_WDT_S 30
#ifdef CONFIG_ESP_TASK_WDT_CHECK_IDLE_TASK_CPU0
#define WDT_CPU0 (1 << 0)
#else
#define WDT_CPU0 0
#endif
#ifdef CONFIG_ESP_TASK_WDT_CHECK_IDLE_TASK_CPU1
#define WDT_CPU1 (1 << 1)
#else
#define WDT_CPU1 0
#endif
#define WDT_IDLE_CORES (WDT_CPU0 | WDT_CPU1)  // as sdkconfig has it

static bool s_trial;  // since start-up: a state that can't be read later doesn't end the trial
static volatile bool s_kept;  // the image was confirmed: the trial is over
static bool s_trial_wdt;

static void trial_watchdog(bool on)
{
    const esp_task_wdt_config_t cfg = {
        .timeout_ms = (on ? TRIAL_WDT_S : CONFIG_ESP_TASK_WDT_TIMEOUT_S) * 1000,
        .idle_core_mask = WDT_IDLE_CORES,
        .trigger_panic = on,
    };
    esp_err_t err = esp_task_wdt_reconfigure(&cfg);
    if (err != ESP_OK) ESP_LOGW(TAG, "couldn't set the watchdog (%s)", esp_err_to_name(err));
    else s_trial_wdt = on;
}

void ota_trial_begin(void)
{
    s_trial = on_trial();
    if (s_trial) trial_watchdog(true);
}

static void confirm_task(void *arg)
{
    (void)arg;
    // Being back on Wi-Fi with the web server up means another update can be
    // sent, and LVGL's timers running means the screen isn't hung (ota_confirm_ok), so this
    // firmware is safe to keep. It must also have run for a
    // while, so that one which crashes soon after starting is not kept. Until
    // then the slot stays "unconfirmed", and any restart (a crash included)
    // makes the bootloader go back to the old firmware.
    // A screen that hangs without keeping a core busy (waiting on a lock, say) is nothing the
    // watchdog sees: the restart is made here.
    while (s_trial) {
        ota_health_t h = {.ui_beat_s = display_ui_beat_s(), .connected = net_connected(), .serving = hub_server_running()};
        h.up_s = (uint32_t)(esp_timer_get_time() / 1000000);  // after the beat, so never before it
        if (ota_trial_failed(&h)) {
            ESP_LOGE(TAG, "the new firmware's screen hangs: going back to the old one");
            esp_restart();
        }
        if (!ota_confirm_ok(&h)) {
            vTaskDelay(pdMS_TO_TICKS(1000));
            continue;
        }
        esp_err_t err = esp_ota_mark_app_valid_cancel_rollback();
        if (err == ESP_OK) {
            s_kept = true;
            ESP_LOGI(TAG, "firmware confirmed");
            break;
        }
        ESP_LOGW(TAG, "firmware confirm failed (%s); retrying", esp_err_to_name(err));
        vTaskDelay(pdMS_TO_TICKS(5000));
    }
    if (s_trial_wdt) trial_watchdog(false);
    vTaskDelete(NULL);
}

void ota_confirm_when_healthy(void)
{
    if (xTaskCreate(confirm_task, "ota_confirm", 3072, NULL, 2, NULL) != pdPASS) {
        ESP_LOGE(TAG, "couldn't start firmware confirmation task");
    }
}

bool ota_firmware_on_trial(void)
{
    return s_trial && !s_kept;
}
