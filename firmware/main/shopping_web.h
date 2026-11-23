#pragma once

#include "esp_http_server.h"

// Adds the shopping list page (GET /) and its API (GET and POST /api/shopping)
// to the board's web server. Also holds the list's flash storage.
void shopping_web_register(httpd_handle_t server);
