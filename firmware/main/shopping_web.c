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
// header must match the Host). Here, with a status and a sentence: more than a few commands a
// second (429), a long body (413), and an add with no text (400) or to a full list (409).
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

static esp_err_t refuse(httpd_req_t *req, const char *status, const char *why)
{
    httpd_resp_set_status(req, status);
    httpd_resp_set_type(req, "text/plain");
    httpd_resp_set_hdr(req, "Cache-Control", "no-store");
    return httpd_resp_sendstr(req, why);
}

// A body longer than a command is still read up to this, so that its sender hears why it was
// refused; past it the connection is just closed.
#define BODY_READ_MAX 2048

// The whole body is read before any answer, a refusal included: closing a socket with bytes
// unread resets it, and the phone can lose the answer. Every answer then goes the same way
// (ESP_OK: route_dispatch closes the connection after it).
esp_err_t shopping_command_handler(httpd_req_t *req)
{
    char body[8 + 4 * SHOP_TEXT_LEN];
    size_t left = req->content_len, got = 0;
    bool fits = left < sizeof(body);
    if (left > BODY_READ_MAX) {
        refuse(req, "413 Content Too Large", "too long");
        return ESP_FAIL;
    }
    while (left > 0) {
        int n = httpd_req_recv(req, fits ? body + got : body, left < sizeof(body) ? left : sizeof(body));
        if (n == HTTPD_SOCK_ERR_TIMEOUT) httpd_resp_send_408(req);
        if (n <= 0) return ESP_FAIL;  // the rest is not coming: closed now
        got += (size_t)n;
        left -= (size_t)n;
    }
    if (!rate_ok()) return refuse(req, "429 Too Many Requests", "slow down");
    if (!fits) return refuse(req, "413 Content Too Large", "too long");
    body[got] = 0;

    display_lock();
    shop_result_t r = shopping_command(body);
    if (r == SHOP_CHANGED) ui_shopping_changed();
    const char *why, *status = shopping_refusal(r, &why);
    char *json = status ? NULL : list_json();
    display_unlock();
    return status ? refuse(req, status, why) : send_json(req, json);
}
