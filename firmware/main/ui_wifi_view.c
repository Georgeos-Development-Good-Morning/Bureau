// The Wi-Fi view (see ui_wifi_view.h). No LVGL.
#include "ui_wifi_view.h"

#include <stdio.h>
#include <string.h>

#include "hub_proto.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

int ui_wifi_bars(int rssi)
{
    if (rssi == 0) return 0;
    return rssi >= -55 ? 4 : rssi >= -67 ? 3 : rssi >= UI_WIFI_WEAK_DBM ? 2 : 1;
}

static const char *words(int bars)
{
    static const char *const W[] = {NULL, "Weak signal", "Fair signal", "Good signal", "Excellent signal"};
    return W[bars];
}

void ui_wifi_view(bool connected, const char *ssid, int rssi, const char *ip, ui_wifi_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->on = connected && ssid && ssid[0];
    if (v->on) hub_utf8_line(v->name, sizeof(v->name), ssid);
    else snprintf(v->name, sizeof(v->name), "Not connected");
    if (!v->on) rssi = 0;
    v->bars = ui_wifi_bars(rssi);
    v->words = words(v->bars);
    v->weak = v->bars == 1;
    v->has_ip = v->on && ip && ip[0] && strcmp(ip, "0.0.0.0") != 0;
    snprintf(v->ip, sizeof(v->ip), "%s", v->has_ip ? ip : DASH);
    // The number says how close to "weak" it is; without one, the address.
    if (rssi) snprintf(v->detail, sizeof(v->detail), "%s \xC2\xB7 %d dBm", v->words, rssi);
    else snprintf(v->detail, sizeof(v->detail), "%s", v->ip);
    if (rssi) snprintf(v->numbers, sizeof(v->numbers), "%d dBm \xC2\xB7 %s", rssi, v->ip);
    else snprintf(v->numbers, sizeof(v->numbers), "%s", v->ip);
    // Weak Wi-Fi is the likely reason the computer keeps dropping (large messages stall).
    if (v->weak)
        snprintf(v->warning, sizeof(v->warning), "Weak Wi-Fi here (%d dBm): the connection may drop. "
                                                 "Move the board closer to the router.", rssi);
}
