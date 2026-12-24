// Simulator stand-ins for net.c (Wi-Fi) and the board half of pair.c, so the
// set-up screens (ui_setup.c) and Settings' Wi-Fi / Computer sections render
// without a radio. Scripted with environment variables (BUREAU_WIFI*, BUREAU_RSSI,
// BUREAU_PAIR, BUREAU_PAIRED, BUREAU_FP) and the views of sim_setup_tab(), all listed at the
// top of scenarios.txt.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lvgl.h"
#include "net.h"
#include "pair.h"
#include "tls_identity.h"
#include "ui.h"
#include "ui_internal.h"
#include "ui_setup.h"
#include "wifi_store.h"

static const char *env(const char *k, const char *def)
{
    const char *v = getenv(k);
    return v && *v ? v : def;
}

static bool on(void) { return strcmp(env("BUREAU_WIFI", "on"), "off") != 0; }

bool net_connected(void) { return on(); }
// BUREAU_WIFI=noip: joined, no address yet.
const char *net_ip(void) { return on() && strcmp(env("BUREAU_WIFI", "on"), "noip") != 0 ? "192.168.1.42" : ""; }
// BUREAU_WIFI_BYTES=1: the network in use has a name that isn't UTF-8 (a Latin-1 "é", a newline),
// as an access point may send it.
static const char *here(void) { return atoi(env("BUREAU_WIFI_BYTES", "0")) ? "Caf\xE9 du coin\n5 \xFF" : "Maison Tremblay"; }
void net_ssid(char *out, int cap) { snprintf(out, (size_t)cap, "%s", on() ? here() : ""); }
// BUREAU_RSSI=-80 pretends a weak signal (Home's connect tile, Settings > Wi-Fi), 0 one the radio can't tell.
int net_rssi(void) { return on() ? atoi(env("BUREAU_RSSI", "-58")) : 0; }
void net_setup_opened(bool by_itself) { printf("wifi setup open%s\n", by_itself ? " (offered)" : ""); }
void net_setup_touched(void) { printf("wifi setup touched\n"); }
void net_setup_closed(void) { printf("wifi setup closed\n"); }
void net_ui_ready(void) {}

static const net_ap_t APS[] = {
    {"Maison Tremblay", -48, true, true, WIFI_MIN_WPA2},
    {"Bell 291", -61, true, false, WIFI_MIN_WPA2},
    {"VIDEOTRON-WWWWWWWWWWWWWWWWWWWWWW", -66, true, false, WIFI_MIN_WPA2},  // 32 bytes, the longest an SSID can be
    {"Café Olimpico invités", -70, false, false, WIFI_MIN_OPEN},
    {"TELUS2049", -74, true, true, WIFI_MIN_WPA3},
    {"Réseau du voisin d'en face", -80, true, false, WIFI_MIN_WPA2},
    {"xfinitywifi", -88, false, false, WIFI_MIN_OPEN},
};

static void scan_done(lv_timer_t *t)
{
    (void)t;
    if (!strcmp(env("BUREAU_WIFI_SCAN", ""), "none")) ui_wifi_scan_done(NULL, 0);
    else {
        net_ap_t aps[sizeof(APS) / sizeof(APS[0])];
        memcpy(aps, APS, sizeof(aps));
        snprintf(aps[0].ssid, sizeof(aps[0].ssid), "%s", here());
        ui_wifi_scan_done(aps, (int)(sizeof(aps) / sizeof(aps[0])));
    }
}

void net_scan(void)
{
    if (!strcmp(env("BUREAU_WIFI_SCAN", ""), "wait")) return;
    lv_timer_t *t = lv_timer_create(scan_done, 400, NULL);
    lv_timer_set_repeat_count(t, 1);
}

static char s_join[NET_SSID_LEN];

