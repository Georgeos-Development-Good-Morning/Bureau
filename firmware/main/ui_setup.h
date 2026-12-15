// Full-screen set-up screens on the top layer: Wi-Fi (scan, a hidden network's
// name, password with an on-screen keyboard, connecting, failure) and pairing a computer (the 6-digit
// code). Opened from Settings, and by themselves on a first start (no working
// network; no way for a computer to sign in).
#pragma once

#include <stdbool.h>

void ui_setup_wifi_open(bool first_run);
void ui_setup_pair_open(void);
// Type a shopping item on the board (from the Shopping page). Stays open for the next one.
void ui_setup_shop_open(void);
void ui_setup_close(void);
// Forwarded by ui_nav_broadcast (UI_EV_TICK, UI_EV_DESTROY, ...).
void ui_setup_event(int ev);
// Called at the end of ui_nav_build: after a theme rebuild, the
// step that was open is built again.
void ui_setup_rebuilt(void);

// A network name to show: a name is any 32 bytes, so what isn't text becomes "?" (a control
// character, a space). Joining and forgetting keep the bytes themselves. `out`: NET_SSID_LEN.
void ui_ssid_text(char *out, const char *ssid);

// Settings (ui_settings.c) refreshes its Wi-Fi and Computer sections.
void ui_settings_net_changed(void);

// For the simulator: show one Wi-Fi screen directly.
enum { UI_WIFI_LIST, UI_WIFI_PASSWORD, UI_WIFI_CONNECTING, UI_WIFI_FAILED, UI_WIFI_HIDDEN };
void ui_setup_wifi_show(int screen, const char *ssid, int fail_reason);
