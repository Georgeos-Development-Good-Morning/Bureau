// The shopping list over HTTP, for a phone on the same Wi-Fi:
//
//   GET  /               the page (web/shopping.html)
//   GET  /api/shopping   {"items":[{"id":1,"text":"Milk","done":false}, ...]}
//   POST /api/shopping   body is one command; the reply is the list as above
//                          add<TAB>text    toggle<TAB>id    remove<TAB>id    clear
//
// There is no password: anyone on the network can edit the list. See PROTOCOL.md.
// What is refused: any request whose Host header isn't the board's own name
// or address (421: a site that re-pointed its domain at the board, "DNS
// rebinding"), POSTs sent by a page from another site (a browser's Origin
// header must match the Host), more than a few commands a second, and long
// bodies. Saving to flash is put off a few seconds and skipped when nothing
// changed, so a burst of edits wears the flash once.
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

static void write_nvs(const char *buf, size_t len)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, list not saved");
        return;
    }
    if (nvs_set_blob(h, "shopping", buf, len) != ESP_OK || nvs_commit(h) != ESP_OK) {
        ESP_LOGW(TAG, "list not saved");
    }
    nvs_close(h);
}

#define SAVE_DELAY_MS 3000  // edits closer together than this are saved once

static SemaphoreHandle_t s_save_lock;  // guards s_pending
static TaskHandle_t s_save_task;
static char s_pending[SHOP_STORE_MAX];
static size_t s_pending_len;

static void save_task(void *arg)
{
    static char buf[SHOP_STORE_MAX];
    while (true) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        vTaskDelay(pdMS_TO_TICKS(SAVE_DELAY_MS));
        ulTaskNotifyTake(pdTRUE, 0);  // edits made meanwhile are in s_pending too
        xSemaphoreTake(s_save_lock, portMAX_DELAY);
        size_t len = s_pending_len;
        memcpy(buf, s_pending, len);
        xSemaphoreGive(s_save_lock);
        if (len == s_saved_len && memcmp(buf, s_saved, len) == 0) continue;  // e.g. ticked and unticked
        write_nvs(buf, len);
        memcpy(s_saved, buf, len);
        s_saved_len = len;
    }
}

// Called by shopping.c with display_lock() held, which also serialises the set-up here.
void shop_store_save(const char *buf, size_t len)
{
    if (len > sizeof(s_pending)) return;  // can't happen: shopping.c never makes more
    if (!s_save_task) {
        s_save_lock = xSemaphoreCreateMutex();
        if (!s_save_lock || xTaskCreate(save_task, "shop_save", 3072, NULL, 2, &s_save_task) != pdPASS) {
            s_save_task = NULL;
            write_nvs(buf, len);  // no task: save right away
            return;
        }
    }
    xSemaphoreTake(s_save_lock, portMAX_DELAY);
    memcpy(s_pending, buf, len);
    s_pending_len = len;
    xSemaphoreGive(s_save_lock);
    xTaskNotifyGive(s_save_task);
}

// ---- http --------------------------------------------------------------------------
// Call with display_lock() held. The caller frees the result.
static char *list_json(void)
{
    cJSON *root = cJSON_CreateObject();
    cJSON *items = cJSON_AddArrayToObject(root, "items");
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        cJSON *o = cJSON_CreateObject();
        cJSON_AddNumberToObject(o, "id", it->id);
        cJSON_AddStringToObject(o, "text", it->text);
        cJSON_AddBoolToObject(o, "done", it->done);
        cJSON_AddItemToArray(items, o);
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

// Every handler starts here. A page on evil.example can make the browser
// resolve evil.example to the board and then read the list "same-origin"; the
// Host header still says evil.example, so it is refused.
static bool host_refused(httpd_req_t *req)
{
    if (hub_server_host_ok(req)) return false;
    ESP_LOGW(TAG, "request for another host name refused");
    httpd_resp_set_status(req, "421 Misdirected Request");
    httpd_resp_set_type(req, "text/plain");
    httpd_resp_sendstr(req, "unknown host name; use http://" CONFIG_BUREAU_HOSTNAME ".local\n");
    return true;
}

static esp_err_t page_handler(httpd_req_t *req)
{
    if (host_refused(req)) return ESP_OK;
    httpd_resp_set_type(req, "text/html; charset=utf-8");
    httpd_resp_set_hdr(req, "X-Frame-Options", "DENY");  // no framing by other sites' pages
    return httpd_resp_send(req, page_start, page_end - page_start - 1);  // without the final 0
}

static esp_err_t list_handler(httpd_req_t *req)
{
    if (host_refused(req)) return ESP_OK;
    display_lock();
    char *json = list_json();
    display_unlock();
    return send_json(req, json);
}

// A browser page may only POST here if it was served by the board itself.
// Browsers always send Origin with a POST; curl and the like send none.
static bool same_origin(httpd_req_t *req)
{
    char origin[96], host[96];
    size_t olen = httpd_req_get_hdr_value_len(req, "Origin");
    if (olen == 0) return true;
    if (olen >= sizeof(origin) || httpd_req_get_hdr_value_str(req, "Origin", origin, sizeof(origin)) != ESP_OK ||
        httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) != ESP_OK) {
        return false;
    }
    return hub_same_origin(origin, host);
}

// At most a burst of 10 commands, then 2 a second. Only the httpd task calls this.
static bool rate_ok(void)
{
    static int64_t last_us;
    static int tokens = 10;
    int64_t now = esp_timer_get_time();
    int refill = (int)((now - last_us) / 500000);
    if (refill > 0) {
        tokens = tokens + refill > 10 ? 10 : tokens + refill;
        last_us = now;
    }
    if (tokens == 0) return false;
    tokens--;
    return true;
}

static esp_err_t command_handler(httpd_req_t *req)
{
    if (host_refused(req)) return ESP_OK;
    if (!same_origin(req)) {
        ESP_LOGW(TAG, "command from another site refused");
        return httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "cross-site request");
    }
    if (!rate_ok()) {
        httpd_resp_set_status(req, "429 Too Many Requests");
        return httpd_resp_sendstr(req, "slow down");
    }
    char body[8 + 4 * SHOP_TEXT_LEN];
    if (req->content_len >= sizeof(body)) {
        return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "too long");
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

void shopping_web_register(httpd_handle_t server)
{
    static const httpd_uri_t page = {.uri = "/", .method = HTTP_GET, .handler = page_handler};
    static const httpd_uri_t list = {.uri = "/api/shopping", .method = HTTP_GET, .handler = list_handler};
    static const httpd_uri_t command = {.uri = "/api/shopping", .method = HTTP_POST, .handler = command_handler};
    httpd_register_uri_handler(server, &page);
    httpd_register_uri_handler(server, &list);
    httpd_register_uri_handler(server, &command);
}
