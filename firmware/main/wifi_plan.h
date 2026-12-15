// Wi-Fi plan: which network to try next and how, how long to wait after a round that failed, what
// a connection teaches, and when to offer the set-up screen. The rounds the board makes by itself
// and the joins from the set-up screen both go through it.
//
// net.c is the radio: it scans, makes each attempt, reports how it went, and owns the list's lock
// and its saving. Pure: no radio, clock or flash (firmware/tests/test_wifi_plan.c).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "wifi_store.h"

#define WIFI_BACKOFF_MAX_S 30

typedef enum { WIFI_FROM_SAVED, WIFI_FROM_MENUCONFIG, WIFI_FROM_SETUP } wifi_from_t;

// One attempt. Holds a password: the caller wipes it once the attempt is over.
typedef struct {
    char ssid[WIFI_SSID_MAX + 1];
    char pass[WIFI_PASS_MAX + 1];
    uint8_t authmode;  // WIFI_MIN_*, the weakest to accept
    bool pmf_required;
    uint8_t from;      // wifi_from_t
} wifi_try_t;

typedef struct {
    const char *menu_ssid, *menu_pass;  // the network set in menuconfig; "" = none
    uint32_t start_ms, setup_after_ms;
    bool ever;     // connected at least once since start-up, to a network it can try again
    bool offered;  // set-up, once per start-up
    uint8_t backoff_s;
    // The round under way: `order` indexes the saved list; after it comes the menuconfig network.
    int8_t order[WIFI_STORE_MAX];
    uint8_t n, next;
} wifi_plan_t;

void wifi_plan_init(wifi_plan_t *p, const char *menu_ssid, const char *menu_pass, uint32_t setup_after_ms,
                    uint32_t now_ms);

// ---- rounds: every candidate once --------------------------------------------------------------
// False: no network to try at all.
bool wifi_plan_any(const wifi_plan_t *p, const wifi_list_t *l);
void wifi_plan_round(wifi_plan_t *p, const wifi_list_t *l, const wifi_seen_t *seen, int n_seen);
// The round's next attempt, best first. False: the round is over.
bool wifi_plan_next(wifi_plan_t *p, const wifi_list_t *l, wifi_try_t *out);
// How long to wait after a round that failed: 1 s, 2 s, 4 s ... WIFI_BACKOFF_MAX_S, so a missing
// access point doesn't keep the radio busy.
uint32_t wifi_plan_wait_ms(wifi_plan_t *p);

// ---- the set-up screen ---------------------------------------------------------------------------
// The attempt for a network picked or named there. No password typed: the saved one, or else
// menuconfig's. `scanned_auth`: the WIFI_MIN_* the scan saw.
void wifi_plan_join(const wifi_plan_t *p, const wifi_list_t *l, const char *ssid, const char *typed,
                    uint8_t scanned_auth, wifi_try_t *out);
// True when the set-up screen should be offered now, once per start-up: there is no network to
// try, or a round failed and nothing has connected for setup_after_ms. Ask only when the screen
// can open, for the one offer is then used.
bool wifi_plan_offer_setup(wifi_plan_t *p, const wifi_list_t *l, uint32_t now_ms);

// ---- what happened ---------------------------------------------------------------------------------
typedef enum { WIFI_KEEP_AS_IS, WIFI_KEEP_SAVE, WIFI_KEEP_REFUSED } wifi_keep_t;
// The attempt connected; `wpa3`: the access point uses WPA3 only. Remembers the network (one
// joined on the set-up screen with its password) and the security it showed, never a weaker one.
// Returns whether the list now needs saving, or could not take the network.
wifi_keep_t wifi_plan_connected(wifi_plan_t *p, wifi_list_t *l, const wifi_try_t *t, bool wpa3);
// The connection dropped: the next round's waits start short again.
void wifi_plan_lost(wifi_plan_t *p);
