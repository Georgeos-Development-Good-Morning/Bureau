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
// The list is kept in flash by shop_store.c.
#include "shopping_web.h"

#include <stdlib.h>

#include "cJSON.h"
#include "display.h"
#include "esp_timer.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "shopping.h"
#include "ui.h"

extern const char page_start[] asm("_binary_shopping_html_start");
extern const char page_end[] asm("_binary_shopping_html_end");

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
