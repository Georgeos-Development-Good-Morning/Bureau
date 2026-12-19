// Saved Wi-Fi networks: up to WIFI_STORE_MAX, kept in NVS as one blob.
//
// Passwords never leave this module except to esp_wifi_set_config(), and are
// never logged. The first half (the list itself) is pure C, built on the host
// by firmware/tests with WIFI_STORE_HOST_TEST.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "pending_save.h"

#define WIFI_STORE_MAX 5
#define WIFI_SSID_MAX  32  // bytes
#define WIFI_PASS_MAX  64  // bytes (64 = a raw hex PSK)

enum { WIFI_MIN_OPEN, WIFI_MIN_WEP, WIFI_MIN_WPA2, WIFI_MIN_WPA3 };

typedef struct {
    char ssid[WIFI_SSID_MAX + 1];
    char pass[WIFI_PASS_MAX + 1];  // "" = open network
    uint8_t authmode;             // WIFI_MIN_*; stored independently of the IDF enum
    uint8_t pmf_required;
    uint32_t last_ok;              // when it last connected, as a sequence number; 0 = never
} wifi_net_t;

typedef struct {
    uint8_t version;               // WIFI_STORE_VERSION once loaded or saved
    uint8_t n;
    uint32_t seq;                  // the last last_ok handed out
    wifi_net_t net[WIFI_STORE_MAX];
} wifi_list_t;

#define WIFI_STORE_VERSION 2

// 1-32 bytes, no control characters.
bool wifi_ssid_valid(const char *ssid);
// "" (open), 8-63 printable ASCII characters (WPA passphrase), 5 or 13 (WEP), or 64 hex digits.
bool wifi_pass_valid(const char *pass);
uint8_t wifi_default_auth(const char *pass);
uint8_t wifi_auth_for_join(const char *pass, uint8_t scanned_auth, bool has_saved,
                           uint8_t saved_auth, bool saved_pmf, bool use_saved, bool *pmf_required);
// A join with no password typed (none asked for, or left empty for a hidden network) uses the saved
// one if there is one: an open network with a saved network's name must not replace it.
bool wifi_join_uses_saved(const char *pass);

int wifi_list_find(const wifi_list_t *l, const char *ssid);
// Adds a network or changes its password. When the list is full, the network
// that connected least recently (never-connected ones first) makes room.
// False if the SSID or password is not valid.
bool wifi_list_put(wifi_list_t *l, const char *ssid, const char *pass);
bool wifi_list_forget(wifi_list_t *l, const char *ssid);
// `ssid` just connected. True if that changed the list (it was not already the
// most recent), i.e. it needs saving: a board that reconnects to the same
// network every day doesn't write flash every time.
bool wifi_list_mark_ok(wifi_list_t *l, const char *ssid);
// Checks a list read back from flash. False: discard it.
bool wifi_list_valid(const wifi_list_t *l);
bool wifi_list_upgrade(wifi_list_t *l);

// A network seen in a scan.
typedef struct {
    char ssid[WIFI_SSID_MAX + 1];
    int rssi;  // dBm
} wifi_seen_t;

// The order in which to try the saved networks: those seen in the scan first,
// the one that connected most recently first, then by signal strength; then
// those not seen (they may hide their name), most recent first. Writes up to
// WIFI_STORE_MAX indices into `order`; returns how many.
int wifi_list_order(const wifi_list_t *l, const wifi_seen_t *seen, int n_seen, int *order);

// The list as a Pending save (pending_save.h, the fourth one after settings, the shopping list
// and the pairing book): a change to the list is written at once, and a write that fails is
// tried again by itself, less and less often, with the list as it is by then. The caller owns the
// list and the lock around it, and the clock; `write` is wifi_store_save on the board.
typedef bool (*wifi_write_fn)(const wifi_list_t *l);
typedef struct {
    pending_save_t p;
} wifi_save_t;
#define WIFI_SAVE_INIT {PENDING_SAVE_INIT(1000, false)}
// The list changed.
void wifi_save_edited(wifi_save_t *s, uint32_t now_ms);
// ms until a write is due: 0 now, -1 nothing to write.
int32_t wifi_save_due_ms(const wifi_save_t *s, uint32_t now_ms);
// A wait of `ms` (UINT32_MAX: no limit) cut short at the next write that is due, so a waiting task
// wakes in time to retry it.
uint32_t wifi_save_wait_ms(const wifi_save_t *s, uint32_t now_ms, uint32_t ms);
// Writes the list if a write is pending (due or not: before a restart, right after a change).
// True when there was nothing to write or the write worked; false: it is still pending.
bool wifi_save_flush(wifi_save_t *s, const wifi_list_t *l, uint32_t now_ms, wifi_write_fn write);

#ifndef WIFI_STORE_HOST_TEST
// ---- on the board (NVS) ------------------------------------------------------------------
// Empty list when nothing (valid) is saved.
void wifi_store_load(wifi_list_t *l);
bool wifi_store_save(const wifi_list_t *l);
#endif
