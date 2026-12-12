// See ota_ask.h.
#include "ota_ask.h"

#include <stdio.h>
#include <string.h>

#include "display.h"
#include "esp_app_desc.h"
#include "esp_log.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "ota_check.h"
#include "ota_consent.h"
#include "settings.h"
#include "ui.h"
#include "ui_model.h"

static const char *TAG = "ota_ask";

#define LEGACY_POLL_MS 250    // a companion that doesn't ask first: how often its waiting request looks

static oc_t s_oc;
static char s_displayed_id[OC_ID_LEN];  // under display_lock
static SemaphoreHandle_t s_oc_lock;  // the web server tasks and the UI task all use s_oc

static uint64_t now_ms(void) { return (uint64_t)(esp_timer_get_time() / 1000); }
static void oc_lock(void) { if (s_oc_lock) xSemaphoreTake(s_oc_lock, portMAX_DELAY); }
static void oc_unlock(void) { if (s_oc_lock) xSemaphoreGive(s_oc_lock); }

void ota_ask_init(void)
{
    static StaticSemaphore_t lock_buf;
    s_oc_lock = xSemaphoreCreateMutexStatic(&lock_buf);
    oc_init(&s_oc);
}

// ---- the question on the screen -------------------------------------------------------------

static void ask_answer(bool allow)  // UI task
{
    oc_lock();
    bool applied = strcmp(s_oc.id, s_displayed_id) == 0 && oc_answer(&s_oc, now_ms(), allow);
    oc_unlock();
    if (applied) ESP_LOGI(TAG, "firmware update %s on the board", allow ? "allowed" : "refused");
}

static bool ask_still_open(void)  // UI task
{
    oc_lock();
    bool open = strcmp(s_oc.id, s_displayed_id) == 0 && oc_asking(&s_oc, now_ms());
    oc_unlock();
    return open;
}

static void ask_show(const char *id, const char *computer, const char *version, bool older, bool github)
{
    static const ui_update_ask_cb_t cb = {.answer = ask_answer, .still_open = ask_still_open};
    display_lock();
    oc_lock();
    bool current = strcmp(s_oc.id, id) == 0 && oc_asking(&s_oc, now_ms());
    oc_unlock();
    if (current) {
        memcpy(s_displayed_id, id, sizeof(s_displayed_id));
        ui_update_ask(computer, version, older, github, &cb);
    }
    display_unlock();
}

// ---- requests -------------------------------------------------------------------------------

static bool hdr_is_1(httpd_req_t *req, const char *name)
{
    char v[4];
    return hub_server_req_hdr(req, name, v, sizeof(v)) && strcmp(v, "1") == 0;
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
static oc_req_t open_question(httpd_req_t *req, const char *computer, const char *version, const char *sha256,
                              bool older, bool allow_downgrade, bool github, bool legacy, char *id)
{
    char fresh[OC_ID_LEN];
    new_id(fresh);
    oc_lock();
    oc_req_t r = oc_request(&s_oc, now_ms(), hub_server_req_peer(req), fresh, computer, version, sha256,
                            older, allow_downgrade, github, settings_on(SET_CONFIRM_UPDATES));
    bool ours = strcmp(s_oc.id, fresh) == 0;
    if (legacy && r == OC_REQ_ASKING && !ours) r = OC_REQ_BUSY;
    char who[OC_NAME_LEN], ver[OC_VERSION_LEN];
    memcpy(who, s_oc.computer, sizeof(who));
    memcpy(ver, s_oc.version, sizeof(ver));
    strcpy(id, s_oc.id);
    oc_unlock();
    if (r == OC_REQ_ASKING && ours) {
        ESP_LOGI(TAG, "asking on the board whether to install firmware");
        ask_show(id, who, ver, older, github);
    }
    return r;
}

// esp_http_server has no enum for 409 / 429: set the status line by hand.
static esp_err_t refuse_status(httpd_req_t *req, const char *status, const char *why)
{
    ESP_LOGW(TAG, "update request refused: %s", why);
    httpd_resp_set_status(req, status);
    return httpd_resp_sendstr(req, why);
}

static esp_err_t refuse_request(httpd_req_t *req, oc_req_t r)
{
    if (r == OC_REQ_BUSY) return refuse_status(req, "409 Conflict", "another update is waiting for an answer on the board");
    return refuse_status(req, "429 Too Many Requests", "refused a moment ago; wait a little before asking again");
}

// POST /update/request: "may I install firmware?" No body. Headers: X-Bureau-Computer (who asks),
// X-Bureau-Version (the image's version), X-Bureau-Sha256 (the image's digest),
// X-Bureau-Force: 1 (request downgrade permission), X-Bureau-Source: github.
esp_err_t ota_ask_request_handler(httpd_req_t *req)
{
    char computer[64], version[OC_VERSION_LEN] = "", digest[OC_SHA256_LEN] = "", id[OC_ID_LEN];
    if (req->content_len > 0) {
        // No body is expected; refusing it and closing keeps httpd from draining one, so every
        // ESP_OK below leaves nothing unread.
        httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "no body expected");
        return ESP_FAIL;
    }
    hub_server_req_hdr(req, "X-Bureau-Computer", computer, sizeof(computer));
    esp_err_t ver_err = httpd_req_get_hdr_value_str(req, "X-Bureau-Version", version, sizeof(version));
    if (ver_err != ESP_OK && ver_err != ESP_ERR_NOT_FOUND) {
        return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "invalid X-Bureau-Version");
    }
    if (version[strspn(version, "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-+_")]) {
        return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "invalid X-Bureau-Version");
    }
    esp_err_t sha_err = httpd_req_get_hdr_value_str(req, "X-Bureau-Sha256", digest, sizeof(digest));
    if (sha_err != ESP_ERR_NOT_FOUND) {
        if (sha_err != ESP_OK || strlen(digest) != sizeof(digest) - 1 ||
            strspn(digest, "0123456789abcdefABCDEF") != sizeof(digest) - 1) {
            return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "invalid X-Bureau-Sha256");
        }
        for (char *p = digest; *p; p++) if (*p >= 'A' && *p <= 'F') *p += 'a' - 'A';
    }
    char source[16];
    bool github = hub_server_req_hdr(req, "X-Bureau-Source", source, sizeof(source)) && strcmp(source, "github") == 0;
    bool forced = hdr_is_1(req, "X-Bureau-Force");
    bool older = forced ||
                 (version[0] && !hub_version_not_older(version, esp_app_get_description()->version));
    oc_req_t r = open_question(req, computer, version, digest, older, forced, github, false, id);
    if (r == OC_REQ_BUSY || r == OC_REQ_COOLDOWN) return refuse_request(req, r);
    char out[96];
    snprintf(out, sizeof(out), "{\"id\":\"%s\",\"state\":\"%s\",\"wait_s\":%d}\n", id,
             r == OC_REQ_ALLOWED ? "allowed" : "asking", OC_ASK_MS / 1000);
    httpd_resp_set_type(req, "application/json");
    return httpd_resp_sendstr(req, out);
}

