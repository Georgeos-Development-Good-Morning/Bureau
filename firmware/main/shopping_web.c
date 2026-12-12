// The shopping list over HTTP, for a phone on the same Wi-Fi:
//
//   GET  /               the page (web/shopping.html)
//   GET  /api/shopping   {"items":[{"id":1,"text":"Milk","done":false}, ...]}
//   POST /api/shopping   body is one command; the reply is the list as above
//                          add<TAB>text    toggle<TAB>id    remove<TAB>id    clear
//
// There is no password: anyone on the network can edit the list. See PROTOCOL.md.
// What is refused, before these handlers run (the route gate, hub_proto.h): any request whose
// Host header isn't the board's own name or address (421: a site that re-pointed its domain at
// the board, "DNS rebinding"), and POSTs sent by a page from another site (a browser's Origin
// header must match the Host). Here: more than a few commands a second, and long bodies.
// Saving to flash is put off a few seconds and skipped when nothing changed, so a burst of
// edits wears the flash once.
#include "shopping_web.h"

#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "display.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "nvs.h"
#include "sdkconfig.h"
#include "shopping.h"
#include "ui.h"

static const char *TAG = "shopping";

extern const char page_start[] asm("_binary_shopping_html_start");
extern const char page_end[] asm("_binary_shopping_html_end");

// ---- storage (NVS) -----------------------------------------------------------------
// What flash holds now, so that saving the same list again is skipped.
static char s_saved[SHOP_STORE_MAX];
static size_t s_saved_len = (size_t)-1;  // unknown

size_t shop_store_load(char *buf, size_t cap)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return 0;  // nothing saved yet
    size_t len = cap;
    if (nvs_get_blob(h, "shopping", buf, &len) != ESP_OK) len = 0;
    nvs_close(h);
    if (len && len <= sizeof(s_saved)) {
        memcpy(s_saved, buf, len);
        s_saved_len = len;
    }
    return len;
}

static bool write_nvs(const char *buf, size_t len)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, list not saved");
        return false;
    }
    bool ok = nvs_set_blob(h, "shopping", buf, len) == ESP_OK && nvs_commit(h) == ESP_OK;
    if (!ok) ESP_LOGW(TAG, "list not saved");
    nvs_close(h);
    return ok;
}

#define SAVE_DELAY_MS 3000  // edits closer together than this are saved once

// Two locks, always taken in this order: s_write_lock (one NVS write at a time, and s_saved),
// then s_save_lock (the pending copy only, so an edit never waits for a flash write).
static SemaphoreHandle_t s_write_lock;
static SemaphoreHandle_t s_save_lock;  // guards s_pending, s_pending_len and s_pending_dirty
static TaskHandle_t s_save_task;
static char s_pending[SHOP_STORE_MAX];
static size_t s_pending_len;
static bool s_pending_dirty;  // s_pending holds a list not yet written
static char s_writing[SHOP_STORE_MAX];  // the list being written; s_write_lock
static bool s_direct_unsaved;  // without the task, the last direct write failed

static bool save_if_changed(const char *buf, size_t len)
{
    if (len == s_saved_len && memcmp(buf, s_saved, len) == 0) return true;
    if (!write_nvs(buf, len)) return false;
    memcpy(s_saved, buf, len);
    s_saved_len = len;
    return true;
}

// With s_write_lock held: the pending list is copied out under s_save_lock and written outside
// it; if the write fails and no newer edit came meanwhile, it stays pending.
static bool save_pending(void)
{
    xSemaphoreTake(s_save_lock, portMAX_DELAY);
    bool dirty = s_pending_dirty;
    size_t len = s_pending_len;
    if (dirty) memcpy(s_writing, s_pending, len);
    s_pending_dirty = false;
    xSemaphoreGive(s_save_lock);
    if (!dirty) return true;
    bool ok = save_if_changed(s_writing, len);
    if (!ok) {
        xSemaphoreTake(s_save_lock, portMAX_DELAY);
        if (!s_pending_dirty) {
            memcpy(s_pending, s_writing, len);
            s_pending_len = len;
            s_pending_dirty = true;
        }
        xSemaphoreGive(s_save_lock);
    }
    return ok;
}

static void save_task(void *arg)
{
    while (true) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        vTaskDelay(pdMS_TO_TICKS(SAVE_DELAY_MS));
        ulTaskNotifyTake(pdTRUE, 0);  // edits made meanwhile are in s_pending too
        // Held while writing, so a flush before a restart can't race this write.
        xSemaphoreTake(s_write_lock, portMAX_DELAY);
        save_pending();
        xSemaphoreGive(s_write_lock);
    }
}

bool shop_store_flush(void)
{
    if (!s_save_task) return !s_direct_unsaved;  // nothing is held back without the task
    xSemaphoreTake(s_write_lock, portMAX_DELAY);
    bool ok = save_pending();
    xSemaphoreGive(s_write_lock);
    return ok;
}

