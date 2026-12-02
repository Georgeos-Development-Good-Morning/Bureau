// See debug_web.h. Both handlers run in a web server task, like POST /update.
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

static const char *TAG = "debug";

#define ROWS_PER_CHUNK 8   // 8 rows of 1600 bytes: one 12.5 KB buffer in PSRAM, freed afterwards

static esp_err_t refuse(httpd_req_t *req, httpd_err_code_t code, const char *why)
{
    ESP_LOGW(TAG, "debug page refused: %s", why);
    return httpd_resp_send_err(req, code, why);
}

esp_err_t debug_screenshot_handler(httpd_req_t *req)
{
    httpd_resp_set_hdr(req, "X-Content-Type-Options", "nosniff");
    if (display_is_sensitive()) return refuse(req, HTTPD_403_FORBIDDEN, "screen is showing sensitive input");
    uint8_t hdr[HUB_BMP_HEADER];
    if (hub_bmp_header(hdr, sizeof(hdr), BOARD_WIDTH, BOARD_HEIGHT) == 0) {
        return refuse(req, HTTPD_500_INTERNAL_SERVER_ERROR, "screen size");
    }
    size_t row_bytes = (size_t)BOARD_WIDTH * 2;
    uint8_t *buf = heap_caps_malloc(row_bytes * ROWS_PER_CHUNK, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return refuse(req, HTTPD_500_INTERNAL_SERVER_ERROR, "out of memory");

    if (display_is_sensitive()) {
        free(buf);
        return refuse(req, HTTPD_403_FORBIDDEN, "screen is showing sensitive input");
    }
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

esp_err_t debug_perf_handler(httpd_req_t *req)
{
    httpd_resp_set_hdr(req, "X-Content-Type-Options", "nosniff");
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
