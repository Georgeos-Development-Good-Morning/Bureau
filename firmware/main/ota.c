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
// Before an image is taken, someone at the board says yes ("Allow?", ota_consent.h): a computer
// asks with POST /update/request, polls GET /update/status, and sends the image with the grant
// it was given. The Settings switch "Confirm updates here" turns the question off.
#include "ota.h"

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
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "pair.h"
#include "net.h"
#include "ota_consent.h"
#include "sdkconfig.h"
#include "settings.h"
#include "ui.h"

static const char *TAG = "ota";

#define CHUNK 4096
#define MAX_TIMEOUTS 6        // x the signed-in socket's 12 s receive timeout (hub_server.c): ~72 s of silence
#define CONFIRM_AFTER_S 30    // a new firmware must run this long, on Wi-Fi, before it is kept
#define LEGACY_POLL_MS 250    // a companion that doesn't ask first: how often its waiting request looks
// Enough of the image to read its app description (esp_app_desc_t).
#define DESC_END (sizeof(esp_image_header_t) + sizeof(esp_image_segment_header_t) + sizeof(esp_app_desc_t))

static oc_t s_oc;
static SemaphoreHandle_t s_oc_lock;  // the web server task and the UI task both use s_oc

static uint32_t now_ms(void) { return (uint32_t)(esp_timer_get_time() / 1000); }
static void oc_lock(void) { if (s_oc_lock) xSemaphoreTake(s_oc_lock, portMAX_DELAY); }
static void oc_unlock(void) { if (s_oc_lock) xSemaphoreGive(s_oc_lock); }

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

// ---- the question on the screen -------------------------------------------------------------

static void ask_answer(bool allow)  // UI task
{
    oc_lock();
    bool applied = oc_answer(&s_oc, now_ms(), allow);
    oc_unlock();
    if (applied) ESP_LOGI(TAG, "firmware update %s on the board", allow ? "allowed" : "refused");
}

static bool ask_still_open(void)  // UI task
{
    oc_lock();
    bool open = oc_asking(&s_oc, now_ms());
    oc_unlock();
    return open;
}

static void ask_show(const char *computer, const char *version, bool older, bool github)
{
    static const ui_update_ask_cb_t cb = {.answer = ask_answer, .still_open = ask_still_open};
    display_lock();
    ui_update_ask(computer, version, older, github, &cb);
    display_unlock();
}

// ---- who may ask ----------------------------------------------------------------------------

// What every request here needs first. Sends the refusal itself; true when the caller may go on.
static bool caller_ok(httpd_req_t *req)
{
    char token[80] = "";
    // No web page ever needs this, and browsers always send Origin with a POST:
    // refuse them all, so a page re-pointing its domain at the board (DNS
    // rebinding) can't even try tokens here.
    if (httpd_req_get_hdr_value_len(req, "Origin") != 0) {
        fail(req, HTTPD_403_FORBIDDEN, "not from a web page");
        return false;
    }
    if (pair_no_credentials()) {
        // Anyone on the network knows "change-me".
        fail(req, HTTPD_403_FORBIDDEN, "pair a computer first (bureau pair)");
        return false;
    }
    if (httpd_req_get_hdr_value_str(req, "X-Bureau-Token", token, sizeof(token)) != ESP_OK ||
        !hub_server_req_token_ok(req, token)) {  // a wrong token pauses this sender only
        fail(req, HTTPD_401_UNAUTHORIZED, "bad token");
        return false;
    }
    return true;
}

static bool hdr(httpd_req_t *req, const char *name, char *out, size_t cap)
{
    out[0] = 0;
    return httpd_req_get_hdr_value_len(req, name) < cap && httpd_req_get_hdr_value_str(req, name, out, cap) == ESP_OK;
}

static bool hdr_is_1(httpd_req_t *req, const char *name)
{
    char v[4];
    return hdr(req, name, v, sizeof(v)) && strcmp(v, "1") == 0;
}

static const char *state_name(oc_state_t s)
{
    switch (s) {
    case OC_ASKING: return "asking";
    case OC_ALLOWED: return "allowed";
    case OC_DENIED: return "denied";
    case OC_TIMEOUT: return "timeout";
    default: return "unknown";
    }
}

