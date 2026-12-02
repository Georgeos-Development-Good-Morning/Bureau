#pragma once

#include "esp_http_server.h"

// Firmware updates over Wi-Fi: the handler of POST /update (hub_server.c's route table). The
// body is a new firmware image (bureau.bin), sent with `bureau update bureau.bin`. The route
// gate has already checked the caller (a paired computer's X-Bureau-Token, never a web page)
// and ota_ask.h has the "Allow?" answer. The image must be a Bureau build (same ESP-IDF project
// name) for this chip; with the sdkconfig.signed profile it must also be signed with the
// running firmware's key.
esp_err_t ota_update_handler(httpd_req_t *req);

// The running firmware just arrived and is not confirmed yet (no update can be written until it
// is): sends 503 "try again in N s" and returns true. Called before an Allow is asked or spent.
bool ota_refuse_if_unconfirmed(httpd_req_t *req);

// Call once at start-up. After an update, the new firmware is only kept for
// good once it has run 30 s with Wi-Fi and the web server up; otherwise the
// next restart (a crash included) returns to the previous one.
void ota_confirm_when_healthy(void);
