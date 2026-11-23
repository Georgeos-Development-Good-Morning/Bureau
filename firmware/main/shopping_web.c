// The shopping list over HTTP, for a phone on the same Wi-Fi:
//
//   GET  /               the page (web/shopping.html)
//   GET  /api/shopping   {"items":[{"id":1,"text":"Milk","done":false}, ...]}
//   POST /api/shopping   body is one command; the reply is the list as above
//                          add<TAB>text    toggle<TAB>id    remove<TAB>id    clear
//
// There is no password: anyone on the network can edit the list. See PROTOCOL.md.
#include "shopping_web.h"

#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "display.h"
#include "esp_log.h"
#include "nvs.h"
#include "shopping.h"
#include "ui.h"

static const char *TAG = "shopping";

extern const char page_start[] asm("_binary_shopping_html_start");
extern const char page_end[] asm("_binary_shopping_html_end");

// ---- storage (NVS) -----------------------------------------------------------------
size_t shop_store_load(char *buf, size_t cap)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return 0;  // nothing saved yet
    size_t len = cap;
    if (nvs_get_blob(h, "shopping", buf, &len) != ESP_OK) len = 0;
    nvs_close(h);
    return len;
}

void shop_store_save(const char *buf, size_t len)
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
    esp_err_t err = httpd_resp_sendstr(req, json);
    free(json);
    return err;
}

static esp_err_t page_handler(httpd_req_t *req)
{
    httpd_resp_set_type(req, "text/html; charset=utf-8");
    return httpd_resp_send(req, page_start, page_end - page_start - 1);  // without the final 0
}

static esp_err_t list_handler(httpd_req_t *req)
{
    display_lock();
    char *json = list_json();
    display_unlock();
    return send_json(req, json);
}

static esp_err_t command_handler(httpd_req_t *req)
{
    char body[8 + 4 * SHOP_TEXT_LEN];
    if (req->content_len >= sizeof(body)) {
        return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "too long");
    }
    size_t got = 0;
    while (got < req->content_len) {
        int n = httpd_req_recv(req, body + got, req->content_len - got);
        if (n <= 0) return ESP_FAIL;
        got += (size_t)n;
    }
    body[got] = 0;

    char *arg = strchr(body, '\t');
    if (arg) *arg++ = 0;
    uint16_t id = arg ? (uint16_t)strtoul(arg, NULL, 10) : 0;

    display_lock();
    bool changed = false;
    if (strcmp(body, "add") == 0) changed = shopping_add(arg);
    else if (strcmp(body, "toggle") == 0) changed = shopping_toggle(id);
    else if (strcmp(body, "remove") == 0) changed = shopping_remove(id);
    else if (strcmp(body, "clear") == 0) changed = shopping_clear_done();
    if (changed) ui_shopping_changed();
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
