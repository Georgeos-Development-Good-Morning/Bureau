// Settings: a rail of sections on the left, the chosen section on the right.
//
// Saved on the board, so they survive a restart and do not depend on the
// computer. Each section's rows are built the first time it is opened; the
// chosen section is remembered across rebuilds (a theme change rebuilds every
// screen and must land back on Appearance, not on the first section).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "board_caps.h"
#include "hub_proto.h"
#include "hub_server.h"
#include "net.h"
#include "pair.h"
#include "tls_identity.h"
#include "ui_internal.h"
#include "ui_setup.h"
#include "wifi_store.h"

#ifdef ESP_PLATFORM
#include "esp_app_desc.h"
#endif

#define RAIL_W   232
#define RAIL_ROW 52  // seven sections fit the rail...
#define RAIL_ROW_TIGHT 48  // ...eight (a board with a speaker adds Sound) fit at 48, no gap
#define RAIL_GAP 2         // between the rows of seven
#define PANE_X   (RAIL_W + UI_GAP)
#define PANE_W   (UI_BODY_W - PANE_X)
#define ROW_H    UI_TAP_L  // 56: a plain row
#define ROW_H2   64        // a row with a subtitle
#define LEVEL_W  240       // a level slider (brightness, volume) at the right of its row
#define LEVEL_H  44

enum { SEC_LOOK, SEC_HOME, SEC_APPS, SEC_DISPLAY, SEC_SOUND, SEC_WIFI, SEC_PC, SEC_ABOUT, SEC_COUNT };

static int s_sec;  // survives rebuilds on purpose
static lv_obj_t *s_rail_row[SEC_COUNT], *s_pane, *s_page[SEC_COUNT];
static lv_obj_t *s_switch[SET_COUNT], *s_row[SET_COUNT];
static lv_obj_t *s_about_ip, *s_about_pc, *s_about_pc_dot;
static lv_obj_t *s_dnd_seg;  // Off / On / At night
static lv_obj_t *s_morning_from, *s_morning_to;  // the morning summary's hours
static lv_obj_t *s_standby_after;  // Standby's delay row (greyed while Standby is off)
static lv_obj_t *s_level[SETN_COUNT], *s_level_row[SETN_COUNT], *s_sound_test;
static lv_obj_t *s_wifi_cur, *s_wifi_saved, *s_pc_list, *s_pc_state, *s_pc_dot;
static char s_forget[NET_SSID_LEN];  // what the open "Forget?" dialog is about
static char s_unpair[PAIR_NAME_LEN];  // and the open "Unpair?" dialog

static const char *sec_name(int s)
{
    switch (s) {
    case SEC_LOOK: return "Appearance";
    case SEC_HOME: return "Home";
    case SEC_APPS: return "Apps";
    case SEC_DISPLAY: return "Screen & clock";
    case SEC_SOUND: return "Sound";
    case SEC_WIFI: return "Wi-Fi";
    case SEC_PC: return "Computer";
    default: return "About";
    }
}

// A short name for each section, for ui_settings_rail_y() (the simulator's settings-<key> views).
static const char *sec_key(int s)
{
    static const char *const KEYS[SEC_COUNT] = {"look", "home", "apps", "display", "sound", "wifi", "pc", "about"};
    return KEYS[s];
}

// A switch's name and the line under it come from SETTINGS_INFO (settings.h).
static const char *name_of(int i)
{
    if (SETTINGS_INFO[i].name) return SETTINGS_INFO[i].name;
    // A page's switch carries the page's name (ui_page_t.name).
    const char *page = ui_tab_name_for_setting(i);
    return page ? page : "";
}

static const char *hint_of(int i) { return SETTINGS_INFO[i].hint; }

static lv_obj_t *button_row(lv_obj_t *parent, const char *name, const char *btn, lv_event_cb_t cb, void *user);

// ---- rows -----------------------------------------------------------------------------------
static void dependent_rows_enable(void)
{
    // Rows that only matter while the row above them is on. (The clock face doesn't wait for
    // Standby when idle: holding Home's clock opens Standby either way.)
    if (s_standby_after) ui_enable(s_standby_after, g_ui.set.on[SET_AMBIENT]);
    if (s_morning_from) ui_enable(s_morning_from, g_ui.set.on[SET_MORNING]);
    if (s_morning_to) ui_enable(s_morning_to, g_ui.set.on[SET_MORNING]);
    // A switch that only matters with another one is greyed while that one is off.
    for (int i = 0; i < SET_COUNT; i++) {
        int parent = SETTINGS_INFO[i].parent;
        if (parent >= 0 && s_row[i]) ui_enable(s_row[i], g_ui.set.on[parent]);
    }
    // Night brightness is used when the screen stays on at night.
    if (s_level_row[SETN_NIGHT_BRIGHTNESS]) ui_enable(s_level_row[SETN_NIGHT_BRIGHTNESS], !g_ui.set.on[SET_NIGHT_OFF]);
    bool snd = g_ui.set.on[SET_SOUND];
    if (s_level_row[SETN_VOLUME]) ui_enable(s_level_row[SETN_VOLUME], snd);
    if (s_sound_test) ui_enable(s_sound_test, snd);
}

// Tapping anywhere on a row flips its switch, saves, and applies it at once.
static void row_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    bool enabled = !settings_on(i);
    __atomic_store_n(&g_ui.set.on[i], enabled, __ATOMIC_RELEASE);
    ui_toggle_set(s_switch[i], enabled);
    ui_settings_changed();
}

