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

// What a listener does with a socket once a request on it has passed the gate.
typedef enum {
    HUB_AFTER_KEEP,   // /ws: the session decides (a hello trusts it; the pre-sign-in deadline runs)
    HUB_AFTER_TRUST,  // token routes: signed in, so the deadline goes and the long receive timeout applies
    HUB_AFTER_CLOSE,  // nobody signed in (the shopping page): `Connection: close`, closed after the reply
} hub_after_gate_t;

hub_after_gate_t hub_route_after_gate(hub_route_kind_t kind);

// The reply port 80 gives a path it doesn't serve but :443 does (a computer paired before TLS still
// knocking there): why it is refused. NULL for any other path. `uri` may carry a query.
const char *hub_route_plain_refusal(const char *uri);
