// The board's routes and its listeners' socket rule. See hub_routes.h.
#include "hub_routes.h"

#include "sdkconfig.h"

// `plain` is the "port 80 may serve this" column. Phase 6 of docs/WSS_PLAN.md (no plaintext /ws,
// /update, /debug) is flipping the three PLAIN_* values below to false; the gate then refuses
// those routes on port 80 too (the routes are not registered there at all).
// `tls`: served on :443. The shopping page is plain only: a phone browser would warn about the
// self-signed certificate on every visit.
#define PLAIN_WS     true
#define PLAIN_UPDATE true
#define PLAIN_DEBUG  true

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

int hub_sock_evict(const hub_sock_t *socks, size_t n, size_t limit)
{
    if (n <= limit) return -1;
    const hub_sock_t *oldest = NULL;
    for (size_t i = 0; i < n; i++) {
        if (socks[i].trusted) continue;
        if (!oldest || (int32_t)(socks[i].seq - oldest->seq) < 0) oldest = &socks[i];
    }
    return oldest ? oldest->fd : -1;
}