static void new_id(char *out)  // OC_ID_LEN bytes
{
    uint32_t r[2];
    esp_fill_random(r, sizeof(r));
    snprintf(out, OC_ID_LEN, "%08x%08x", (unsigned)r[0], (unsigned)r[1]);
}

// Opens a question (or allows without one, when the setting is off). Fills `id` with the one the
// asker polls with. Shows the dialog for a new question. The request's own failure replies are
// sent by the callers from the result.
static oc_req_t open_question(httpd_req_t *req, const char *computer, const char *version, bool older,
                              bool github, char *id)
{
    char fresh[OC_ID_LEN];
    new_id(fresh);
    oc_lock();
    oc_req_t r = oc_request(&s_oc, now_ms(), hub_server_req_peer(req), fresh, computer, version, older, github,
                            settings_on(SET_CONFIRM_UPDATES));
    bool ours = strcmp(s_oc.id, fresh) == 0;
    char who[OC_NAME_LEN], ver[OC_VERSION_LEN];
    memcpy(who, s_oc.computer, sizeof(who));
    memcpy(ver, s_oc.version, sizeof(ver));
    strcpy(id, s_oc.id);
    oc_unlock();
    if (r == OC_REQ_ASKING && ours) {
        ESP_LOGI(TAG, "asking on the board whether to install firmware");
        ask_show(who, ver, older, github);
    }
    return r;
}

// esp_http_server has no enum for 409 / 429: set the status line by hand.
static esp_err_t fail_status(httpd_req_t *req, const char *status, const char *why)
{
    ESP_LOGW(TAG, "update request refused: %s", why);
    httpd_resp_set_status(req, status);
    return httpd_resp_sendstr(req, why);
}

static esp_err_t refuse_request(httpd_req_t *req, oc_req_t r)
{
    if (r == OC_REQ_BUSY) return fail_status(req, "409 Conflict", "another update is waiting for an answer on the board");
    return fail_status(req, "429 Too Many Requests", "refused a moment ago; wait a little before asking again");
}

// POST /update/request: "may I install firmware?" No body. Headers: X-Bureau-Computer (who asks),
// X-Bureau-Version (the image's version, as the asker read it), X-Bureau-Force: 1 (an older one on
// purpose), X-Bureau-Source: github (found on GitHub). The answer says how to ask again.
static esp_err_t request_handler(httpd_req_t *req)
{
    if (!caller_ok(req)) return ESP_OK;
    char computer[64], version[48], id[OC_ID_LEN];
    hdr(req, "X-Bureau-Computer", computer, sizeof(computer));
    hdr(req, "X-Bureau-Version", version, sizeof(version));
    char source[16];
    bool github = hdr(req, "X-Bureau-Source", source, sizeof(source)) && strcmp(source, "github") == 0;
    oc_req_t r = open_question(req, computer, version, hdr_is_1(req, "X-Bureau-Force"), github, id);
    if (r == OC_REQ_BUSY || r == OC_REQ_COOLDOWN) return refuse_request(req, r);
    char out[96];
    snprintf(out, sizeof(out), "{\"id\":\"%s\",\"state\":\"%s\",\"wait_s\":%d}\n", id,
             r == OC_REQ_ALLOWED ? "allowed" : "asking", OC_ASK_MS / 1000);
    httpd_resp_set_type(req, "application/json");
    return httpd_resp_sendstr(req, out);
}

// GET /update/status, X-Bureau-Grant: <id>: where the question stands. Short, so the web server's
// one task is never held.
static esp_err_t status_handler(httpd_req_t *req)
{
    if (!caller_ok(req)) return ESP_OK;
    char id[OC_ID_LEN + 8];
    hdr(req, "X-Bureau-Grant", id, sizeof(id));
    oc_lock();
    uint32_t now = now_ms();
    oc_state_t st = oc_status(&s_oc, now, hub_server_req_peer(req), id);
    int left = oc_remaining_s(&s_oc, now);
    oc_unlock();
    char out[80];
    snprintf(out, sizeof(out), "{\"state\":\"%s\",\"remaining_s\":%d}\n", state_name(st), left);
    httpd_resp_set_type(req, "application/json");
    return httpd_resp_sendstr(req, out);
}