// A card holding rows, with a small heading above them.
static lv_obj_t *group(lv_obj_t *parent, const char *title)
{
    lv_obj_t *c = ui_card(parent);
    lv_obj_set_size(c, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(c, UI_SP_S, 0);
    lv_obj_set_style_pad_ver(c, UI_SP_M, 0);
    lv_obj_set_flex_flow(c, LV_FLEX_FLOW_COLUMN);
    if (title) {
        lv_obj_t *t = ui_section(c, title, TK.text2);
        lv_obj_set_style_margin_left(t, UI_SP_M, 0);
        lv_obj_set_style_margin_bottom(t, UI_SP_XS, 0);
    }
    return c;
}

// A switch row: name (and hint) on the left, the switch on the right. `indent`
// nests it under the row before (Transit's metro / buses).
static void row(lv_obj_t *card, int i, bool indent)
{
    const char *hint = hint_of(i);
    lv_obj_t *r = ui_list_row(card, name_of(i), row_cb, (void *)(intptr_t)i);
    lv_obj_set_height(r, hint ? ROW_H2 : ROW_H);
    lv_obj_t *t = ui_row_title(r);
    int text_w = PANE_W - 2 * UI_SP_S - 2 * UI_SP_M - 10 - 52 - UI_SP_L - (indent ? 28 : 0);
    ui_one_line(t, text_w);
    if (indent) lv_obj_set_style_pad_left(r, UI_SP_M + 28, 0);
    if (hint) {
        lv_obj_align(t, LV_ALIGN_LEFT_MID, 0, -11);
        lv_obj_t *h = ui_label(r, FT.caption, TK.text2, hint);
        ui_one_line(h, text_w);
        lv_obj_align(h, LV_ALIGN_LEFT_MID, 0, 14);
    }
    s_switch[i] = ui_toggle(r, g_ui.set.on[i]);
    lv_obj_align(s_switch[i], LV_ALIGN_RIGHT_MID, 0, 0);
    s_row[i] = r;
}

// ---- level rows (brightness, volume) ------------------------------------------------------------
static void level_paint(int k)
{
    if (k < 0 || k >= SETN_COUNT || !s_level[k]) return;
    lv_obj_t *sl = s_level[k];
    ui_fill_slider_text(sl, g_ui.set.num[k], LEVEL_W, TK.on_accent, TK.text2);
}

static void level_cb(lv_event_t *e)
{
    int k = (int)(intptr_t)lv_event_get_user_data(e);
    if (k < 0 || k >= SETN_COUNT || !s_level[k]) return;
    g_ui.set.num[k] = settings_num_clamp(k, (int)lv_slider_get_value(s_level[k]));
    level_paint(k);
    bool released = lv_event_get_code(e) == LV_EVENT_RELEASED;
    if (k == SETN_BRIGHTNESS || k == SETN_NIGHT_BRIGHTNESS) {
        // The screen shows the level while it is dragged (the night one too, by day), then
        // fades back to what the hour asks for.
        ui_backlight_preview(released ? -1 : g_ui.set.num[k]);
    }
    if (!released) return;
    ui_settings_save_soon();  // when the finger lifts, coalesced with the next few changes
    if (k == SETN_VOLUME) ui_sound_play(UI_SOUND_DONE, g_ui.set.num[k]);
}

// A row with a name (and hint) on the left and a level slider on the right.
static lv_obj_t *level_row(lv_obj_t *card, int k, const char *name, const char *hint)
{
    lv_obj_t *r = ui_list_row(card, name, NULL, NULL);
    lv_obj_set_height(r, hint ? ROW_H2 : ROW_H);
    lv_obj_t *t = ui_row_title(r);
    int text_w = PANE_W - 2 * UI_SP_S - 2 * UI_SP_M - 10 - LEVEL_W - UI_SP_L;
    ui_one_line(t, text_w);
    if (hint) {
        lv_obj_align(t, LV_ALIGN_LEFT_MID, 0, -11);
        lv_obj_t *h = ui_label(r, FT.caption, TK.text2, hint);
        ui_one_line(h, text_w);
        lv_obj_align(h, LV_ALIGN_LEFT_MID, 0, 14);
    }
    lv_obj_t *sl = ui_fill_slider(r, LEVEL_H);
    lv_obj_set_width(sl, LEVEL_W);
    lv_obj_align(sl, LV_ALIGN_RIGHT_MID, 0, 0);
    lv_slider_set_range(sl, SETTINGS_NUM_RANGE[k].min, SETTINGS_NUM_RANGE[k].max);
    lv_slider_set_value(sl, g_ui.set.num[k], LV_ANIM_OFF);
    lv_obj_set_style_bg_color(sl, UI_HEX(TK.accent), LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(sl, UI_HEX(TK.on_accent), LV_PART_KNOB);
    lv_obj_add_event_cb(sl, level_cb, LV_EVENT_VALUE_CHANGED, (void *)(intptr_t)k);
    lv_obj_add_event_cb(sl, level_cb, LV_EVENT_RELEASED, (void *)(intptr_t)k);
    s_level[k] = sl;
    s_level_row[k] = r;
    level_paint(k);
    return r;
}

// Do not disturb: Off / On / During the night hours.
static void dnd_seg_cb(lv_event_t *e) { ui_dnd_set_mode((int)(intptr_t)lv_event_get_user_data(e)); }

static void dnd_group(lv_obj_t *p)
{
    static char hint[160];
    lv_obj_t *g = group(p, "DO NOT DISTURB");
    lv_obj_t *box = ui_box(g);
    lv_obj_set_size(box, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(box, UI_SP_M, 0);
    lv_obj_set_style_pad_ver(box, UI_SP_XS, 0);
    const char *items[3] = {"Off", "On", "At night"};
    s_dnd_seg = ui_segmented(box, items, 3, ui_dnd_mode(), dnd_seg_cb);
    snprintf(hint, sizeof(hint),
             "No pop-ups; alert dots turn grey. Night: %d:00 to %d:00. Or tap the moon on Home.",
             CONFIG_BUREAU_NIGHT_START, CONFIG_BUREAU_NIGHT_END);
    lv_obj_t *h = ui_label(g, FT.caption, TK.text2, hint);
    lv_obj_set_width(h, LV_PCT(100));
    lv_obj_set_style_pad_hor(h, UI_SP_M, 0);
    lv_obj_set_style_pad_top(h, UI_SP_S, 0);
}

// ---- choices of a number (minutes: screen off when idle, Standby delay; hours: the morning summary) ----
static const uint8_t IDLE_OFF_MIN[] = {0, 10, 30, 60};
static const char *const IDLE_OFF_TXT[] = {"Never", "10 min", "30 min", "1 hour"};
static const uint8_t STANDBY_MIN[] = {1, 2, 5, 10};
static const char *const STANDBY_TXT[] = {"1 min", "2 min", "5 min", "10 min"};
static const uint8_t MORNING_FROM[] = {6, 7, 8};
static const char *const MORNING_FROM_TXT[] = {"6:00", "7:00", "8:00"};
static const uint8_t MORNING_TO[] = {9, 10, 11, 12};
static const char *const MORNING_TO_TXT[] = {"9:00", "10:00", "11:00", "12:00"};

// The choice closest to the saved number (a newer firmware may have saved another value).
static int choice_index(const uint8_t *vals, int n, int v)
{
    int best = 0;
    for (int i = 1; i < n; i++) {
        if (abs(vals[i] - v) < abs(vals[best] - v)) best = i;
    }
    return best;
}

static void choice_set(int k, const uint8_t *vals, int i)
{
    g_ui.set.num[k] = settings_num_clamp(k, vals[i]);
    ui_settings_save_soon();
}

static void idle_off_cb(lv_event_t *e) { choice_set(SETN_IDLE_OFF_MIN, IDLE_OFF_MIN, (int)(intptr_t)lv_event_get_user_data(e)); }
static void standby_cb(lv_event_t *e) { choice_set(SETN_STANDBY_MIN, STANDBY_MIN, (int)(intptr_t)lv_event_get_user_data(e)); }
static void morning_from_cb(lv_event_t *e) { choice_set(SETN_MORNING_START, MORNING_FROM, (int)(intptr_t)lv_event_get_user_data(e)); }
static void morning_to_cb(lv_event_t *e) { choice_set(SETN_MORNING_END, MORNING_TO, (int)(intptr_t)lv_event_get_user_data(e)); }

// A name (and hint) above a row of choices; each choice is a full-height tap target.
// `indent` nests it under the row before, as row() does.
static lv_obj_t *choice_row(lv_obj_t *card, const char *name, const char *hint, int k, const uint8_t *vals,
                             const char *const *txt, int n, lv_event_cb_t cb, bool indent)
{
    lv_obj_t *box = ui_box(card);
    lv_obj_set_size(box, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(box, UI_SP_M, 0);
    if (indent) lv_obj_set_style_pad_left(box, UI_SP_M + 28, 0);
    lv_obj_set_style_pad_ver(box, UI_SP_S, 0);
    lv_obj_set_flex_flow(box, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(box, UI_SP_XS, 0);
    ui_label(box, FT.body, TK.text, name);
    if (hint) ui_label(box, FT.caption, TK.text2, hint);
    lv_obj_t *seg = ui_segmented(box, txt, n, choice_index(vals, n, g_ui.set.num[k]), cb);
    lv_obj_set_style_margin_top(seg, UI_SP_XS, 0);
    return box;
}

// A read-only row: name on the left, value on the right.
static lv_obj_t *info_row(lv_obj_t *card, const char *name, const char *value)
{
    lv_obj_t *r = ui_list_row(card, name, NULL, NULL);
    lv_obj_t *v = ui_row_detail(r);
    lv_obj_set_style_text_font(v, FT.body, 0);
    ui_value_text(v, value, TK.text2);
    return v;
}

static lv_obj_t *note(lv_obj_t *parent, const char *text)
{
    lv_obj_t *n = ui_label(parent, FT.caption, TK.text2, text);
    lv_obj_set_width(n, LV_PCT(100));
    lv_obj_set_style_pad_hor(n, UI_SP_M, 0);
    return n;
}

// ---- appearance: theme previews -------------------------------------------------------------
static void theme_cb(lv_event_t *e) { ui_settings_set_theme((int)(intptr_t)lv_event_get_user_data(e)); }

// A thumbnail of Home in a theme: the background, two tiles, a dock. (A candidate for ui_comp.)
static void swatch(lv_obj_t *parent, int theme, int w)
{
    int cur = ui_theme_current();
    ui_theme_load(theme);  // read the other theme's tokens...
    ui_theme_t t = TK;
    ui_theme_load(cur);    // ...and put the active ones back at once
    bool sel = theme == cur;

    lv_obj_t *item = ui_box(parent);
    lv_obj_set_size(item, w, LV_SIZE_CONTENT);
    lv_obj_add_flag(item, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(item, theme_cb, LV_EVENT_CLICKED, (void *)(intptr_t)theme);
    lv_obj_set_flex_flow(item, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(item, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(item, UI_SP_S, 0);

    int pw = w, ph = 96;
    lv_obj_t *p = ui_rect(item, 0, 0, pw, ph, t.bg, UI_R_CHIP);
    lv_obj_set_style_border_width(p, sel ? 3 : 1, 0);
    lv_obj_set_style_border_color(p, UI_HEX(sel ? TK.accent : TK.line), 0);
    lv_obj_set_style_pad_all(p, 0, 0);
    int tw = (pw - 24) / 2;
    uint32_t a = t.fill_tiles ? t.id[UI_ID_WEATHER] : t.surface, b = t.fill_tiles ? t.id[UI_ID_MUSIC] : t.surface;
    lv_obj_t *ta = ui_rect(p, 8, 8, tw, 44, a, 8);
    lv_obj_t *tb = ui_rect(p, 16 + tw, 8, tw, 44, b, 8);
    // A headline and a line of text in each tile.
    uint32_t ink_a = t.fill_tiles ? ui_ink_on(a) : t.text, ink_b = t.fill_tiles ? ui_ink_on(b) : t.text;
    ui_rect(ta, 7, 8, tw / 2, 8, ink_a, 3);
    ui_rect(ta, 7, 24, tw - 22, 5, t.fill_tiles ? ui_mix(ink_a, a, 60) : t.text3, 3);
    ui_rect(tb, 7, 8, tw / 3, 8, t.fill_tiles ? ink_b : t.id[UI_ID_MUSIC], 3);
    ui_rect(tb, 7, 24, tw - 26, 5, t.fill_tiles ? ui_mix(ink_b, b, 60) : t.text3, 3);
    lv_obj_t *dock = ui_rect(p, (pw - 70) / 2, ph - 30, 70, 18, t.surface, 9);
    for (int k = 0; k < 4; k++) ui_rect(dock, 8 + k * 15, 5, 8, 8, k ? t.id[UI_ID_LIGHTS + k - 1] : t.accent, 4);

    lv_obj_t *name = ui_hbox(item, UI_SP_XS);
    if (sel) ui_label(name, FT.icon_sm, TK.accent, LV_SYMBOL_OK);
    ui_label(name, sel ? FT.heading : FT.body, sel ? TK.text : TK.text2, t.name);
}

// ---- about ----------------------------------------------------------------------------------
static void about_refresh(void)
{
    if (!s_about_ip) return;
    const char *ip = NULL;
#ifdef ESP_PLATFORM
    ip = net_ip();
    if (ip && (!*ip || !strcmp(ip, "0.0.0.0"))) ip = NULL;
#endif
    ui_value_text(s_about_ip, ip, TK.text2);
    lv_label_set_text(s_about_pc, g_ui.online ? "Connected" : "Not connected");
    ui_bg(s_about_pc_dot, g_ui.online ? TK.ok : TK.text3);
}

// ---- Wi-Fi ------------------------------------------------------------------------------------
static const char *signal_words(int rssi)
{
    return rssi >= -55 ? "Excellent signal"
           : rssi >= -67 ? "Good signal"
           : rssi >= -77 ? "Fair signal"
                         : "Weak signal";
}

static void wifi_refresh(void);

static void add_network_cb(lv_event_t *e)
{
    (void)e;
    ui_setup_wifi_open(false);
}

// The last row of a list: "+ Add ..." in the accent colour.
static void add_row(lv_obj_t *parent, const char *text, lv_event_cb_t cb)
{
    lv_obj_t *r = ui_list_row(parent, text, cb, NULL);
    lv_obj_t *t = ui_row_title(r);
    ui_text_color(t, TK.accent);
    lv_obj_align(t, LV_ALIGN_LEFT_MID, 32, 0);
    lv_obj_t *plus = ui_label(r, FT.icon, TK.accent, LV_SYMBOL_PLUS);
    lv_obj_align(plus, LV_ALIGN_LEFT_MID, 0, 0);
}

static void forget_ok(void *user)
{
    (void)user;
    if (!net_forget(s_forget)) ui_toast("Could not save the Wi-Fi change", TK.warn);
    wifi_refresh();
}

static void forget_cb(lv_event_t *e)
{
    const char *ssid = lv_event_get_user_data(e);
    if (!ssid) return;
    strlcpy(s_forget, ssid, sizeof(s_forget));
    char t[NET_SSID_LEN + 24], shown[NET_SSID_LEN];
    hub_utf8_line(shown, sizeof(shown), s_forget);
    snprintf(t, sizeof(t), "Forget \xE2\x80\x9C%s\xE2\x80\x9D?", shown);
    ui_dialog(t, "Bureau won't join it again until you type its password.",
              "Forget", "Cancel", forget_ok, NULL);
}

// A row with a name and a quiet button on the right.
static lv_obj_t *button_row(lv_obj_t *parent, const char *name, const char *btn, lv_event_cb_t cb, void *user)
{
    lv_obj_t *r = ui_list_row(parent, name, NULL, NULL);
    lv_obj_t *b = ui_button(r, btn, UI_BTN_SECONDARY, cb, user);
    lv_obj_align(b, LV_ALIGN_RIGHT_MID, 0, 0);
    lv_obj_update_layout(b);
    ui_one_line(ui_row_title(r), PANE_W - 2 * UI_SP_S - 2 * UI_SP_M - 10 - lv_obj_get_width(b) - UI_SP_L);
    return r;
}

static void name_free(lv_event_t *e) { lv_free(lv_event_get_user_data(e)); }

// A button row for a saved network or a paired computer. The button's user data is a copy of
// the full name, freed with the row: the title (`shown`) may be cut short with "...", and the
// list may change order while the row is on screen.
static void named_row(lv_obj_t *parent, const char *shown, const char *name, const char *btn, lv_event_cb_t cb)
{
    char *copy = lv_strdup(name);
    lv_obj_t *r = button_row(parent, shown, btn, cb, copy);   // no copy: the button does nothing
    if (copy) lv_obj_add_event_cb(r, name_free, LV_EVENT_DELETE, copy);
}

static void wifi_refresh(void)
{
    if (!s_wifi_cur) return;
    char ssid[NET_SSID_LEN], shown[NET_SSID_LEN];
    net_ssid(ssid, sizeof(ssid));
    bool on = net_connected() && ssid[0];
    hub_utf8_line(shown, sizeof(shown), ssid);
    lv_obj_t *t = ui_row_title(s_wifi_cur);
    lv_label_set_text(t, on ? shown : "Not connected");
    ui_text_color(t, on ? TK.text : TK.text3);
    const char *ip = net_ip();
    char detail[64];
    // The number says how close to "weak" it is. The IP address stays under About: with it,
    // the line ran into the network name. 0 = can't tell right now: never "0 dBm".
    int rssi = net_rssi();
    if (rssi != 0) {
        snprintf(detail, sizeof(detail), "%s · %d dBm", signal_words(rssi), rssi);
    } else {
        snprintf(detail, sizeof(detail), "%s", ip && ip[0] ? ip : UI_DASH);
    }
    ui_value_text(ui_row_detail(s_wifi_cur), on ? detail : NULL, TK.text2);

    lv_obj_clean(s_wifi_saved);
    char names[WIFI_STORE_MAX][NET_SSID_LEN];
    int n = net_saved(names, WIFI_STORE_MAX);
    for (int i = 0; i < n; i++) {
        hub_utf8_line(shown, sizeof(shown), names[i]);
        named_row(s_wifi_saved, shown, names[i], "Forget", forget_cb);
    }
    if (n == 0) {
        lv_obj_t *r = ui_list_row(s_wifi_saved, "None yet", NULL, NULL);
        ui_text_color(ui_row_title(r), TK.text3);
    }
    if (n < WIFI_STORE_MAX) add_row(s_wifi_saved, "Add a network", add_network_cb);
}


// ---- computer (pairing) --------------------------------------------------------------------------
static void pc_refresh(void);

static void pair_cb(lv_event_t *e)
{
    (void)e;
    ui_setup_pair_open();
}

static void unpair_ok(void *user)
{
    (void)user;
    if (!pair_forget(s_unpair)) ui_toast("Unpaired, but not saved yet. The board keeps trying.", TK.warn);
    hub_server_revalidate();
    s_unpair[0] = 0;
    pc_refresh();
}

static void unpair_cb(lv_event_t *e)
{
    const char *name = lv_event_get_user_data(e);
    if (!name) return;
    strlcpy(s_unpair, name, sizeof(s_unpair));
    char t[PAIR_NAME_LEN + 24];
    snprintf(t, sizeof(t), "Unpair \xE2\x80\x9C%s\xE2\x80\x9D?", s_unpair);
    ui_dialog(t, "It won't be able to connect until it is paired again.",
              "Unpair", "Cancel", unpair_ok, NULL);
}

static void renew_ok(void *user)
{
    (void)user;
    const char *unsaved = ui_save_all();
    if (unsaved) {
        char msg[64];
        snprintf(msg, sizeof(msg), "Could not save %s", unsaved);
        ui_toast(msg, TK.warn);
        pc_refresh();
        return;
    }
    if (!tls_identity_renew()) {
        ui_toast("Couldn't make a new identity. Restart the board and try again.", TK.warn);
        pc_refresh();
        return;
    }
    ui_platform_restart();
}

static void renew_cb(lv_event_t *e)
{
    (void)e;
    ui_dialog("Make a new identity?",
              "Every paired computer will have to pair again. The board restarts.",
              "Make new", "Cancel", renew_ok, NULL);
}

static void pc_refresh(void)
{
    if (!s_pc_list) return;
    lv_obj_clean(s_pc_list);
    char names[PAIR_MAX_COMPANIONS][PAIR_NAME_LEN];
    int n = pair_names(names, PAIR_MAX_COMPANIONS);
    for (int i = 0; i < n; i++) named_row(s_pc_list, names[i], names[i], "Unpair", unpair_cb);
    if (n == 0) {
        lv_obj_t *r = ui_list_row(s_pc_list, "None yet", NULL, NULL);
        ui_text_color(ui_row_title(r), TK.text3);
    }
    add_row(s_pc_list, "Pair a computer", pair_cb);
    lv_label_set_text(s_pc_state, g_ui.online ? "Connected" : "Not connected");
    ui_bg(s_pc_dot, g_ui.online ? TK.ok : TK.text3);
}


void ui_settings_net_changed(void)
{
    wifi_refresh();
    pc_refresh();
    about_refresh();
}

// ---- sound and the hardware test --------------------------------------------------------------
static void sound_test_cb(lv_event_t *e)
{
    (void)e;
    ui_sound_play(UI_SOUND_ATTENTION, g_ui.set.num[SETN_VOLUME]);
}

static void selftest_cb(lv_event_t *e)
{
    (void)e;
    ui_selftest_open();
}

// ---- sections -------------------------------------------------------------------------------
static bool sec_shown(int sec) { return sec != SEC_SOUND || ui_sound_available(); }

static lv_obj_t *page_make(void)
{
    lv_obj_t *p = ui_vbox(s_pane, UI_GAP);
    lv_obj_set_width(p, LV_PCT(100));
    lv_obj_set_style_pad_bottom(p, UI_SP_S, 0);
    return p;
}

static lv_obj_t *section_build(int sec)
{
    lv_obj_t *p = page_make();
    switch (sec) {
    case SEC_LOOK: {
        lv_obj_t *g = group(p, "THEME");
        lv_obj_t *row_box = ui_box(g);
        lv_obj_set_size(row_box, LV_PCT(100), LV_SIZE_CONTENT);
        lv_obj_set_style_pad_all(row_box, UI_SP_M, 0);
        lv_obj_set_style_pad_top(row_box, UI_SP_S, 0);
        lv_obj_set_flex_flow(row_box, LV_FLEX_FLOW_ROW);
        lv_obj_set_style_pad_column(row_box, UI_SP_M, 0);
        int w = (PANE_W - 10 - 2 * UI_SP_S - 2 * UI_SP_M - 2 * UI_SP_M) / 3;
        for (int t = 0; t < UI_THEME_COUNT; t++) swatch(row_box, t, w);
        lv_obj_t *m = group(p, "MOTION");
        row(m, SET_ANIMATIONS, false);
        break;
    }
    case SEC_HOME: {
        lv_obj_t *g = group(p, "HOME WIDGETS");
        row(g, SET_HOME_WEATHER, false);
        row(g, SET_HOME_LOAD, false);
        row(g, SET_HOME_MEDIA, false);
        note(p, "A widget also hides itself while it has nothing to show.");
        break;
    }
    case SEC_APPS: {
        lv_obj_t *g = group(p, "SHOW IN THE DOCK AND ALL APPS");
        static const int APPS[] = {SET_TAB_MUSIC, SET_TAB_LIGHTS,
#ifdef CONFIG_BUREAU_SHOPPING
                                   SET_TAB_SHOPPING,
#endif
#ifdef CONFIG_BUREAU_WEATHER
                                   SET_TAB_WEATHER,
#endif
                                   SET_TAB_SYSTEM, SET_TAB_SHORTCUTS, SET_TAB_AGENDA, SET_TAB_GITHUB,
                                   SET_TAB_CLAUDE, SET_TAB_TRANSIT};
        for (size_t k = 0; k < sizeof(APPS) / sizeof(APPS[0]); k++) {
            row(g, APPS[k], false);
            if (APPS[k] == SET_TAB_CLAUDE) {
                row(g, SET_CLAUDE_ALERTS, true);
                row(g, SET_CLAUDE_FULL, true);
            }
        }
        row(g, SET_TRANSIT_METRO, true);
        row(g, SET_TRANSIT_BUSES, true);
        dependent_rows_enable();
        note(p, "Apps that need the computer appear once it sends their data.");
        break;
    }
    case SEC_DISPLAY: {
        lv_obj_t *g = group(p, "CLOCK AND UNITS");
        row(g, SET_CLOCK_24H, false);
        row(g, SET_FAHRENHEIT, false);
        lv_obj_t *s = group(p, "SCREEN");
        bool dims = ui_board_has(BOARD_CAP_BACKLIGHT_LEVEL);
        if (dims) level_row(s, SETN_BRIGHTNESS, "Brightness", NULL);
        row(s, SET_SLEEP_WITH_PC, false);
        row(s, SET_NIGHT_OFF, false);
        if (dims) {
            static char night[64];
            snprintf(night, sizeof(night), "From %d:00 to %d:00",
                     CONFIG_BUREAU_NIGHT_START, CONFIG_BUREAU_NIGHT_END);
            level_row(s, SETN_NIGHT_BRIGHTNESS, "Night brightness", night);
        }
        choice_row(s, "Turn off when idle", "A touch or an agent alert turns it back on", SETN_IDLE_OFF_MIN,
                    IDLE_OFF_MIN, IDLE_OFF_TXT, 4, idle_off_cb, false);
        dnd_group(p);
        lv_obj_t *sb = group(p, "STANDBY");
        row(sb, SET_AMBIENT, false);
        s_standby_after = choice_row(sb, "Opens after", NULL, SETN_STANDBY_MIN, STANDBY_MIN, STANDBY_TXT, 4, standby_cb, true);
        row(sb, SET_AMBIENT_ANALOG, false);
        row(sb, SET_MORNING, false);
        static char until_night[48];
        snprintf(until_night, sizeof(until_night), "The night clock stays until %d:00", CONFIG_BUREAU_NIGHT_END);
        s_morning_from = choice_row(sb, "From", until_night, SETN_MORNING_START, MORNING_FROM, MORNING_FROM_TXT, 3, morning_from_cb, true);
        s_morning_to = choice_row(sb, "Until", NULL, SETN_MORNING_END, MORNING_TO, MORNING_TO_TXT, 4, morning_to_cb, true);
        dependent_rows_enable();
        note(p, "A touch wakes the screen without pressing anything. Hold the clock on Home for Standby.");
        break;
    }
    case SEC_SOUND: {
        lv_obj_t *g = group(p, "SPEAKER");
        row(g, SET_SOUND, false);
        level_row(g, SETN_VOLUME, "Volume", NULL);
        lv_obj_t *w = group(p, "PLAY A SOUND FOR");
        row(w, SET_SOUND_CLAUDE, false);
        row(w, SET_SOUND_TOUCH, false);
        lv_obj_t *t = group(p, NULL);
        s_sound_test = button_row(t, "Test sound", "Play", sound_test_cb, NULL);
        dependent_rows_enable();
        note(p, "Do not disturb silences every sound. Nothing plays when an action fails.");
        break;
    }
    case SEC_WIFI: {
        lv_obj_t *g = group(p, "CURRENT NETWORK");
        s_wifi_cur = ui_list_row(g, "", NULL, NULL);
        ui_one_line(ui_row_title(s_wifi_cur), PANE_W - 2 * UI_SP_S - 2 * UI_SP_M - 10 - 300);
        lv_obj_set_style_text_font(ui_row_detail(s_wifi_cur), FT.body, 0);
        lv_obj_t *g2 = group(p, "SAVED NETWORKS (UP TO 5)");
        s_wifi_saved = ui_vbox(g2, 0);
        lv_obj_set_width(s_wifi_saved, LV_PCT(100));
        note(p, "In range, the network used last is joined first.");
        wifi_refresh();
        break;
    }
    case SEC_PC: {
        lv_obj_t *g = group(p, "PAIRED COMPUTERS");
        s_pc_list = ui_vbox(g, 0);
        lv_obj_set_width(s_pc_list, LV_PCT(100));
        lv_obj_t *g2 = group(p, NULL);
        lv_obj_t *r = ui_list_row(g2, "Companion app", NULL, NULL);
        lv_obj_t *pill = ui_hbox(r, UI_SP_S);
        lv_obj_align(pill, LV_ALIGN_RIGHT_MID, 0, 0);
        s_pc_dot = ui_dot(pill, 10, TK.text3);
        s_pc_state = ui_label(pill, FT.body, TK.text2, "");
        note(p, "Run \"bureau pair\" on the computer, then type the code shown here.");
        lv_obj_t *gid = group(p, "THIS BOARD");
        const char *fp = tls_identity_fingerprint();
        info_row(gid, "Fingerprint", fp[0] ? fp : NULL);
        button_row(gid, "New identity", "Make new", renew_cb, NULL);
        note(p, "\"bureau pair\" shows the fingerprint it sees: it should match this one.");
        lv_obj_t *g3 = group(p, "FIRMWARE UPDATES");
        row(g3, SET_CONFIRM_UPDATES, false);
        lv_obj_t *dbg = group(p, "DEVELOPER");
        row(dbg, SET_DEBUG, false);
        note(p, "Off by default. On, a paired computer can run \"bureau screenshot\" and \"bureau perf\"; "
                "a screenshot shows everything on screen.");
        pc_refresh();
        break;
    }
    default: {
        lv_obj_t *g = group(p, "THIS DISPLAY");
        const char *ver = NULL;
#ifdef ESP_PLATFORM
        ver = esp_app_get_description()->version;
#endif
        info_row(g, "Firmware", ver);
        s_about_ip = info_row(g, "IP address", NULL);
#ifdef CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT
        info_row(g, "Firmware updates", "Signature checked");
#else
        info_row(g, "Firmware updates", "Signature not checked");
#endif
        lv_obj_t *r = ui_list_row(g, "Computer", NULL, NULL);
        lv_obj_t *pill = ui_hbox(r, UI_SP_S);
        lv_obj_align(pill, LV_ALIGN_RIGHT_MID, 0, 0);
        s_about_pc_dot = ui_dot(pill, 10, TK.text3);
        s_about_pc = ui_label(pill, FT.body, TK.text2, "");
        button_row(g, "Hardware test", "Open", selftest_cb, NULL);
#ifdef CONFIG_BUREAU_SHOPPING
        lv_obj_t *g2 = group(p, "FROM A PHONE");
        lv_obj_t *url = info_row(g2, "Shopping list", "http://" CONFIG_BUREAU_HOSTNAME ".local");
        ui_text_color(url, TK.accent);
#endif
        note(p, "Shortcuts are set in the Bureau app on your computer.");
        about_refresh();
        break;
    }
    }
    return p;
}

static void rail_paint(void)
{
    for (int s = 0; s < SEC_COUNT; s++) {
        if (!s_rail_row[s]) continue;
        bool sel = s == s_sec;
        uint32_t bg = sel ? (TK.fill_tiles ? ui_mix(TK.accent, TK.surface, 30) : TK.surface2) : TK.surface;
        ui_press_style(s_rail_row[s], bg, TK.press);
        lv_obj_t *l = lv_obj_get_child(s_rail_row[s], 1);
        ui_text_color(l, sel ? TK.text : TK.text2);
        lv_obj_set_style_text_font(l, sel ? FT.heading : FT.body, 0);
    }
}

static void select_section(int sec)
{
    s_sec = sec;
    rail_paint();
    if (!s_page[sec]) s_page[sec] = section_build(sec);
    for (int s = 0; s < SEC_COUNT; s++) {
        if (s_page[s]) ui_show(s_page[s], s == sec);
    }
    lv_obj_scroll_to_y(s_pane, 0, LV_ANIM_OFF);
    if (sec == SEC_ABOUT) about_refresh();
    if (sec == SEC_WIFI) wifi_refresh();
    if (sec == SEC_PC) pc_refresh();
}

static void rail_cb(lv_event_t *e) { select_section((int)(intptr_t)lv_event_get_user_data(e)); }

// The rail's icons: a glyph on a small tile in a colour of its own, like a phone's settings.
static void rail_icon(lv_obj_t *row, int sec)
{
    static const int IDS[SEC_COUNT] = {UI_ID_MUSIC,  UI_ID_WEATHER, UI_ID_SHORTCUTS, UI_ID_LIGHTS,
                                       UI_ID_AGENDA, UI_ID_TRANSIT, UI_ID_CLAUDE,    UI_ID_SETTINGS};
    uint32_t c = TK.id[IDS[sec]];
    uint32_t bg = TK.fill_tiles ? c : ui_mix(c, TK.dark ? TK.surface : 0xFFFFFF, TK.dark ? 20 : 16);
    uint32_t fg = TK.fill_tiles ? ui_ink_on(c) : c;
    lv_obj_t *tile = ui_rect(row, 0, 0, 36, 36, bg, 10);
    lv_obj_align(tile, LV_ALIGN_LEFT_MID, 0, 0);
    if (sec == SEC_APPS) {
        lv_obj_t *g = ui_box(tile);
        lv_obj_set_size(g, 18, 18);
        lv_obj_center(g);
        for (int k = 0; k < 4; k++) ui_rect(g, (k % 2) * 11, (k / 2) * 11, 7, 7, fg, 2);
        return;
    }
    if (sec == SEC_ABOUT) {
        lv_obj_center(ui_label(tile, FT.heading, fg, "i"));
        return;
    }
    if (sec == SEC_PC) {
        lv_obj_center(ui_icon(tile, UI_GLYPH_TERMINAL, 22, fg));
        return;
    }
    if (sec == SEC_WIFI) {
        lv_obj_center(ui_label(tile, FT.icon, fg, LV_SYMBOL_WIFI));
        return;
    }
    const char *sym = sec == SEC_LOOK    ? LV_SYMBOL_TINT
                      : sec == SEC_HOME  ? LV_SYMBOL_HOME
                      : sec == SEC_SOUND ? LV_SYMBOL_VOLUME_MAX
                                         : LV_SYMBOL_EYE_OPEN;
    lv_obj_center(ui_label(tile, FT.icon, fg, sym));
}

// The rail's rows: how many sections this board shows, and whether they need the tight rows.
static int rail_shown(void)
{
    int shown = 0;
    for (int s = 0; s < SEC_COUNT; s++) shown += sec_shown(s);
    return shown;
}
static bool rail_tight(void) { return rail_shown() > 7; }

int ui_settings_rail_y(const char *key)
{
    bool tight = rail_tight();
    int h = tight ? RAIL_ROW_TIGHT : RAIL_ROW, gap = tight ? 0 : RAIL_GAP, pos = 0;
    for (int s = 0; s < SEC_COUNT; s++) {
        if (!sec_shown(s)) continue;
        if (!strcmp(key, sec_key(s))) return UI_BODY_Y + UI_SP_S + pos * (h + gap) + h / 2;
        pos++;
    }
    return -1;
}

const char *ui_settings_unplaced(void)
{
    static const int SEC[] = {[SETS_LOOK] = SEC_LOOK,   [SETS_HOME] = SEC_HOME, [SETS_APPS] = SEC_APPS,
                              [SETS_DISPLAY] = SEC_DISPLAY, [SETS_SOUND] = SEC_SOUND, [SETS_COMPUTER] = SEC_PC};
    for (int i = 0; i < SET_COUNT; i++) {
        // One without a name has a control of its own (theme, do not disturb, keyboard) or its
        // page is not in this build.
        if (SEC[SETTINGS_INFO[i].section] == s_sec && s_page[s_sec] && !s_row[i] && name_of(i)[0]) return name_of(i);
    }
    return NULL;
}

static void build(lv_obj_t *body)
{
    memset(s_switch, 0, sizeof(s_switch));
    memset(s_row, 0, sizeof(s_row));
    memset(s_page, 0, sizeof(s_page));
    memset(s_rail_row, 0, sizeof(s_rail_row));
    memset(s_level, 0, sizeof(s_level));
    memset(s_level_row, 0, sizeof(s_level_row));
    s_sound_test = NULL;
    s_dnd_seg = NULL;
    s_standby_after = s_morning_from = s_morning_to = NULL;
    s_about_ip = s_about_pc = s_about_pc_dot = NULL;
    s_wifi_cur = s_wifi_saved = s_pc_list = s_pc_state = s_pc_dot = NULL;

    lv_obj_t *rail = ui_card(body);
    lv_obj_set_size(rail, RAIL_W, UI_BODY_H);
    lv_obj_set_style_pad_all(rail, UI_SP_S, 0);
    lv_obj_set_flex_flow(rail, LV_FLEX_FLOW_COLUMN);
    bool tight = rail_tight();
    lv_obj_set_style_pad_row(rail, tight ? 0 : RAIL_GAP, 0);
    if (!sec_shown(s_sec)) s_sec = SEC_LOOK;
    for (int s = 0; s < SEC_COUNT; s++) {
        if (!sec_shown(s)) continue;
        lv_obj_t *r = ui_box(rail);
        lv_obj_set_size(r, LV_PCT(100), tight ? RAIL_ROW_TIGHT : RAIL_ROW);
        lv_obj_set_style_radius(r, UI_R_CHIP, 0);
        lv_obj_set_style_pad_hor(r, UI_SP_M, 0);
        lv_obj_add_flag(r, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(r, rail_cb, LV_EVENT_CLICKED, (void *)(intptr_t)s);
        rail_icon(r, s);
        lv_obj_t *l = ui_label(r, FT.body, TK.text2, sec_name(s));
        ui_one_line(l, RAIL_W - 2 * UI_SP_S - 2 * UI_SP_M - 36 - UI_SP_M);
        lv_obj_align(l, LV_ALIGN_LEFT_MID, 36 + UI_SP_M, 0);
        s_rail_row[s] = r;
    }

    // The pane scrolls when a section is taller than the screen; the bar says so.
    s_pane = ui_scroller(body);
    lv_obj_set_pos(s_pane, PANE_X, 0);
    lv_obj_set_size(s_pane, PANE_W, UI_BODY_H);
    lv_obj_set_style_pad_right(s_pane, 10, 0);
    select_section(s_sec);
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_LAYOUT:
        for (int i = 0; i < SET_COUNT; i++) {
            if (s_switch[i]) ui_toggle_set(s_switch[i], g_ui.set.on[i]);
        }
        dependent_rows_enable();
        break;
    case UI_EV_DND:
        if (s_dnd_seg) ui_segmented_set(s_dnd_seg, ui_dnd_mode());
        break;
    case UI_EV_ONLINE:
    case UI_EV_SHOW: ui_settings_net_changed(); break;
    case UI_EV_DESTROY:
        memset(s_level, 0, sizeof(s_level));
        memset(s_level_row, 0, sizeof(s_level_row));
        s_sound_test = NULL;
        s_dnd_seg = NULL;
        s_standby_after = s_morning_from = s_morning_to = NULL;
        memset(s_page, 0, sizeof(s_page));
        memset(s_row, 0, sizeof(s_row));
        memset(s_switch, 0, sizeof(s_switch));
        s_about_ip = s_about_pc = s_about_pc_dot = NULL;
        s_wifi_cur = s_wifi_saved = s_pc_list = s_pc_state = s_pc_dot = NULL;
        break;
    default: break;
    }
}

const ui_page_t ui_page_settings = {
    .name = "Settings", .key = "settings", .glyph = UI_GLYPH_GEAR, .identity = UI_ID_SETTINGS,
    .setting = UI_PAGE_NO_SWITCH, .dock_rank = 11,
    .build = build, .event = event,
};
