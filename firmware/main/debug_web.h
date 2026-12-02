#pragma once

#include "esp_http_server.h"

// Two read-only pages for a computer on the same network that holds the board's token:
//   GET /debug/screenshot   the screen as a BMP (800x480, RGB565), streamed from the frame buffer
//   GET /debug/perf         JSON: frame timing, touch counters, heap, uptime, stack
// Both answer only while "Debug pages" is on in Settings > Computer (off by default), only with
// a paired computer's token in X-Bureau-Token, and never to a web page of another site. A
// screenshot shows whatever is on screen. Fetched with `bureau screenshot` and `bureau perf`.
// The screenshot is taken in a few chunks, each between two LVGL refreshes, so a screen that
// is animating can show a seam between chunks. See docs/SECURITY.md.
//
// The idea (and the name of the page) comes from Desk Hub's /debug/screenshot and /debug/perf
// (https://github.com/zacharyinserra/deskhub, MIT); this version is token-protected.
// The handlers of the route table (hub_server.c), which has already decided who may call them.
esp_err_t debug_screenshot_handler(httpd_req_t *req);
esp_err_t debug_perf_handler(httpd_req_t *req);