// GET /update/status, X-Bureau-Grant: <id>: where the question stands.
esp_err_t ota_ask_status_handler(httpd_req_t *req)
{
    char id[OC_ID_LEN + 8];
    hub_server_req_hdr(req, "X-Bureau-Grant", id, sizeof(id));
    oc_lock();
    uint64_t now = now_ms();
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
static bool legacy_wait(httpd_req_t *req, bool forced, oc_grant_t *out)
{
    char id[OC_ID_LEN];
    oc_req_t r = open_question(req, "an older companion", "", "", forced, forced, false, true, id);
    if (r == OC_REQ_BUSY || r == OC_REQ_COOLDOWN) {
        refuse_request(req, r);
        return false;
    }
    uint32_t peer = hub_server_req_peer(req);
    for (;;) {
        oc_lock();
        oc_state_t st = oc_status(&s_oc, now_ms(), peer, id);
        bool spent = st == OC_ALLOWED && oc_consume(&s_oc, now_ms(), peer, id,
                                                   settings_on(SET_CONFIRM_UPDATES), out);
        oc_unlock();
        if (spent) return true;
        if (st != OC_ASKING) {
            const char *why = st == OC_DENIED ? "refused on the board" :
                              st == OC_ALLOWED ? "confirmation setting changed; ask again" :
                                                 "nobody answered on the board";
            ESP_LOGW(TAG, "update refused: %s", why);
            httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, why);
            return false;
        }
        vTaskDelay(pdMS_TO_TICKS(LEGACY_POLL_MS));
    }
}

bool ota_ask_admit(httpd_req_t *req, bool forced, oc_grant_t *out)
{
    char grant[OC_ID_LEN];
    esp_err_t err = httpd_req_get_hdr_value_str(req, "X-Bureau-Grant", grant, sizeof(grant));
    ota_grant_hdr_t hdr = err == ESP_ERR_NOT_FOUND ? OTA_GRANT_ABSENT : err == ESP_OK ? OTA_GRANT_PRESENT : OTA_GRANT_UNREADABLE;
    bool confirm = settings_on(SET_CONFIRM_UPDATES);
    switch (ota_grant_path(hdr, confirm, forced)) {
    case OTA_PATH_SPEND: {
        oc_lock();
        bool ok = oc_consume(&s_oc, now_ms(), hub_server_req_peer(req), grant, confirm, out);
        oc_unlock();
        if (!ok) {
            httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "not allowed on the board (ask again)");
            return false;
        }
        break;
    }
    case OTA_PATH_REFUSE:
        httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "not allowed on the board (ask again)");
        return false;
    case OTA_PATH_ASK:
        if (!legacy_wait(req, forced, out)) return false;
        break;
    case OTA_PATH_NONE:
        break;
    }
    if (!ota_downgrade_ok(forced, out)) {
        httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "downgrade was not approved on the board");
        return false;
    }
    return true;
}
