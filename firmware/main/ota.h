#pragma once

#include "esp_http_server.h"

// Firmware updates over Wi-Fi. Adds POST /update to the board's web server:
// the body is a new firmware image (bureau.bin), and the X-Bureau-Token
// header must carry a companion token (paired, or set in menuconfig). Sent with
// `bureau update bureau.bin`. Refused while no token exists, and for any request
// with an Origin header (web pages). The image must be a Bureau build (same
// ESP-IDF project name) for this chip; with the sdkconfig.signed profile it must
// also be signed with the running firmware's key.
void ota_register(httpd_handle_t server);

// Call once at start-up. After an update, the new firmware is only kept for
// good once it has run 30 s with Wi-Fi and the web server up; otherwise the
// next restart (a crash included) returns to the previous one.
void ota_confirm_when_healthy(void);
