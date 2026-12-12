// The board's routes. See hub_routes.h.
#include "hub_routes.h"

#include <string.h>

#include "sdkconfig.h"

// `plain` is the "port 80 may serve this" column. Phase 6 of docs/WSS_PLAN.md: no plaintext /ws,
// /update or /debug. Those rows are not registered on port 80 at all (the gate would refuse them
// there too), and port 80 answers them with hub_route_plain_refusal() instead of a bare 404.
// `tls`: served on :443. The shopping page is plain only: a phone browser would warn about the
// self-signed certificate on every visit.
#define PLAIN_WS     false
#define PLAIN_UPDATE false
#define PLAIN_DEBUG  false

const hub_route_t HUB_ROUTES[] = {
    {"/ws", false, HUB_H_WS, HUB_ROUTE_WS, PLAIN_WS, true, true},
#ifdef CONFIG_BUREAU_SHOPPING
    {"/", false, HUB_H_SHOPPING_PAGE, HUB_ROUTE_PAGE, true, false, false},
    {"/api/shopping", false, HUB_H_SHOPPING_LIST, HUB_ROUTE_PAGE, true, false, false},
    {"/api/shopping", true, HUB_H_SHOPPING_COMMAND, HUB_ROUTE_PAGE_POST, true, false, false},
#endif
    {"/update", true, HUB_H_UPDATE, HUB_ROUTE_UPDATE, PLAIN_UPDATE, true, false},
    {"/update/request", true, HUB_H_UPDATE_REQUEST, HUB_ROUTE_UPDATE, PLAIN_UPDATE, true, false},
    {"/update/status", false, HUB_H_UPDATE_STATUS, HUB_ROUTE_UPDATE, PLAIN_UPDATE, true, false},
    {"/debug/screenshot", false, HUB_H_DEBUG_SCREENSHOT, HUB_ROUTE_DEBUG, PLAIN_DEBUG, true, false},
    {"/debug/perf", false, HUB_H_DEBUG_PERF, HUB_ROUTE_DEBUG, PLAIN_DEBUG, true, false},
};
const size_t HUB_ROUTE_COUNT = sizeof(HUB_ROUTES) / sizeof(HUB_ROUTES[0]);

size_t hub_route_slots(bool tls)
{
    size_t n = 0;
    for (size_t i = 0; i < HUB_ROUTE_COUNT; i++) n += tls ? HUB_ROUTES[i].tls : HUB_ROUTES[i].plain;
    return n;
}

hub_after_gate_t hub_route_after_gate(hub_route_kind_t kind)
{
    switch (kind) {
    case HUB_ROUTE_WS: return HUB_AFTER_KEEP;
    case HUB_ROUTE_UPDATE:
    case HUB_ROUTE_DEBUG: return HUB_AFTER_TRUST;
    case HUB_ROUTE_PAGE:
    case HUB_ROUTE_PAGE_POST: break;
    }
    return HUB_AFTER_CLOSE;
}

const char *hub_route_plain_refusal(const char *uri)
{
    if (!uri) return NULL;
    size_t len = strcspn(uri, "?#");
    for (size_t i = 0; i < HUB_ROUTE_COUNT; i++) {
        const hub_route_t *r = &HUB_ROUTES[i];
        if (r->tls && !r->plain && strlen(r->path) == len && strncmp(uri, r->path, len) == 0) {
            return "this needs a secure connection (https on port 443): update the companion and pair again (bureau pair)";
        }
    }
    return NULL;
}
