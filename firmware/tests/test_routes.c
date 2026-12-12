// The route table (main/hub_routes.c) in each build option host code can see: built twice by
// build.sh, with CONFIG_BUREAU_SHOPPING on (the sim's sdkconfig) and off (stub_noshop/).
//
// hub_server.c's HANDLERS[] (one function per HUB_H_*) needs ESP-IDF's esp_http_server and can't
// be built here. What this checks instead: every row names a handler of this build, every
// handler of this build has a row (so a HUB_H_* added without a route, or a route left behind
// when its feature is off, fails), and each listener's slot count follows. HANDLERS[] fills the
// same set under the same #ifdef, and register_routes() on the board refuses a row whose slot is
// empty (logged, never a call through NULL).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hub_routes.h"
#include "sdkconfig.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// The handlers a build of this configuration has (as HANDLERS[] in hub_server.c).
static bool built(hub_handler_t h)
{
    switch (h) {
    case HUB_H_SHOPPING_PAGE:
    case HUB_H_SHOPPING_LIST:
    case HUB_H_SHOPPING_COMMAND:
#ifdef CONFIG_BUREAU_SHOPPING
        return true;
#else
        return false;
#endif
    case HUB_H_WS:
    case HUB_H_UPDATE:
    case HUB_H_UPDATE_REQUEST:
    case HUB_H_UPDATE_STATUS:
    case HUB_H_DEBUG_SCREENSHOT:
    case HUB_H_DEBUG_PERF:
        return true;
    case HUB_H_COUNT:
        break;
    }
    return false;  // a HUB_H_* this test doesn't know: add it above (and to HANDLERS[])
}

int main(void)
{
    size_t rows_of[HUB_H_COUNT] = {0};
    size_t plain = 0, tls = 0;
    for (size_t i = 0; i < HUB_ROUTE_COUNT; i++) {
        const hub_route_t *r = &HUB_ROUTES[i];
        CHECK((int)r->handler >= 0 && r->handler < HUB_H_COUNT);
        CHECK(built(r->handler));  // never a row whose handler slot is empty in this build
        rows_of[r->handler]++;
        plain += r->plain;
        tls += r->tls;
    }
    for (int h = 0; h < HUB_H_COUNT; h++) CHECK(built((hub_handler_t)h) == (rows_of[h] > 0));
    CHECK(hub_route_slots(false) == plain && hub_route_slots(true) == tls);
#ifdef CONFIG_BUREAU_SHOPPING
    CHECK(HUB_ROUTE_COUNT == 9 && plain == 9 && tls == 6);
    printf("route tests passed, shopping on (%d checks)\n", checks);
#else
    CHECK(HUB_ROUTE_COUNT == 6 && plain == 6 && tls == 6);
    printf("route tests passed, shopping off (%d checks)\n", checks);
#endif
    return 0;
}