static void join_done(lv_timer_t *t)
{
    (void)t;
    const char *j = env("BUREAU_WIFI_JOIN", "ok");
    int r = !strcmp(j, "bad") ? NET_JOIN_BAD_PASSWORD : !strcmp(j, "notfound") ? NET_JOIN_NOT_FOUND
          : !strcmp(j, "fail") ? NET_JOIN_FAILED : NET_JOIN_OK;
    ui_wifi_join_done(r, s_join);
}

void net_join(const char *ssid, const char *pass, uint8_t authmode)
{
    (void)authmode;
    // The password is never printed, here as on the board.
    printf("join \"%s\" (%s)\n", ssid, pass ? "new password" : "saved password");
    snprintf(s_join, sizeof(s_join), "%s", ssid);
    lv_timer_t *t = lv_timer_create(join_done, 600, NULL);
    lv_timer_set_repeat_count(t, 1);
}

static char s_saved[5][NET_SSID_LEN] = {"Maison Tremblay", "TELUS2049", "Chalet Saint-Sauveur"};
static int s_n_saved = -1;

int net_saved(char ssids[][NET_SSID_LEN], int max)
{
    if (s_n_saved < 0) s_n_saved = atoi(env("BUREAU_WIFI_SAVED", "3"));
    int n = s_n_saved < max ? s_n_saved : max;
    for (int i = 0; i < n; i++) memcpy(ssids[i], s_saved[i], NET_SSID_LEN);
    if (n > 0) snprintf(ssids[0], NET_SSID_LEN, "%s", here());
    return n;
}

bool net_forget(const char *ssid)
{
    for (int i = 0; i < s_n_saved; i++) {
        if (strcmp(s_saved[i], ssid) == 0) {
            memmove(s_saved[i], s_saved[i + 1], (size_t)(s_n_saved - i - 1) * NET_SSID_LEN);
            s_n_saved--;
            return true;
        }
    }
    return false;
}

// ---- pairing ----------------------------------------------------------------------------------
static bool s_open;
bool pair_open(char code_out[PAIR_CODE_LEN + 1])
{
    if (!strcmp(env("BUREAU_PAIR", "code"), "locked")) return false;
    strcpy(code_out, "482913");
    s_open = true;
    return true;
}
void pair_close(void) { s_open = false; }

void pair_status(pair_status_t *st)
{
    const char *p = env("BUREAU_PAIR", "code");
    memset(st, 0, sizeof(*st));
    st->active = s_open && (!strcmp(p, "code") || !strcmp(p, "need"));
    st->code_left_s = st->active ? 102 : 0;
    st->locked = !strcmp(p, "locked");
    st->lock_left_s = st->locked ? 45 : 0;
    st->just_paired = !strcmp(p, "done");
    strcpy(st->paired_name, "Alex's MacBook Pro");
}

static char s_pcs[PAIR_MAX_COMPANIONS][PAIR_NAME_LEN] = {"Alex's MacBook Pro", "DESKTOP-7Q2M4KD"};
static int s_n_pcs = -1;

int pair_names(char names[][PAIR_NAME_LEN], int max)
{
    if (s_n_pcs < 0) s_n_pcs = atoi(env("BUREAU_PAIRED", "2"));
    int n = s_n_pcs < max ? s_n_pcs : max;
    for (int i = 0; i < n; i++) memcpy(names[i], s_pcs[i], PAIR_NAME_LEN);
    return n;
}

bool pair_forget(const char *name)
{
    int i = 0;
    while (i < s_n_pcs && strcmp(s_pcs[i], name) != 0) i++;
    if (i >= s_n_pcs) return false;
    memmove(s_pcs[i], s_pcs[i + 1], (size_t)(s_n_pcs - i - 1) * PAIR_NAME_LEN);
    s_n_pcs--;
    return true;
}

bool pair_no_credentials(void) { return !strcmp(env("BUREAU_PAIR", ""), "need"); }

