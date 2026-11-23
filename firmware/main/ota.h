#pragma once

#include "esp_http_server.h"

// Firmware updates over Wi-Fi. Adds POST /update to the board's web server:
// the body is a new firmware image (bureau.bin), and the X-Bureau-Token
// header must carry the companion token. Sent with `bureau update bureau.bin`.
void ota_register(httpd_handle_t server);

// Call once at start-up. After an update, the new firmware is only kept for
// good once it has got back onto Wi-Fi; otherwise the next restart returns to
// the previous one.
void ota_confirm_when_healthy(void);