// Called by shopping.c with display_lock() held, which also serialises the set-up here.
void shop_store_save(const char *buf, size_t len)
{
    if (len > sizeof(s_pending)) return;  // can't happen: shopping.c never makes more
    if (!s_save_task) {
        static int64_t next_attempt_us;
        int64_t now = esp_timer_get_time();
        if (now < next_attempt_us) {
            s_direct_unsaved = !save_if_changed(buf, len);
            return;
        }
        s_save_lock = xSemaphoreCreateMutex();
        s_write_lock = xSemaphoreCreateMutex();
        if (!s_save_lock || !s_write_lock
            || xTaskCreate(save_task, "shop_save", 3072, NULL, 2, &s_save_task) != pdPASS) {
            if (s_save_lock) vSemaphoreDelete(s_save_lock);
            if (s_write_lock) vSemaphoreDelete(s_write_lock);
            s_save_lock = NULL;
            s_write_lock = NULL;
            s_save_task = NULL;
            next_attempt_us = now + SAVE_DELAY_MS * 1000LL;
            s_direct_unsaved = !save_if_changed(buf, len);
            return;
        }
    }
    xSemaphoreTake(s_save_lock, portMAX_DELAY);
    memcpy(s_pending, buf, len);
    s_pending_len = len;
    s_pending_dirty = true;
    xSemaphoreGive(s_save_lock);
    xTaskNotifyGive(s_save_task);
}

// ---- http --------------------------------------------------------------------------
// Call with display_lock() held. The caller frees the result.
static char *list_json(void)
{
    cJSON *root = cJSON_CreateObject();
    cJSON *items = cJSON_AddArrayToObject(root, "items");
    if (!items) {
        cJSON_Delete(root);
        return NULL;
    }
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        cJSON *o = cJSON_CreateObject();
        if (!o || !cJSON_AddNumberToObject(o, "id", it->id) ||
            !cJSON_AddStringToObject(o, "text", it->text) || !cJSON_AddBoolToObject(o, "done", it->done) ||
            !cJSON_AddItemToArray(items, o)) {
            cJSON_Delete(o);
            cJSON_Delete(root);
            return NULL;
        }
    }
    char *json = cJSON_PrintUnformatted(root);
    cJSON_Delete(root);
    return json;
}

static esp_err_t send_json(httpd_req_t *req, char *json)
{
    if (!json) return httpd_resp_send_500(req);
    httpd_resp_set_type(req, "application/json");
    httpd_resp_set_hdr(req, "Cache-Control", "no-store");
    httpd_resp_set_hdr(req, "X-Content-Type-Options", "nosniff");
    esp_err_t err = httpd_resp_sendstr(req, json);
    free(json);
    return err;
}

esp_err_t shopping_page_handler(httpd_req_t *req)
{
    httpd_resp_set_type(req, "text/html; charset=utf-8");
    httpd_resp_set_hdr(req, "X-Content-Type-Options", "nosniff");
    httpd_resp_set_hdr(req, "X-Frame-Options", "DENY");  // no framing by other sites' pages
    return httpd_resp_send(req, page_start, page_end - page_start - 1);  // without the final 0
}

esp_err_t shopping_list_handler(httpd_req_t *req)
{
    display_lock();
    char *json = list_json();
    display_unlock();
    return send_json(req, json);
}

// At most a burst of 10 commands, then 2 a second. Web server tasks only (the shopping page is
// served by the plain listener's task alone).
static bool rate_ok(void)
{
    static hub_rate_t rate = HUB_RATE_INIT(10);
    return hub_rate_take(&rate, esp_timer_get_time(), 10, 500000);
}

esp_err_t shopping_command_handler(httpd_req_t *req)
{
    if (!rate_ok()) {
        // ESP_FAIL after a refusal: httpd closes now instead of draining the unread body (a
        // close queued for later could land on the next connection in this session slot).
        httpd_resp_set_status(req, "429 Too Many Requests");
        httpd_resp_sendstr(req, "slow down");
        return ESP_FAIL;
    }
    char body[8 + 4 * SHOP_TEXT_LEN];
    if (req->content_len >= sizeof(body)) {
        httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "too long");
        return ESP_FAIL;
    }
    size_t got = 0;
    while (got < req->content_len) {
        int n = httpd_req_recv(req, body + got, req->content_len - got);
        if (n == HTTPD_SOCK_ERR_TIMEOUT) return httpd_resp_send_408(req);
        if (n <= 0) return ESP_FAIL;
        got += (size_t)n;
    }
    body[got] = 0;

    display_lock();
    if (shopping_command(body)) ui_shopping_changed();
    char *json = list_json();
    display_unlock();
    return send_json(req, json);
}
