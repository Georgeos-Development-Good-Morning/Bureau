#pragma once

#include <stdbool.h>

#include "esp_http_server.h"

// Firmware updates over Wi-Fi: the handler of POST /update (hub_server.c's route table). The
// body is a new firmware image (bureau.bin), sent with `bureau update bureau.bin`. The route
// gate has already checked the caller (a paired computer's X-Bureau-Token, never a web page)
// and ota_ask.h has the "Allow?" answer. The image must be a Bureau build (same ESP-IDF project
// name) for this chip; with the sdkconfig.signed profile it must also be signed with the
// running firmware's key.
esp_err_t ota_update_handler(httpd_req_t *req);

// Call first at start-up. While a new firmware is on trial, one that hangs with a processor busy
// restarts (and so returns to the previous one) instead of sitting there.
void ota_trial_begin(void);

// Call once, before the screen starts. After an update, the new firmware is only kept for
// good once it has run 30 s with Wi-Fi and the web server up and its screen working; otherwise
// the next restart (a crash included) returns to the previous one. A screen hung for a minute
// is such a restart.
void ota_confirm_when_healthy(void);

// True from start-up while this firmware is on trial, until the moment it is confirmed (any task).
// `welcome` and `busy` tell the companion.
bool ota_firmware_on_trial(void);
