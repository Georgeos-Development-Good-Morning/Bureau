#pragma once

#include "esp_http_server.h"

// Firmware updates over Wi-Fi. Adds POST /update to the board's web server:
// the body is a new firmware image (bureau.bin), and the X-Bureau-Token
// header must carry the companion token. Sent with `bureau update bureau.bin`.
// Refused while the token is empty or the default "change-me". The image must
// be a Bureau build (same ESP-IDF project name) for this chip.
void ota_register(httpd_handle_t server);

// Call once at start-up. After an update, the new firmware is only kept for
// good once it has run 30 s with Wi-Fi and the web server up; otherwise the
// next restart (a crash included) returns to the previous one.
void ota_confirm_when_healthy(void);
