// See debug_web.h. Both handlers run in the web server task, like POST /update.
#include "debug_web.h"

#include <stdlib.h>
#include <string.h>

#include "board.h"
#include "cJSON.h"
#include "display.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "pair.h"
#include "settings.h"
#include "ui_model.h"

static const char *TAG = "debug";

#define ROWS_PER_CHUNK 8   // 8 rows of 1600 bytes: one 12.5 KB buffer in PSRAM, freed afterwards

static esp_err_t refuse(httpd_req_t *req, httpd_err_code_t code, const char *why)
{
    ESP_LOGW(TAG, "debug page refused: %s", why);
    return httpd_resp_send_err(req, code, why);
}

// True if the request may have the page; otherwise the refusal is already sent.
static bool allowed(httpd_req_t *req, esp_err_t *sent)
{
    char origin[96] = "", host[96] = "", token[80] = "";
    // An Origin or Host that doesn't fit is not one of ours: pass something that fails the check.
    bool origin_fits = httpd_req_get_hdr_value_len(req, "Origin") < sizeof(origin);
    if (origin_fits) httpd_req_get_hdr_value_str(req, "Origin", origin, sizeof(origin));
    if (httpd_req_get_hdr_value_len(req, "Host") < sizeof(host)) httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host));
    switch (hub_debug_gate(g_ui.set.on[SET_DEBUG], origin_fits && hub_server_host_ok(req), origin, host,
                           !pair_no_credentials())) {
    case HUB_DEBUG_OFF:
        *sent = refuse(req, HTTPD_403_FORBIDDEN, "debug pages are off (Settings > Computer)");
        return false;
    case HUB_DEBUG_FOREIGN:
        *sent = refuse(req, HTTPD_403_FORBIDDEN, "not from a web page");
        return false;
    case HUB_DEBUG_UNPAIRED:
        *sent = refuse(req, HTTPD_403_FORBIDDEN, "pair a computer first (bureau pair)");
        return false;
    default: break;
    }
    if (httpd_req_get_hdr_value_str(req, "X-Bureau-Token", token, sizeof(token)) != ESP_OK ||
        !hub_server_req_token_ok(req, token)) {  // a wrong token pauses this sender only
        *sent = refuse(req, HTTPD_401_UNAUTHORIZED, "bad token");
        return false;
    }
    return true;
}

static esp_err_t screenshot_handler(httpd_req_t *req)
{
    esp_err_t sent;
    if (!allowed(req, &sent)) return sent;
    uint8_t hdr[HUB_BMP_HEADER];
    if (hub_bmp_header(hdr, sizeof(hdr), BOARD_WIDTH, BOARD_HEIGHT) == 0) {
        return refuse(req, HTTPD_500_INTERNAL_SERVER_ERROR, "screen size");
    }
    size_t row_bytes = (size_t)BOARD_WIDTH * 2;
    uint8_t *buf = heap_caps_malloc(row_bytes * ROWS_PER_CHUNK, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return refuse(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");

    httpd_resp_set_type(req, "image/bmp");
    httpd_resp_set_hdr(req, "Cache-Control", "no-store");
    esp_err_t err = httpd_resp_send_chunk(req, (const char *)hdr, sizeof(hdr));
    for (int y = 0; err == ESP_OK && y < BOARD_HEIGHT; y += ROWS_PER_CHUNK) {
        int n = BOARD_HEIGHT - y < ROWS_PER_CHUNK ? BOARD_HEIGHT - y : ROWS_PER_CHUNK;
        if (!display_read_rows(y, n, buf)) {
            err = ESP_FAIL;
            break;
        }
        err = httpd_resp_send_chunk(req, (const char *)buf, row_bytes * (size_t)n);
    }
    free(buf);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "screenshot not sent: %s", esp_err_to_name(err));
        return err;  // the half-sent reply is dropped with the socket
    }
    return httpd_resp_send_chunk(req, NULL, 0);
}

static esp_err_t perf_handler(httpd_req_t *req)
{
    esp_err_t sent;
    if (!allowed(req, &sent)) return sent;
    hub_diag_t d;
    hub_server_collect_diag(&d);
    perf_snapshot_t p;
    display_perf_snapshot(&p);
    cJSON *root = cJSON_CreateObject();
    char *json = NULL;
    if (root) {
        hub_perf_fill(root, &d, &p, display_lvgl_stack_free());
        json = cJSON_PrintUnformatted(root);
        cJSON_Delete(root);
    }
    if (!json) return refuse(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");
    httpd_resp_set_type(req, "application/json");
    httpd_resp_set_hdr(req, "Cache-Control", "no-store");
    esp_err_t err = httpd_resp_sendstr(req, json);
    free(json);
    return err;
}

void debug_web_register(httpd_handle_t server)
{
    static const httpd_uri_t shot = {.uri = "/debug/screenshot", .method = HTTP_GET, .handler = screenshot_handler};
    static const httpd_uri_t perf = {.uri = "/debug/perf", .method = HTTP_GET, .handler = perf_handler};
    httpd_register_uri_handler(server, &shot);
    httpd_register_uri_handler(server, &perf);
}
