// Adapted from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Connects to Wi-Fi, starts SNTP and advertises <hostname>.local over mDNS.
//
// Networks come from the list saved on the board (wifi_store.h, set up on the
// screen) and, for compatibility, the one set in menuconfig. Saved networks in
// range are tried first, the one that worked last first, then by signal
// strength; the menuconfig one comes last. If nothing has connected
// CONFIG_BUREAU_WIFI_SETUP_AFTER_S seconds after start-up (or there is no
// network at all), the UI is asked to offer the Wi-Fi setup screen. The saved
// networks go on being tried behind it until someone touches it.
void net_start(void);
bool net_connected(void);
#define NET_IP_LEN 16
void net_ip_copy(char *out, size_t cap);
const char *net_ip(void);  // UI snapshot, call only under the display lock
// The network in use ("" when none).
void net_ssid(char *out, int cap);
// Signal of the network in use, dBm; 0 when not connected.
int net_rssi(void);

// ---- set-up from the screen (ui_setup.c) --------------------------------------------------
// None of these wait: results come back through the ui_wifi_*() calls below.
#define NET_SCAN_MAX 16
#define NET_SSID_LEN 33  // 32 bytes + 0

typedef struct {
    char ssid[NET_SSID_LEN];
    int8_t rssi;      // dBm
    bool secure;      // needs a password
    bool saved;       // in the saved list (or the menuconfig network)
    uint8_t authmode; // WIFI_MIN_* observed in the scan
} net_ap_t;

enum { NET_JOIN_OK, NET_JOIN_BAD_PASSWORD, NET_JOIN_NOT_FOUND, NET_JOIN_FAILED, NET_JOIN_NOT_SAVED };

// The set-up screen opened (`by_itself`: the board offered it), was touched, closed. While someone
// uses it the board makes no attempts of its own (wifi_plan.h); an existing connection is kept.
void net_setup_opened(bool by_itself);
void net_setup_touched(void);
void net_setup_closed(void);
void net_scan(void);
// Joins `ssid`. pass NULL: with the saved password (or none for an open network).
// `authmode` is the scanned AP's WIFI_MIN_* mode from net_ap_t.
// On success the network is saved (with this password) and made the first choice.
void net_join(const char *ssid, const char *pass, uint8_t authmode);
// Saved networks, most recently used first. Never the passwords.
int net_saved(char ssids[][NET_SSID_LEN], int max);
// Forgets a saved network. False: the list could not be written (it is forgotten for now and the
// board tries the write again by itself).
bool net_forget(const char *ssid);
// Before a restart (ui_save_all()): writes the saved list if a write is pending. A failure is only
// logged, as pair_flush()'s is: flash that keeps refusing this list must not also refuse the
// update that repairs the board. At worst a network is typed, or forgotten, again.
void net_flush(void);
// Call once the UI exists (after ui_init): until then nothing is posted to it.
void net_ui_ready(void);
// Adds `tls=<port>` to the `_bureau._tcp` mDNS service: the companion then knows, before it
// connects, that this board speaks TLS there (hub_server.c, once HTTPS is up).
void net_advertise_tls(int port);

// ---- provided by the UI (ui_setup.c); called with display_lock() held ----------------------
void ui_wifi_scan_done(const net_ap_t *aps, int n);
void ui_wifi_join_done(int result, const char *ssid);
// Nothing connected (or nothing to connect to): open the set-up screen. False: something else is
// up; ask again later.
bool ui_wifi_offer_setup(void);
// A saved network answered after all: the offered screen, which nobody used, closes.
void ui_wifi_offer_over(void);
// Connected or disconnected (Settings shows it).
void ui_wifi_changed(void);
