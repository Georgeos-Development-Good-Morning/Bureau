// The Wi-Fi view: how the board's own connection reads, wherever it is shown (Home's connect
// tile, Settings > Wi-Fi and About, the set-up screen's bars, the hardware test).
//
// No LVGL in here (the host tests drive it, firmware/tests/test_wifi_view.c). Given what net.h
// says (connected, the network's name, the signal, the address) it answers with texts and
// choices; the pages only paint them. A signal of 0 is unknown: no "0 dBm", no bars, no words.
#pragma once

#include <stdbool.h>

#define UI_WIFI_WEAK_DBM -77  // below this the signal is weak: one bar, and Home warns

typedef struct {
    bool on;              // connected to a named network
    char name[33];        // the network's name as a line of text, or "Not connected"
    int bars;             // 1-4; 0 when unknown
    const char *words;    // "Good signal"; NULL when unknown
    bool weak;            // below UI_WIFI_WEAK_DBM: the connection may drop
    char detail[64];      // Settings' line: "Good signal · -60 dBm", else the address, else a dash
    bool has_ip;          // an address that is one (never "" or 0.0.0.0)
    char ip[16];          // the address, or a dash
    char numbers[48];     // the hardware test's line: "-60 dBm · 192.168.1.42"
    char warning[112];    // Home's hint when weak; "" otherwise
} ui_wifi_view_t;

// `rssi`: dBm, 0 unknown. `ssid` and `ip` may be NULL.
void ui_wifi_view(bool connected, const char *ssid, int rssi, const char *ip, ui_wifi_view_t *v);

// The bars of any network, the one in use or one of a scan: 1-4, 0 when rssi is 0 (unknown).
int ui_wifi_bars(int rssi);