// ---- tabs -----------------------------------------------------------------------------------------
static lv_obj_t *find_class(lv_obj_t *o, const lv_obj_class_t *cls)
{
    if (lv_obj_check_type(o, cls)) return o;
    for (uint32_t i = 0; i < lv_obj_get_child_count(o); i++) {
        lv_obj_t *f = find_class(lv_obj_get_child(o, i), cls);
        if (f) return f;
    }
    return NULL;
}

// Returns 1 if `tab` is one of these; *tx, *ty: a point sim.c should tap afterwards (-1: none).
int sim_setup_tab(const char *tab, int *tx, int *ty)
{
    *tx = *ty = -1;
    if (!strcmp(tab, "wifi") || !strcmp(tab, "wifi-scanning") || !strcmp(tab, "wifi-empty")) {
        if (!strcmp(tab, "wifi-scanning")) setenv("BUREAU_WIFI_SCAN", "wait", 1);
        if (!strcmp(tab, "wifi-empty")) setenv("BUREAU_WIFI_SCAN", "none", 1);
        ui_setup_wifi_open(!on());
        return 1;
    }
    if (!strncmp(tab, "wifi-pass", 9)) {
        ui_setup_wifi_show(UI_WIFI_PASSWORD, "Bell 291", 0);
        lv_obj_t *ta = find_class(lv_layer_top(), &lv_textarea_class);
        if (ta && strcmp(tab, "wifi-pass-empty")) lv_textarea_set_text(ta, "maple-syrup-42");
        if (ta && !strcmp(tab, "wifi-pass-shown")) {
            lv_obj_t *eye = lv_obj_get_sibling(ta, 1);
            if (eye) lv_obj_send_event(eye, LV_EVENT_CLICKED, NULL);
        }
        return 1;
    }
    // A hidden network: its name; its password (Next pressed); not found.
    if (!strncmp(tab, "wifi-hidden", 11)) {
        ui_setup_wifi_show(UI_WIFI_HIDDEN, strcmp(tab, "wifi-hidden-empty") ? "Chalet-Arriere" : "", 0);
        lv_obj_t *ta = find_class(lv_layer_top(), &lv_textarea_class);
        if (ta && !strncmp(tab, "wifi-hidden-pass", 16)) lv_obj_send_event(ta, LV_EVENT_READY, NULL);
        return 1;
    }
    if (!strcmp(tab, "wifi-connecting")) {
        ui_setup_wifi_show(UI_WIFI_CONNECTING, "VIDEOTRON-WWWWWWWWWWWWWWWWWWWWWW", 0);
        return 1;
    }
    if (!strncmp(tab, "wifi-fail", 9)) {
        int why = !strcmp(tab, "wifi-fail-notfound") ? NET_JOIN_NOT_FOUND
                : !strcmp(tab, "wifi-fail-timeout") ? NET_JOIN_FAILED : NET_JOIN_BAD_PASSWORD;
        ui_setup_wifi_show(UI_WIFI_FAILED, "Réseau du voisin d'en face", why);
        return 1;
    }
    if (!strcmp(tab, "pair")) {
        ui_setup_pair_open();
        return 1;
    }
    if (!strcmp(tab, "settings-wifi") || !strcmp(tab, "settings-pc")) {
        ui_show_tab(UI_TAB_SETTINGS);
        *tx = 120;
        *ty = ui_settings_rail_y(tab + 9);  // the rail row, for this board's sections
        return 1;
    }
    return 0;
}

// The board's TLS identity (tls_identity.c needs mbedTLS and NVS). BUREAU_FP=none: no identity.
const char *tls_identity_fingerprint(void)
{
    const char *fp = env("BUREAU_FP", "3F2A 91C0 7B44 E1D8");
    return strcmp(fp, "none") == 0 ? "" : fp;
}

bool tls_identity_pairing_ready(void) { return tls_identity_fingerprint()[0] != 0; }

bool tls_identity_renew(void) { s_n_pcs = 0; return true; }

