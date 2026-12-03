// What the board's two web listeners serve (docs/adr/0004). Pure data, so the host tests
// (firmware/tests/test_hub.c) check every row; hub_server.c registers the listeners from this
// table and holds the handlers.
#pragma once

#include <stdbool.h>
#include <stddef.h>

#include "hub_proto.h"

// The handler a row calls (hub_server.c maps each to its function).
typedef enum {
    HUB_H_WS,
    HUB_H_SHOPPING_PAGE,
    HUB_H_SHOPPING_LIST,
    HUB_H_SHOPPING_COMMAND,
    HUB_H_UPDATE,
    HUB_H_UPDATE_REQUEST,
    HUB_H_UPDATE_STATUS,
    HUB_H_DEBUG_SCREENSHOT,
    HUB_H_DEBUG_PERF,
    HUB_H_COUNT,
} hub_handler_t;

typedef struct {
    const char *path;
    bool post;              // POST; otherwise GET
    hub_handler_t handler;
    hub_route_kind_t kind;  // who may call it (hub_route_gate)
    bool plain;             // port 80 may serve it
    bool tls;               // served on :443
    bool websocket;
} hub_route_t;

extern const hub_route_t HUB_ROUTES[];
extern const size_t HUB_ROUTE_COUNT;

// How many rows a listener registers: the max_uri_handlers its config must allow.
size_t hub_route_slots(bool tls);
