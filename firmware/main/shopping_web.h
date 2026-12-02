#pragma once

#include "esp_http_server.h"

// The shopping list page (GET /) and its API (GET and POST /api/shopping): the handlers of
// hub_server.c's route table, which has already decided who may call them (the board's own Host;
// a command also from a page of its own site). Also holds the list's flash storage.
esp_err_t shopping_page_handler(httpd_req_t *req);
esp_err_t shopping_list_handler(httpd_req_t *req);
esp_err_t shopping_command_handler(httpd_req_t *req);