// A computer from before the question existed sends the image with no grant. It gets the
// question too, and its request waits for the tap (bounded): the web server's one task is held
// meanwhile, which is why companions ask first now. Returns true when the image may be taken.
static bool legacy_wait(httpd_req_t *req)
{
    char id[OC_ID_LEN];
    oc_req_t r = open_question(req, "an older companion", "", false, false, id);
    if (r == OC_REQ_BUSY || r == OC_REQ_COOLDOWN) {
        refuse_request(req, r);
        return false;
    }
    uint32_t peer = hub_server_req_peer(req);
    for (;;) {
        oc_lock();
        oc_state_t st = oc_status(&s_oc, now_ms(), peer, id);
        bool spent = st == OC_ALLOWED && oc_consume(&s_oc, now_ms(), peer, id);
        oc_unlock();
        if (spent) return true;
        if (st != OC_ASKING && st != OC_ALLOWED) {
            fail(req, HTTPD_403_FORBIDDEN, st == OC_DENIED ? "refused on the board" : "nobody answered on the board");
            return false;
        }
        vTaskDelay(pdMS_TO_TICKS(LEGACY_POLL_MS));
    }
}

static bool s_writing;  // an image is being written (guarded by s_oc_lock)
static esp_err_t write_image(httpd_req_t *req, const esp_partition_t *slot, bool forced);

static esp_err_t update_handler(httpd_req_t *req)
{
    if (!caller_ok(req)) return ESP_OK;
    // X-Bureau-Force: 1 installs an older image on purpose (see version_ok()).
    bool forced = hdr_is_1(req, "X-Bureau-Force");
    hub_server_trust_socket(httpd_req_to_sockfd(req));  // the image may stall over weak Wi-Fi
    const esp_partition_t *slot = esp_ota_get_next_update_partition(NULL);
    if (!slot) return fail(req, HTTPD_500_INTERNAL_SERVER_ERROR, "no spare firmware slot");
    if (req->content_len < DESC_END || req->content_len > slot->size) {
        return fail(req, HTTPD_400_BAD_REQUEST, "wrong size for a firmware file");
    }
    // Someone at the board said yes: the grant from /update/request, spent here. (With the
    // setting off, /update/request hands out an allowed grant at once.)
    char grant[OC_ID_LEN + 8];
    if (hdr(req, "X-Bureau-Grant", grant, sizeof(grant)) && grant[0]) {
        oc_lock();
        bool ok = oc_consume(&s_oc, now_ms(), hub_server_req_peer(req), grant);
        oc_unlock();
        if (!ok) return fail(req, HTTPD_403_FORBIDDEN, "not allowed on the board (ask again)");
    } else if (settings_on(SET_CONFIRM_UPDATES)) {
        if (!legacy_wait(req)) return ESP_OK;  // the refusal is sent
    }
    // One image at a time: with two servers (HTTP and HTTPS) two uploads could otherwise write the
    // same spare slot at once. (Before, the web server's single task made that impossible.)
    oc_lock();
    bool busy = s_writing;
    s_writing = true;
    oc_unlock();
    if (busy) return fail_status(req, "409 Conflict", "another update is being installed");
    esp_err_t r = write_image(req, slot, forced);
    oc_lock();
    s_writing = false;
    oc_unlock();
    return r;
}

// The image, chunk by chunk, into `slot`; then the slot to start from, and a restart.
static esp_err_t write_image(httpd_req_t *req, const esp_partition_t *slot, bool forced)
{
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

// Called once per server (HTTP and HTTPS); the shared state is set up by the first call, at
// start, before either server takes requests.
void ota_register(httpd_handle_t server)
{
    static StaticSemaphore_t lock_buf;
    if (!s_oc_lock) {
        s_oc_lock = xSemaphoreCreateMutexStatic(&lock_buf);
        oc_init(&s_oc);
    }
    static const httpd_uri_t update = {.uri = "/update", .method = HTTP_POST, .handler = update_handler};
    static const httpd_uri_t request = {.uri = "/update/request", .method = HTTP_POST, .handler = request_handler};
    static const httpd_uri_t status = {.uri = "/update/status", .method = HTTP_GET, .handler = status_handler};
    httpd_register_uri_handler(server, &update);
    httpd_register_uri_handler(server, &request);
    httpd_register_uri_handler(server, &status);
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
