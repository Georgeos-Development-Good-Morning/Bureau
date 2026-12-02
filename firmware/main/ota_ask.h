#pragma once

#include <stdbool.h>

#include "esp_http_server.h"

// The "Allow?" question before a firmware update, on the web server's side (ota.c writes the
// image; the decision itself is ota_consent.h; the dialog is drawn by ui.c).
//
//   POST /update/request   a computer asks; the board shows the dialog; the answer says how to ask again
//   GET  /update/status    where the question stands (short: the web server's task is never held)
//
// Who may call them is the route gate's business (hub_server.c), not theirs.

// Once, before either server takes requests.
void ota_ask_init(void);

esp_err_t ota_ask_request_handler(httpd_req_t *req);
esp_err_t ota_ask_status_handler(httpd_req_t *req);

// For POST /update, before the image is read: may this request send it? True when it carries the
// grant it was given (spent here), or, with "Confirm updates here" off, when it needs none. A
// computer from before the question existed sends no grant: it gets the question too and its
// request waits for the tap, which holds this web server's one task meanwhile (companions ask
// first now). `forced`: X-Bureau-Force: 1; the grant must be for an older image (the question said
// so). When false, the refusal has been sent.
bool ota_ask_admit(httpd_req_t *req, bool forced);
