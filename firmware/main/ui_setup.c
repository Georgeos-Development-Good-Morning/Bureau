// Set-up screens: Wi-Fi and pairing a computer, and typing a shopping item. See ui_setup.h.
//
// One full-screen overlay on the top layer, rebuilt for each step. Wi-Fi scan
// and join results arrive from the net task (net.c) through ui_wifi_*(), with
// display_lock() held, so everything here runs under the LVGL lock.
#include "ui_setup.h"

#include <stdio.h>
#include <string.h>

#include "hub_proto.h"
#include "net.h"
#include "pair.h"
#include "shopping.h"
#include "tls_identity.h"
#include "ui_internal.h"
#include "wifi_store.h"

#define LEFT_W  288                         // the explanation card
#define RIGHT_X (LEFT_W + UI_GAP)
#define RIGHT_W (UI_BODY_W - RIGHT_X)       // 468
#define ROW_H   60
#define KB_Y    72                          // the keyboard, in body coordinates
#define KB_H    (UI_BODY_H - KB_Y)          // 328: five rows of ~58 px keys

enum { MODE_NONE, MODE_WIFI, MODE_PAIR, MODE_SHOP };

static lv_obj_t *s_root, *s_body, *s_actions;
static int s_mode, s_screen, s_reopen;
static bool s_first_run;

// Wi-Fi
static net_ap_t *s_aps;  // NET_SCAN_MAX, in the LVGL heap (PSRAM) once the first scan arrives
static int s_n_aps;
static bool s_scanned;
static char s_ssid[NET_SSID_LEN];
static bool s_secure;
static bool s_hidden;  // the name was typed: no scan shows this network
static uint8_t s_authmode;
static int s_fail;
static lv_obj_t *s_list, *s_status, *s_ta, *s_kb, *s_eye, *s_connect;
static bool s_show_pass;
static lv_font_t s_key_font;  // Inter for letters, Montserrat for the keyboard's symbols
static lv_obj_t *s_add;       // shopping: the Add button

// Pairing
static char s_code[PAIR_CODE_LEN + 1];
static bool s_pair_offered;
static lv_obj_t *s_digits[PAIR_CODE_LEN], *s_code_row, *s_pair_bar, *s_pair_left, *s_pair_title, *s_pair_text,
    *s_pair_dot, *s_pair_btn;
static int s_pair_shown;  // what pair_refresh last drew, to rebuild only on a change

// The simulator supplies the board display's privacy hook.
void display_set_sensitive(bool on);

static void wifi_screen(int screen);
static void pair_build(void);
static void shop_build(void);
static int s_ident = UI_ID_SETTINGS;  // the header icon's colour: whose screen this is

// ---- frame ----------------------------------------------------------------------------------
static void back_cb(lv_event_t *e)
{
    (void)e;
    if (s_mode == MODE_WIFI && s_screen == UI_WIFI_PASSWORD && s_hidden) wifi_screen(UI_WIFI_HIDDEN);
    else if (s_mode == MODE_WIFI && (s_screen == UI_WIFI_PASSWORD || s_screen == UI_WIFI_FAILED || s_screen == UI_WIFI_HIDDEN)) wifi_screen(UI_WIFI_LIST);
    else ui_setup_close();
}

// Clears the overlay and draws the header (back / close, icon, title). Returns the body.
static lv_obj_t *frame(const char *title, int glyph, bool closes)
{
    display_set_sensitive(s_mode == MODE_PAIR || (s_mode == MODE_WIFI && s_screen == UI_WIFI_PASSWORD));
    if (!s_root) {
        ui_layer_going_up(UI_LAYER_SETUP);
        s_root = ui_layer_box(UI_LAYER_SETUP);
        lv_obj_set_size(s_root, UI_SCREEN_W, UI_SCREEN_H);
    }
    lv_obj_clean(s_root);
    s_list = s_status = s_ta = s_kb = s_eye = s_connect = s_add = NULL;
    s_code_row = s_pair_bar = s_pair_left = s_pair_title = s_pair_text = s_pair_dot = s_pair_btn = NULL;
    memset(s_digits, 0, sizeof(s_digits));
    lv_obj_set_style_bg_color(s_root, UI_HEX(TK.bg), 0);
    lv_obj_set_style_bg_opa(s_root, LV_OPA_COVER, 0);

    lv_obj_t *back = ui_icon_btn(s_root, closes ? LV_SYMBOL_CLOSE : LV_SYMBOL_LEFT, UI_TAP, UI_BTN_SECONDARY, back_cb, NULL);
    lv_obj_set_pos(back, UI_MARGIN, (UI_HEADER_H - UI_TAP) / 2);
    lv_obj_set_ext_click_area(back, 8);
    lv_obj_set_style_bg_color(back, UI_HEX(TK.surface), 0);
    lv_obj_t *icon = ui_icon(s_root, glyph, 26, TK.id[s_ident]);
    lv_obj_set_pos(icon, UI_MARGIN + UI_TAP + 16, (UI_HEADER_H - 26) / 2);
    lv_obj_t *t = ui_label(s_root, FT.title, TK.text, title);
    ui_one_line(t, 460);
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, UI_MARGIN + UI_TAP + 16 + 26 + 12, (UI_HEADER_H - lv_font_get_line_height(FT.title)) / 2);
    s_actions = ui_hbox(s_root, UI_SP_M);
    lv_obj_align(s_actions, LV_ALIGN_TOP_RIGHT, -UI_MARGIN, 0);
    lv_obj_set_height(s_actions, UI_HEADER_H);

    s_body = ui_box(s_root);
    lv_obj_set_pos(s_body, UI_BODY_X, UI_BODY_Y);
    lv_obj_set_size(s_body, UI_BODY_W, UI_BODY_H);
    return s_body;
}

static lv_obj_t *wrap_label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text, int w)
{
    lv_obj_t *l = ui_label(parent, font, color, text);
    lv_obj_set_width(l, w);
    lv_label_set_long_mode(l, LV_LABEL_LONG_WRAP);
    return l;
}

// A spinner, or a still quarter ring when animations are off.
static lv_obj_t *busy(lv_obj_t *parent, int size)
{
    lv_obj_t *s;
    if (ANIM) {
        s = lv_spinner_create(parent);
        lv_spinner_set_anim_params(s, 1000, 270);
        lv_obj_set_size(s, size, size);
        lv_obj_set_style_arc_width(s, 6, LV_PART_MAIN);
        lv_obj_set_style_arc_width(s, 6, LV_PART_INDICATOR);
        lv_obj_set_style_arc_color(s, UI_HEX(TK.surface2), LV_PART_MAIN);
        lv_obj_set_style_arc_color(s, UI_HEX(TK.accent), LV_PART_INDICATOR);
        lv_obj_remove_flag(s, LV_OBJ_FLAG_CLICKABLE);
    } else {
        s = ui_arc(parent, size, 6, 270, 360, TK.accent, TK.surface2);
        ui_arc_set(s, 25);
    }
    return s;
}

// Signal bars: 1-4 filled, from the RSSI.
static lv_obj_t *bars(lv_obj_t *parent, int rssi, uint32_t on, uint32_t off)
{
    int lit = rssi >= -55 ? 4 : rssi >= -67 ? 3 : rssi >= -77 ? 2 : 1;
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, 26, 22);
    for (int i = 0; i < 4; i++) {
        int h = 7 + i * 5;
        ui_rect(b, i * 7, 22 - h, 5, h, i < lit ? on : off, 2);
    }
    return b;
}

// ---- Wi-Fi: list -------------------------------------------------------------------------------
// A network's name is any 32 bytes: shown through hub_utf8_line(), joined with the bytes themselves.
static void status_refresh(void)
{
    if (!s_status) return;
    char ssid[NET_SSID_LEN], text[NET_SSID_LEN + 40];
    net_ssid(ssid, sizeof(ssid));
    if (net_connected() && ssid[0]) {
        char name[NET_SSID_LEN];
        hub_utf8_line(name, sizeof(name), ssid);
        snprintf(text, sizeof(text), "Connected to %s", name);
        ui_pill_set(s_status, TK.ok, text);
    } else {
        ui_pill_set(s_status, TK.text3, "Not connected");
    }
    lv_obj_t *l = lv_obj_get_child(s_status, 1);
    lv_obj_set_width(l, LEFT_W - 2 * UI_PAD_CARD - 20);
    lv_label_set_long_mode(l, LV_LABEL_LONG_WRAP);  // a long network name takes two lines, not "..."
}

static void row_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i < 0 || i >= s_n_aps) return;
    strlcpy(s_ssid, s_aps[i].ssid, sizeof(s_ssid));
    s_secure = s_aps[i].secure;
    s_authmode = s_aps[i].authmode;
    char cur[NET_SSID_LEN];
    net_ssid(cur, sizeof(cur));
    if (net_connected() && strcmp(cur, s_ssid) == 0) {
        ui_toast("Already connected", TK.ok);
        return;
    }
    if (s_aps[i].secure && !s_aps[i].saved) {
        wifi_screen(UI_WIFI_PASSWORD);
        return;
    }
    net_join(s_ssid, NULL, s_authmode);  // open network, or the saved password
    wifi_screen(UI_WIFI_CONNECTING);
}

static void hidden_cb(lv_event_t *e);

// The list's last row: for a network that hides its name.
static void hidden_row(void)
{
    lv_obj_t *r = ui_box(s_list);
    lv_obj_set_size(r, LV_PCT(100), ROW_H);
    lv_obj_set_style_radius(r, UI_R_CHIP, 0);
    lv_obj_set_style_pad_hor(r, UI_SP_M, 0);
    lv_obj_add_flag(r, LV_OBJ_FLAG_CLICKABLE);
    ui_press_style(r, TK.surface, TK.press);
    lv_obj_add_event_cb(r, hidden_cb, LV_EVENT_CLICKED, NULL);
    lv_obj_align(ui_label(r, FT.icon, TK.accent, LV_SYMBOL_PLUS), LV_ALIGN_LEFT_MID, 0, 0);
    lv_obj_align(ui_label(r, FT.body, TK.accent, "Hidden network"), LV_ALIGN_LEFT_MID, 40, 0);
}

static void list_fill(void)
{
    if (!s_list) return;
    lv_obj_clean(s_list);
    lv_obj_t *head = ui_section(s_list, "NETWORKS IN RANGE", TK.text2);
    lv_obj_set_style_margin_left(head, UI_SP_M, 0);
    lv_obj_set_style_margin_bottom(head, UI_SP_XS, 0);
    if (!s_scanned) {
        lv_obj_t *col = ui_vbox(s_list, UI_SP_L);
        lv_obj_set_size(col, LV_PCT(100), 300);
        lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        busy(col, 56);
        ui_label(col, FT.body, TK.text2, "Looking for networks…");
        return;
    }
    if (s_n_aps == 0) {
        lv_obj_t *box = ui_box(s_list);
        lv_obj_set_size(box, LV_PCT(100), 260);  // the row below still fits
        ui_empty(box, LV_SYMBOL_WIFI, "No networks found",
                 "Move closer, or check it is 2.4 GHz");
        hidden_row();
        return;
    }
    char cur[NET_SSID_LEN];
    net_ssid(cur, sizeof(cur));
    for (int i = 0; i < s_n_aps; i++) {
        const net_ap_t *a = &s_aps[i];
        bool here = net_connected() && strcmp(cur, a->ssid) == 0;
        lv_obj_t *r = ui_box(s_list);
        lv_obj_set_size(r, LV_PCT(100), ROW_H);
        lv_obj_set_style_radius(r, UI_R_CHIP, 0);
        lv_obj_set_style_pad_hor(r, UI_SP_M, 0);
        lv_obj_add_flag(r, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(r, TK.surface, TK.press);
        lv_obj_add_event_cb(r, row_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        lv_obj_align(bars(r, a->rssi, here ? TK.accent : TK.text, TK.dark ? TK.surface2 : TK.line), LV_ALIGN_LEFT_MID, 0, 0);
        char shown[NET_SSID_LEN];
        hub_utf8_line(shown, sizeof(shown), a->ssid);
        lv_obj_t *name = ui_label(r, here ? FT.heading : FT.body, TK.text, shown);
        int right = (a->secure ? 28 : 0) + (here || a->saved ? 120 : 0);
        ui_one_line(name, RIGHT_W - 2 * UI_SP_S - 2 * UI_SP_M - 40 - right);
        lv_obj_align(name, LV_ALIGN_LEFT_MID, 40, 0);
        lv_obj_t *right_box = ui_hbox(r, UI_SP_S);
        lv_obj_align(right_box, LV_ALIGN_RIGHT_MID, 0, 0);
        if (here || a->saved) {
            ui_label(right_box, FT.caption, here ? TK.ok : TK.text2,
                     here ? "Connected" : "Saved");
        }
        if (a->secure) ui_icon(right_box, UI_GLYPH_LOCK, 20, TK.text2);
    }
    hidden_row();
}

static void rescan_cb(lv_event_t *e)
{
    (void)e;
    s_scanned = false;
    list_fill();
    net_scan();
}

static void later_cb(lv_event_t *e)
{
    (void)e;
    ui_setup_close();
}

static void build_list(void)
{
    lv_obj_t *body = frame("Wi-Fi", UI_GLYPH_WIFI, true);
    lv_obj_t *rb = ui_icon_btn(s_actions, LV_SYMBOL_REFRESH, UI_TAP, UI_BTN_SECONDARY, rescan_cb, NULL);
    lv_obj_set_style_bg_color(rb, UI_HEX(TK.surface), 0);

    lv_obj_t *left = ui_card(body);
    lv_obj_set_size(left, LEFT_W, UI_BODY_H);
    lv_obj_set_flex_flow(left, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(left, UI_SP_M, 0);
    uint32_t id = TK.id[UI_ID_SETTINGS];
    lv_obj_t *tile = ui_rect(left, 0, 0, 56, 56, TK.fill_tiles ? id : ui_mix(id, TK.dark ? TK.surface : 0xFFFFFF, 18), 16);
    lv_obj_center(ui_icon(tile, UI_GLYPH_WIFI, 30, TK.fill_tiles ? ui_ink_on(id) : id));
    wrap_label(left, FT.title, TK.text,
               s_first_run ? "Connect to Wi-Fi" : "Choose a network",
               LEFT_W - 2 * UI_PAD_CARD);
    wrap_label(left, FT.label, TK.text2,
               "Bureau needs a 2.4 GHz network. It remembers up to five and joins the one in range.",
               LEFT_W - 2 * UI_PAD_CARD);
    lv_obj_t *grow = ui_box(left);
    lv_obj_set_flex_grow(grow, 1);
    lv_obj_set_width(grow, 1);
    s_status = ui_pill(left, TK.text3, "");
    lv_obj_set_style_bg_opa(s_status, LV_OPA_TRANSP, 0);
    lv_obj_set_style_pad_hor(s_status, 0, 0);
    status_refresh();
    if (s_first_run) ui_button(left, "Set up later", UI_BTN_SECONDARY, later_cb, NULL);

    s_list = ui_card(body);
    lv_obj_set_pos(s_list, RIGHT_X, 0);
    lv_obj_set_size(s_list, RIGHT_W, UI_BODY_H);
    lv_obj_set_style_pad_hor(s_list, UI_SP_S, 0);
    lv_obj_set_style_pad_ver(s_list, UI_SP_M, 0);
    lv_obj_set_flex_flow(s_list, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(s_list, 2, 0);
    lv_obj_add_flag(s_list, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_set_scroll_dir(s_list, LV_DIR_VER);
    lv_obj_set_scrollbar_mode(s_list, LV_SCROLLBAR_MODE_AUTO);
    lv_obj_set_style_width(s_list, 4, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_color(s_list, UI_HEX(TK.text3), LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_opa(s_list, LV_OPA_COVER, LV_PART_SCROLLBAR);
    lv_obj_remove_flag(s_list, LV_OBJ_FLAG_GESTURE_BUBBLE);
    list_fill();
}

// ---- the keyboards ---------------------------------------------------------------------------
// Digits on the first layer: Wi-Fi passwords are full of them. The bottom row's "AZERTY" /
// "QWERTY" key changes the letters (SET_AZERTY, for every keyboard here); it names the layout
// it switches to.
#define KB_DIGITS "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", LV_SYMBOL_BACKSPACE, "\n"
#define KB_BOTTOM(layout, a, b) "1#", layout, a, " ", b, LV_SYMBOL_OK, ""
// x, y (and w: AZERTY's bottom letter row is one shorter): after the letters; a, b: beside the space.
#define QWERTY_LOWER(x, y, a, b) \
    {KB_DIGITS, "q", "w", "e", "r", "t", "y", "u", "i", "o", "p", "\n", \
     "a", "s", "d", "f", "g", "h", "j", "k", "l", "\n", \
     "ABC", "z", "x", "c", "v", "b", "n", "m", x, y, "\n", KB_BOTTOM("AZERTY", a, b)}
#define QWERTY_UPPER(x, y, a, b) \
    {KB_DIGITS, "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "\n", \
     "A", "S", "D", "F", "G", "H", "J", "K", "L", "\n", \
     "abc", "Z", "X", "C", "V", "B", "N", "M", x, y, "\n", KB_BOTTOM("AZERTY", a, b)}
#define AZERTY_LOWER(w_, x, y, a, b) \
    {KB_DIGITS, "a", "z", "e", "r", "t", "y", "u", "i", "o", "p", "\n", \
     "q", "s", "d", "f", "g", "h", "j", "k", "l", "m", "\n", \
     "ABC", "w", "x", "c", "v", "b", "n", w_, x, y, "\n", KB_BOTTOM("QWERTY", a, b)}
#define AZERTY_UPPER(w_, x, y, a, b) \
    {KB_DIGITS, "A", "Z", "E", "R", "T", "Y", "U", "I", "O", "P", "\n", \
     "Q", "S", "D", "F", "G", "H", "J", "K", "L", "M", "\n", \
     "abc", "W", "X", "C", "V", "B", "N", w_, x, y, "\n", KB_BOTTOM("QWERTY", a, b)}
static const char *const KB_LOWER[] = QWERTY_LOWER(".", "-", "@", "_");
static const char *const KB_UPPER[] = QWERTY_UPPER(".", "-", "@", "_");
static const char *const KB_AZ_LOWER[] = AZERTY_LOWER("!", ".", "-", "@", "_");
static const char *const KB_AZ_UPPER[] = AZERTY_UPPER("!", ".", "-", "@", "_");
static const char *const KB_SYMBOLS[] = {
    "!", "@", "#", "$", "%", "^", "&", "*", "(", ")", LV_SYMBOL_BACKSPACE, "\n",
    "~", "`", "+", "=", "{", "}", "[", "]", "|", "\\", "\n",
    ";", ":", "'", "\"", "<", ">", "?", "/", ",", "\n",
    "abc", "\xE2\x82\xAC", "\xC2\xA3", "\xC2\xA7", "\xC2\xB0", ".", "-", "_", "\n",
    "ABC", " ", LV_SYMBOL_OK, ""};

#define K(w)  (w)                                                       // a character key, w units wide
#define KS(w) (LV_BUTTONMATRIX_CTRL_CHECKED | LV_BUTTONMATRIX_CTRL_NO_REPEAT | LV_BUTTONMATRIX_CTRL_CLICK_TRIG | (w))
#define KBS   (LV_BUTTONMATRIX_CTRL_CHECKED | 6)                          // backspace: repeats while held
static const lv_buttonmatrix_ctrl_t KB_CTRL_LETTERS[] = {
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), KBS,
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), KS(6), K(4), K(10), K(4), KS(8)};  // widths are 4 bits: 15 at most
static const lv_buttonmatrix_ctrl_t KB_CTRL_AZERTY[] = {
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), KBS,
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), KS(6), K(4), K(10), K(4), KS(8)};
static const lv_buttonmatrix_ctrl_t KB_CTRL_SYMBOLS[] = {
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), KBS,
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), K(4), K(4), K(4), K(4), K(4), K(4), K(4),
    KS(6), K(14), KS(8)};

// Shopping items: letters, then a layer of accents and punctuation (for names like "café").
static const char *const SHOP_LOWER[] = QWERTY_LOWER("'", "-", "\xC3\xA9", ",");
static const char *const SHOP_UPPER[] = QWERTY_UPPER("'", "-", "\xC3\x89", ",");
static const char *const SHOP_AZ_LOWER[] = AZERTY_LOWER(".", "'", "-", "\xC3\xA9", ",");
static const char *const SHOP_AZ_UPPER[] = AZERTY_UPPER(".", "'", "-", "\xC3\x89", ",");
static const char *const SHOP_ACCENTS[] = {
    "\xC3\xA0", "\xC3\xA2", "\xC3\xA4", "\xC3\xA7", "\xC3\xA8", "\xC3\xA9", "\xC3\xAA", "\xC3\xAB", "\xC3\xAE",
    "\xC3\xAF", LV_SYMBOL_BACKSPACE, "\n",  // à â ä ç è é ê ë î ï
    "\xC3\xB4", "\xC3\xB6", "\xC3\xB9", "\xC3\xBB", "\xC3\xBC", "\xC5\x93", "\xC3\xA6", "\xC3\xB1", "(", ")",
    "\n",  // ô ö ù û ü œ æ ñ
    "!", "?", "&", "/", "+", "%", "\xE2\x82\xAC", "\xC2\xB0", "\"", "\n",  // ... € ° "
    "abc", ".", ",", ":", ";", "'", "-", "\xC3\x97", "\n",  // × for "2 × lait"
    "ABC", " ", LV_SYMBOL_OK, ""};

// A map has its keys, four line breaks and the "" that ends it; LVGL reads one width per key.
#define KB_FITS(map, ctrl) \
    _Static_assert(sizeof(map) / sizeof((map)[0]) == sizeof(ctrl) / sizeof((ctrl)[0]) + 5, #map ": a width for every key")
KB_FITS(KB_LOWER, KB_CTRL_LETTERS);
KB_FITS(KB_UPPER, KB_CTRL_LETTERS);
KB_FITS(SHOP_LOWER, KB_CTRL_LETTERS);
KB_FITS(SHOP_UPPER, KB_CTRL_LETTERS);
KB_FITS(KB_AZ_LOWER, KB_CTRL_AZERTY);
KB_FITS(KB_AZ_UPPER, KB_CTRL_AZERTY);
KB_FITS(SHOP_AZ_LOWER, KB_CTRL_AZERTY);
KB_FITS(SHOP_AZ_UPPER, KB_CTRL_AZERTY);
KB_FITS(KB_SYMBOLS, KB_CTRL_SYMBOLS);
KB_FITS(SHOP_ACCENTS, KB_CTRL_SYMBOLS);

static void style_keyboard(lv_obj_t *kb);

// The letters as SET_AZERTY says. The layer shown stays the same.
static void kb_letters(bool shop)
{
    bool az = g_ui.set.on[SET_AZERTY];
    const lv_buttonmatrix_ctrl_t *ctrl = az ? KB_CTRL_AZERTY : KB_CTRL_LETTERS;
    const char *const *lower = shop ? (az ? SHOP_AZ_LOWER : SHOP_LOWER) : (az ? KB_AZ_LOWER : KB_LOWER);
    const char *const *upper = shop ? (az ? SHOP_AZ_UPPER : SHOP_UPPER) : (az ? KB_AZ_UPPER : KB_UPPER);
    lv_keyboard_set_map(s_kb, LV_KEYBOARD_MODE_TEXT_LOWER, lower, ctrl);
    lv_keyboard_set_map(s_kb, LV_KEYBOARD_MODE_TEXT_UPPER, upper, ctrl);
}

// In place of LVGL's handler, which would type the layout key's name.
static void kb_cb(lv_event_t *e)
{
    const char *key = lv_buttonmatrix_get_button_text(s_kb, lv_buttonmatrix_get_selected_button(s_kb));
    if (key && (strcmp(key, "AZERTY") == 0 || strcmp(key, "QWERTY") == 0)) {
        g_ui.set.on[SET_AZERTY] = key[0] == 'A';
        ui_settings_save_soon();
        kb_letters(s_mode == MODE_SHOP);
        return;
    }
    lv_keyboard_def_event_cb(e);
}

// The keyboard under the field s_ta.
static void kb_build(lv_obj_t *body, bool shop)
{
    s_kb = lv_keyboard_create(body);
    lv_obj_set_size(s_kb, UI_BODY_W, KB_H);
    lv_obj_align(s_kb, LV_ALIGN_TOP_LEFT, 0, KB_Y);  // the keyboard aligns itself to the bottom by default
    lv_obj_remove_event_cb(s_kb, lv_keyboard_def_event_cb);
    lv_obj_add_event_cb(s_kb, kb_cb, LV_EVENT_VALUE_CHANGED, NULL);
    kb_letters(shop);
    lv_keyboard_set_map(s_kb, LV_KEYBOARD_MODE_SPECIAL, shop ? SHOP_ACCENTS : KB_SYMBOLS, KB_CTRL_SYMBOLS);
    // Shopping: a capital to start with.
    lv_keyboard_set_mode(s_kb, shop ? LV_KEYBOARD_MODE_TEXT_UPPER : LV_KEYBOARD_MODE_TEXT_LOWER);
    lv_keyboard_set_textarea(s_kb, s_ta);
    lv_obj_remove_flag(s_kb, LV_OBJ_FLAG_GESTURE_BUBBLE);  // typing fast must not swipe pages
    style_keyboard(s_kb);
}

// The field being typed in, at the top left.
static void field_build(lv_obj_t *body, int w, int max, const char *placeholder, uint32_t accent, lv_event_cb_t cb)
{
    s_ta = lv_textarea_create(body);
    lv_obj_set_pos(s_ta, 0, 4);
    lv_obj_set_size(s_ta, w, UI_TAP_L);
    lv_textarea_set_one_line(s_ta, true);
    lv_textarea_set_max_length(s_ta, (uint32_t)max);
    lv_textarea_set_placeholder_text(s_ta, placeholder);
    lv_obj_set_style_text_font(s_ta, FT.heading, 0);
    lv_obj_set_style_text_color(s_ta, UI_HEX(TK.text), 0);
    lv_obj_set_style_text_color(s_ta, UI_HEX(TK.text3), LV_PART_TEXTAREA_PLACEHOLDER);
    lv_obj_set_style_bg_color(s_ta, UI_HEX(TK.surface), 0);
    lv_obj_set_style_bg_opa(s_ta, LV_OPA_COVER, 0);
    lv_obj_set_style_radius(s_ta, UI_R_CHIP, 0);
    lv_obj_set_style_border_width(s_ta, 2, 0);
    lv_obj_set_style_border_color(s_ta, UI_HEX(accent), 0);
    lv_obj_set_style_pad_hor(s_ta, UI_SP_L, 0);
    lv_obj_set_style_pad_ver(s_ta, 14, 0);
    lv_obj_set_style_shadow_width(s_ta, 0, 0);
    lv_obj_set_style_border_color(s_ta, UI_HEX(accent), LV_PART_CURSOR);
    lv_obj_set_style_anim_duration(s_ta, ANIM ? 500 : 0, LV_PART_CURSOR);  // no blinking without animations
    lv_obj_add_state(s_ta, LV_STATE_FOCUSED);
    lv_obj_remove_flag(s_ta, LV_OBJ_FLAG_SCROLL_ON_FOCUS);
    lv_obj_add_event_cb(s_ta, cb, LV_EVENT_ALL, NULL);
}

// ---- Wi-Fi: a hidden network's name ----------------------------------------------------------
static void hidden_enable(void)
{
    if (s_connect && s_ta) ui_enable(s_connect, wifi_ssid_valid(lv_textarea_get_text(s_ta)));
}

static void hidden_next(void)
{
    const char *name = lv_textarea_get_text(s_ta);
    if (!wifi_ssid_valid(name)) return;
    strlcpy(s_ssid, name, sizeof(s_ssid));
    s_secure = true;             // asked for; left empty, it is an open network
    s_authmode = WIFI_MIN_OPEN;  // no scan saw it: the password decides (wifi_auth_for_join)
    wifi_screen(UI_WIFI_PASSWORD);
}

static void hidden_next_cb(lv_event_t *e)
{
    (void)e;
    hidden_next();
}

static void hidden_ta_cb(lv_event_t *e)
{
    lv_event_code_t code = lv_event_get_code(e);
    if (code == LV_EVENT_VALUE_CHANGED) hidden_enable();
    else if (code == LV_EVENT_READY) hidden_next();
}

static void build_hidden(void)
{
    lv_obj_t *body = frame("Hidden network", UI_GLYPH_WIFI, false);
    int btn_w = 200;
    field_build(body, UI_BODY_W - btn_w - UI_SP_M, WIFI_SSID_MAX, "Its exact name, capitals too", TK.accent, hidden_ta_cb);
    s_connect = ui_button(body, "Next", UI_BTN_PRIMARY, hidden_next_cb, NULL);
    lv_obj_set_size(s_connect, btn_w, UI_TAP_L);
    lv_obj_set_pos(s_connect, UI_BODY_W - btn_w, 4);
    lv_textarea_set_text(s_ta, s_ssid);  // coming back to correct it
    hidden_enable();
    kb_build(body, false);
}

static void hidden_cb(lv_event_t *e)
{
    (void)e;
    s_hidden = true;
    s_ssid[0] = '\0';
    wifi_screen(UI_WIFI_HIDDEN);
}

// ---- Wi-Fi: password -------------------------------------------------------------------------
// A hidden network may be an open one: only its owner knows, so an empty password is allowed.
static bool pass_ok(const char *pass) { return wifi_pass_valid(pass) && (pass[0] || s_hidden); }

static void connect_enable(void)
{
    if (s_connect && s_ta) ui_enable(s_connect, pass_ok(lv_textarea_get_text(s_ta)));
}

static void do_connect(void)
{
    if (!s_ta) return;
    const char *pass = lv_textarea_get_text(s_ta);
    if (!pass_ok(pass)) return;
    net_join(s_ssid, pass, s_authmode);
    // Clear the visible field. LVGL may retain freed text in its heap.
    lv_textarea_set_text(s_ta, "");
    wifi_screen(UI_WIFI_CONNECTING);
}

static void connect_cb(lv_event_t *e)
{
    (void)e;
    do_connect();
}

static void ta_cb(lv_event_t *e)
{
    lv_event_code_t code = lv_event_get_code(e);
    if (code == LV_EVENT_VALUE_CHANGED) connect_enable();
    else if (code == LV_EVENT_READY) do_connect();
}

static void eye_cb(lv_event_t *e)
{
    (void)e;
    s_show_pass = !s_show_pass;
    lv_textarea_set_password_mode(s_ta, !s_show_pass);
    lv_label_set_text(ui_btn_label(s_eye), s_show_pass ? LV_SYMBOL_EYE_CLOSE : LV_SYMBOL_EYE_OPEN);
}

static void style_keyboard(lv_obj_t *kb)
{
    s_key_font = *FT.heading;
    s_key_font.fallback = FT.icon;
    lv_obj_set_style_bg_opa(kb, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(kb, 0, 0);
    lv_obj_set_style_pad_all(kb, 0, 0);
    lv_obj_set_style_pad_row(kb, UI_SP_S, 0);
    lv_obj_set_style_pad_column(kb, UI_SP_S, 0);
    lv_obj_set_style_radius(kb, 0, 0);
    lv_obj_set_style_text_font(kb, &s_key_font, LV_PART_ITEMS);
    lv_obj_set_style_text_color(kb, UI_HEX(TK.text), LV_PART_ITEMS);
    lv_obj_set_style_bg_color(kb, UI_HEX(TK.surface), LV_PART_ITEMS);
    lv_obj_set_style_bg_opa(kb, LV_OPA_COVER, LV_PART_ITEMS);
    lv_obj_set_style_radius(kb, UI_R_CHIP, LV_PART_ITEMS);
    lv_obj_set_style_border_width(kb, 0, LV_PART_ITEMS);
    lv_obj_set_style_shadow_width(kb, 0, LV_PART_ITEMS);
    lv_obj_set_style_bg_color(kb, UI_HEX(TK.press), LV_PART_ITEMS | LV_STATE_PRESSED);
    // Shift, layers, backspace: the quieter fill. OK: the accent.
    lv_obj_set_style_bg_color(kb, UI_HEX(TK.surface2), LV_PART_ITEMS | LV_STATE_CHECKED);
    lv_obj_set_style_text_color(kb, UI_HEX(TK.text), LV_PART_ITEMS | LV_STATE_CHECKED);
    lv_obj_set_style_bg_color(kb, UI_HEX(TK.press), LV_PART_ITEMS | LV_STATE_CHECKED | LV_STATE_PRESSED);
}

static void build_password(void)
{
    char title[NET_SSID_LEN + 8], name[NET_SSID_LEN];
    hub_utf8_line(name, sizeof(name), s_ssid);
    snprintf(title, sizeof(title), "\xE2\x80\x9C%s\xE2\x80\x9D", name);
    lv_obj_t *body = frame(title, UI_GLYPH_LOCK, false);
    s_show_pass = false;

    int btn_w = 200, eye = UI_TAP_L;
    int ta_w = UI_BODY_W - eye - btn_w - 2 * UI_SP_M;
    field_build(body, ta_w, WIFI_PASS_MAX, s_hidden ? "Password, if it has one" : "Password", TK.accent, ta_cb);
    lv_textarea_set_password_mode(s_ta, true);

    s_eye = ui_icon_btn(body, LV_SYMBOL_EYE_OPEN, eye, UI_BTN_SECONDARY, eye_cb, NULL);
    lv_obj_set_pos(s_eye, ta_w + UI_SP_M, 4);
    lv_obj_set_style_bg_color(s_eye, UI_HEX(TK.surface), 0);

    s_connect = ui_button(body, "Connect", UI_BTN_PRIMARY, connect_cb, NULL);
    lv_obj_set_size(s_connect, btn_w, UI_TAP_L);
    lv_obj_set_pos(s_connect, UI_BODY_W - btn_w, 4);
    connect_enable();

    kb_build(body, false);
}

// ---- shopping: type an item ---------------------------------------------------------------------

static void shop_enable(void)
{
    if (!s_add || !s_ta) return;
    const char *t = lv_textarea_get_text(s_ta);
    while (*t == ' ') t++;
    ui_enable(s_add, *t != '\0');
}

static void shop_add(void)
{
    // The text area counts characters, not bytes: an accented item can be longer than the
    // buffer, so it is cut between characters.
    char text[SHOP_TEXT_LEN];
    hub_utf8_copy(text, sizeof(text), lv_textarea_get_text(s_ta));
    // Trim the ends; nothing left: nothing to add.
    char *a = text;
    while (*a == ' ') a++;
    size_t n = strlen(a);
    while (n > 0 && a[n - 1] == ' ') a[--n] = '\0';
    if (!*a) return;
    char msg[SHOP_TEXT_LEN + 32];
    if (shopping_add(a) == SHOP_CHANGED) {
        ui_nav_broadcast(UI_EV_SHOPPING);
        snprintf(msg, sizeof(msg), "Added \xE2\x80\x9C%s\xE2\x80\x9D", a);
        ui_toast(msg, TK.id[UI_ID_SHOPPING]);
        // Ready for the next one: empty, and a capital to start with.
        lv_textarea_set_text(s_ta, "");
        lv_keyboard_set_mode(s_kb, LV_KEYBOARD_MODE_TEXT_UPPER);
    } else {
        snprintf(msg, sizeof(msg), "The list is full (%d items)", SHOP_MAX_ITEMS);
        ui_toast(msg, TK.warn);
    }
    shop_enable();
}

static void shop_add_cb(lv_event_t *e)
{
    (void)e;
    shop_add();
}

static void shop_ta_cb(lv_event_t *e)
{
    lv_event_code_t code = lv_event_get_code(e);
    if (code == LV_EVENT_READY) {
        shop_add();
        return;
    }
    if (code != LV_EVENT_VALUE_CHANGED) return;
    // A capital for the first letter, then back to small letters, like a phone.
    const char *t = lv_textarea_get_text(s_ta);
    if (strlen(t) == 1 && lv_keyboard_get_mode(s_kb) == LV_KEYBOARD_MODE_TEXT_UPPER)
        lv_keyboard_set_mode(s_kb, LV_KEYBOARD_MODE_TEXT_LOWER);
    shop_enable();
}

static void shop_build(void)
{
    s_ident = UI_ID_SHOPPING;
    lv_obj_t *body = frame("Add to the list", UI_GLYPH_BASKET, true);
    s_ident = UI_ID_SETTINGS;

    int btn_w = 200;
    int ta_w = UI_BODY_W - btn_w - UI_SP_M;
    field_build(body, ta_w, SHOP_TEXT_LEN - 1, "Milk, bread, coffee...", TK.id[UI_ID_SHOPPING], shop_ta_cb);

    s_add = ui_button(body, "Add", UI_BTN_PRIMARY, shop_add_cb, NULL);
    lv_obj_set_size(s_add, btn_w, UI_TAP_L);
    lv_obj_set_pos(s_add, UI_BODY_W - btn_w, 4);

    kb_build(body, true);
    shop_enable();
}

// The pairing code leaves the screen: it stops working, and Settings lists the computers again
// (one may have just paired, which can reorder the list).
static void pair_leave(void)
{
    pair_close();
    hub_memzero(s_code, sizeof(s_code));
    ui_settings_net_changed();
}

void ui_setup_shop_open(void)
{
    if (s_mode == MODE_PAIR) pair_leave();
    if (s_mode == MODE_WIFI) net_setup_closed();
    s_mode = MODE_SHOP;
    shop_build();
}

// ---- Wi-Fi: connecting / failed ----------------------------------------------------------------
static lv_obj_t *centre_column(lv_obj_t *body)
{
    lv_obj_t *col = ui_vbox(body, UI_SP_M);
    lv_obj_set_size(col, UI_BODY_W, UI_BODY_H);
    lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    return col;
}

static void build_connecting(void)
{
    lv_obj_t *col = centre_column(frame("Wi-Fi", UI_GLYPH_WIFI, true));
    lv_obj_t *sp = busy(col, 72);
    lv_obj_set_style_margin_bottom(sp, UI_SP_S, 0);
    char text[NET_SSID_LEN + 40], name[NET_SSID_LEN];
    hub_utf8_line(name, sizeof(name), s_ssid);
    snprintf(text, sizeof(text), "Connecting to \xE2\x80\x9C%s\xE2\x80\x9D…", name);
    lv_obj_t *t = ui_label(col, FT.title, TK.text, text);
    ui_one_line(t, 700);
    lv_obj_set_style_text_align(t, LV_TEXT_ALIGN_CENTER, 0);
    ui_label(col, FT.label, TK.text2, "This can take up to 15 seconds");
}

static void other_cb(lv_event_t *e)
{
    (void)e;
    wifi_screen(UI_WIFI_LIST);
}

static void retry_cb(lv_event_t *e)
{
    (void)e;
    if (s_hidden && s_fail == NET_JOIN_NOT_FOUND) {
        wifi_screen(UI_WIFI_HIDDEN);  // most likely the name
    } else if (s_secure) {
        wifi_screen(UI_WIFI_PASSWORD);
    } else {
        net_join(s_ssid, NULL, s_authmode);
        wifi_screen(UI_WIFI_CONNECTING);
    }
}

static void build_failed(void)
{
    lv_obj_t *col = centre_column(frame("Wi-Fi", UI_GLYPH_WIFI, false));
    lv_obj_t *ring = ui_rect(col, 0, 0, 80, 80, ui_mix(TK.hot, TK.bg, 18), UI_R_FULL);
    lv_obj_center(ui_label(ring, FT.icon_lg, TK.hot, LV_SYMBOL_WARNING));
    lv_obj_set_style_margin_bottom(ring, UI_SP_S, 0);
    char text[NET_SSID_LEN + 48], name[NET_SSID_LEN];
    hub_utf8_line(name, sizeof(name), s_ssid);
    snprintf(text, sizeof(text), "Couldn't join \xE2\x80\x9C%s\xE2\x80\x9D", name);
    lv_obj_t *t = ui_label(col, FT.title, TK.text, text);
    ui_one_line(t, 700);
    lv_obj_set_style_text_align(t, LV_TEXT_ALIGN_CENTER, 0);
    const char *why = s_fail == NET_JOIN_BAD_PASSWORD
                          ? "The password was not accepted. Check it and try again."
                      : s_fail == NET_JOIN_NOT_FOUND && s_hidden
                          ? "No 2.4 GHz network with that name answered. Check the name: capitals count."
                      : s_fail == NET_JOIN_NOT_FOUND
                          ? "The network is out of range, or not a 2.4 GHz network."
                          : "The network didn't answer. Try again in a moment.";
    lv_obj_t *w = wrap_label(col, FT.body, TK.text2, why, 560);
    lv_obj_set_style_text_align(w, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_t *btns = ui_hbox(col, UI_SP_M);
    lv_obj_set_style_margin_top(btns, UI_SP_L, 0);
    ui_button(btns, "Other network", UI_BTN_SECONDARY, other_cb, NULL);
    ui_button(btns, "Try again", UI_BTN_PRIMARY, retry_cb, NULL);
}

static void wifi_screen(int screen)
{
    s_mode = MODE_WIFI;
    s_screen = screen;
    switch (screen) {
    case UI_WIFI_PASSWORD: build_password(); break;
    case UI_WIFI_CONNECTING: build_connecting(); break;
    case UI_WIFI_FAILED: build_failed(); break;
    case UI_WIFI_HIDDEN: build_hidden(); break;
    default:
        s_screen = UI_WIFI_LIST;
        s_hidden = false;
        build_list();
        break;
    }
}

// ---- pairing --------------------------------------------------------------------------------------
enum { PAIR_SHOW_CODE, PAIR_SHOW_EXPIRED, PAIR_SHOW_LOCKED, PAIR_SHOW_DONE };

static int pair_show(const pair_status_t *st)
{
    if (st->just_paired) return PAIR_SHOW_DONE;
    if (st->locked) return PAIR_SHOW_LOCKED;
    return st->active && s_code[0] ? PAIR_SHOW_CODE : PAIR_SHOW_EXPIRED;
}

static void new_code_cb(lv_event_t *e)
{
    (void)e;
    if (!pair_open(s_code)) hub_memzero(s_code, sizeof(s_code));
    s_pair_shown = -1;
    pair_build();
}

static void done_cb(lv_event_t *e)
{
    (void)e;
    ui_setup_close();
}

static lv_obj_t *step(lv_obj_t *parent, int n, const char *text)
{
    lv_obj_t *row = ui_box(parent);
    lv_obj_set_size(row, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_t *dot = ui_rect(row, 0, 0, 32, 32, TK.surface2, UI_R_FULL);
    char num[4];
    snprintf(num, sizeof(num), "%d", n);
    lv_obj_center(ui_label(dot, FT.heading, TK.text, num));
    lv_obj_t *t = wrap_label(row, FT.body, TK.text, text, LEFT_W + 40 - 2 * UI_PAD_CARD - 44);
    lv_obj_set_pos(t, 44, 4);
    return row;
}

static void pair_refresh(void)
{
    if (s_mode != MODE_PAIR || !s_root) return;
    pair_status_t st;
    pair_status(&st);
    int show = pair_show(&st);
    if (show != PAIR_SHOW_CODE) hub_memzero(s_code, sizeof(s_code));
    if (show != s_pair_shown) {
        s_pair_shown = show;
        pair_build();
        if (show == PAIR_SHOW_DONE) {
            char t[PAIR_NAME_LEN + 32];
            snprintf(t, sizeof(t), "Paired with %s", st.paired_name);
            ui_toast(t, TK.ok);
        }
        return;
    }
    char buf[64];
    if (show == PAIR_SHOW_CODE && s_pair_bar) {
        lv_bar_set_value(s_pair_bar, st.code_left_s * 100 / (PAIR_VALID_MS / 1000), LV_ANIM_OFF);
        snprintf(buf, sizeof(buf), "Valid for %d:%02d", st.code_left_s / 60, st.code_left_s % 60);
        lv_label_set_text(s_pair_left, buf);
    } else if (show == PAIR_SHOW_LOCKED && s_pair_text) {
        snprintf(buf, sizeof(buf), "Try again in %d:%02d", st.lock_left_s / 60, st.lock_left_s % 60);
        lv_label_set_text(s_pair_text, buf);
    }
}

static void pair_build(void)
{
    lv_obj_t *body = frame("Pair a computer", UI_GLYPH_TERMINAL, true);
    pair_status_t st;
    pair_status(&st);
    if (s_pair_shown < 0) {
        s_pair_shown = pair_show(&st);
    }
    int lw = LEFT_W + 40;

    lv_obj_t *left = ui_card(body);
    lv_obj_set_size(left, lw, UI_BODY_H);
    lv_obj_set_flex_flow(left, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(left, UI_SP_L, 0);
    ui_section(left, "ON YOUR COMPUTER", TK.text2);
    step(left, 1, "Install the Bureau app");
    lv_obj_t *s2 = step(left, 2, "In a terminal, run");
    lv_obj_t *chip = ui_rect(s2, 44, 34, 180, 40, TK.surface2, UI_R_CHIP);
    lv_obj_center(ui_label(chip, FT.heading, TK.accent, "bureau pair"));
    lv_obj_set_height(s2, 78);
    step(left, 3, "Type the code shown here");
    lv_obj_t *grow = ui_box(left);
    lv_obj_set_flex_grow(grow, 1);
    lv_obj_set_width(grow, 1);
    wrap_label(left, FT.caption, TK.text2,
               "The code works once, only while this screen is open. The fingerprint "
               "your computer shows should match the one here.",
               lw - 2 * UI_PAD_CARD);

    int rx = lw + UI_GAP, rw = UI_BODY_W - rx;
    lv_obj_t *right = ui_card(body);
    lv_obj_set_pos(right, rx, 0);
    lv_obj_set_size(right, rw, UI_BODY_H);
    lv_obj_set_flex_flow(right, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(right, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(right, UI_SP_L, 0);
    lv_obj_t *sec = ui_section(right, "PAIRING CODE", TK.text2);
    lv_obj_set_width(sec, LV_PCT(100));

    if (s_pair_shown == PAIR_SHOW_DONE) {
        lv_obj_t *col = ui_vbox(right, UI_SP_M);
        lv_obj_set_width(col, LV_PCT(100));
        lv_obj_set_flex_grow(col, 1);
        lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        lv_obj_t *ring = ui_rect(col, 0, 0, 80, 80, ui_mix(TK.ok, TK.surface, 20), UI_R_FULL);
        lv_obj_center(ui_label(ring, FT.icon_lg, TK.ok, LV_SYMBOL_OK));
        char t[PAIR_NAME_LEN + 32];
        snprintf(t, sizeof(t), "Paired with %s", st.paired_name);
        lv_obj_t *tl = ui_label(col, FT.title, TK.text, t);
        ui_one_line(tl, rw - 2 * UI_PAD_CARD);
        lv_obj_set_style_text_align(tl, LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_t *h = wrap_label(col, FT.label, TK.text2,
                                 "It connects by itself from now on.",
                                 rw - 2 * UI_PAD_CARD);
        lv_obj_set_style_text_align(h, LV_TEXT_ALIGN_CENTER, 0);
        s_pair_btn = ui_button(right, "Done", UI_BTN_PRIMARY, done_cb, NULL);
        return;
    }

    // Six digit boxes, a wider gap in the middle ("482 913").
    s_code_row = ui_box(right);
    int bw = 52, gap = UI_SP_S;
    lv_obj_set_size(s_code_row, 6 * bw + 5 * gap + UI_SP_L, 80);
    bool live = s_pair_shown == PAIR_SHOW_CODE;
    for (int i = 0; i < PAIR_CODE_LEN; i++) {
        int x = i * (bw + gap) + (i >= 3 ? UI_SP_L : 0);
        lv_obj_t *b = ui_rect(s_code_row, x, 0, bw, 80, TK.surface2, UI_R_CHIP);
        char d[2] = {s_code[i], 0};
        s_digits[i] = ui_label(b, FT.hero, live ? TK.text : TK.text3, live ? d : UI_DASH);
        lv_obj_center(s_digits[i]);
    }

    if (live) {
        s_pair_bar = ui_bar(right, TK.accent, TK.surface2);
        lv_obj_set_size(s_pair_bar, 6 * bw + 5 * gap + UI_SP_L, 6);
        s_pair_left = ui_label(right, FT.label, TK.text2, "");
        lv_obj_t *wait = ui_hbox(right, UI_SP_S);
        s_pair_dot = ui_dot(wait, 10, TK.accent);
        ui_pulse(s_pair_dot, true, UI_DUR_PULSE);
        ui_label(wait, FT.body, TK.text, "Waiting for your computer…");
        // What `bureau pair` prints: the person checks the computer saw this board.
        const char *fp = tls_identity_fingerprint();
        if (fp[0]) {
            char t[TLS_FP_TEXT_LEN + 16];
            snprintf(t, sizeof(t), "Fingerprint %s", fp);
            ui_label(right, FT.label, TK.text2, t);
        }
    } else {
        bool locked = s_pair_shown == PAIR_SHOW_LOCKED;
        s_pair_title = ui_label(right, FT.heading, locked ? TK.hot : TK.text,
                                locked ? "Too many wrong codes"
                                       : "This code has expired");
        s_pair_text = ui_label(right, FT.label, TK.text2,
                               locked ? "" : "Make a new one when your computer is ready.");
        lv_obj_set_width(s_pair_text, rw - 2 * UI_PAD_CARD);
        lv_obj_set_style_text_align(s_pair_text, LV_TEXT_ALIGN_CENTER, 0);
        lv_label_set_long_mode(s_pair_text, LV_LABEL_LONG_WRAP);
        s_pair_btn = ui_button(right, "New code", UI_BTN_PRIMARY, new_code_cb, NULL);
        ui_enable(s_pair_btn, !locked);
    }
    pair_refresh();
}

// ---- public -------------------------------------------------------------------------------------
// Anyone touching the Wi-Fi screens, wherever on them (keyboard keys, scrolling): the board's own
// attempts wait for them (wifi_plan.h).
static void touch_cb(lv_event_t *e)
{
    (void)e;
    if (s_mode == MODE_WIFI) net_setup_touched();
}

static void hook_touches(void)
{
    static bool s_hooked;
    if (s_hooked) return;
    s_hooked = true;
    for (lv_indev_t *in = lv_indev_get_next(NULL); in; in = lv_indev_get_next(in)) {
        if (lv_indev_get_type(in) == LV_INDEV_TYPE_POINTER) lv_indev_add_event_cb(in, touch_cb, LV_EVENT_PRESSED, NULL);
    }
}

void ui_setup_wifi_open(bool first_run)
{
    if (s_mode == MODE_PAIR) pair_leave();
    hook_touches();
    s_first_run = first_run;
    s_scanned = false;
    net_setup_opened(first_run);
    wifi_screen(UI_WIFI_LIST);
    net_scan();
}

void ui_setup_pair_open(void)
{
    if (s_mode == MODE_WIFI) net_setup_closed();
    s_mode = MODE_PAIR;
    s_pair_offered = true;  // opened once, by hand or by itself: never pushed again this boot
    if (!pair_open(s_code)) hub_memzero(s_code, sizeof(s_code));  // locked out: the screen says so
    s_pair_shown = -1;
    pair_build();
}

static void delete_root(void)
{
    if (!s_root) return;
    lv_obj_delete(s_root);
    s_root = NULL;
    display_set_sensitive(false);
    s_list = s_status = s_ta = s_kb = s_eye = s_connect = s_add = NULL;
    s_code_row = s_pair_bar = s_pair_left = s_pair_title = s_pair_text = s_pair_dot = s_pair_btn = NULL;
}

void ui_setup_close(void)
{
    if (s_mode == MODE_PAIR) pair_leave();  // the code stops working the moment it leaves the screen
    if (s_mode == MODE_WIFI) net_setup_closed();
    hub_memzero(s_code, sizeof(s_code));
    s_mode = MODE_NONE;
    delete_root();
}

void ui_setup_wifi_show(int screen, const char *ssid, int fail_reason)
{
    if (s_mode == MODE_PAIR) pair_leave();
    hook_touches();
    if (ssid) strlcpy(s_ssid, ssid, sizeof(s_ssid));
    s_secure = true;
    s_authmode = WIFI_MIN_WPA2;
    s_hidden = screen == UI_WIFI_HIDDEN;
    s_fail = fail_reason;
    if (s_mode != MODE_WIFI) net_setup_opened(false);
    wifi_screen(screen);
}

void ui_setup_event(int ev)
{
    switch (ev) {
    case UI_EV_TICK:
        if (s_mode == MODE_PAIR) pair_refresh();
        // A board nobody can sign in to: show the pairing code once Wi-Fi works.
        if (!s_pair_offered && net_connected() && pair_no_credentials() && ui_layer_may_open(UI_LAYER_SETUP, UI_OPEN_OFFER)) {
            ui_setup_pair_open();
        }
        break;
    case UI_EV_DESTROY:
        // A theme change rebuilds everything: keep the state, drop the objects,
        // and build the same step again afterwards (ui_setup_rebuilt).
        s_reopen = s_mode;
        delete_root();
        break;
    default: break;
    }
}

void ui_setup_rebuilt(void)
{
    int m = s_reopen;
    s_reopen = MODE_NONE;
    if (m == MODE_WIFI) {
        wifi_screen(s_screen == UI_WIFI_PASSWORD ? UI_WIFI_LIST : s_screen);
    } else if (m == MODE_PAIR) {
        s_pair_shown = -1;
        pair_build();
    } else if (m == MODE_SHOP) {
        shop_build();  // what was typed is lost with a theme change; rare while typing
    }
}

// ---- from the net task (display_lock() held) -------------------------------------------------------
void ui_wifi_scan_done(const net_ap_t *aps, int n)
{
    if (n > NET_SCAN_MAX) n = NET_SCAN_MAX;
    if (n < 0 || !aps) n = 0;
    if (!s_aps) s_aps = lv_malloc(NET_SCAN_MAX * sizeof(s_aps[0]));
    if (!s_aps) n = 0;
    if (n) memcpy(s_aps, aps, (size_t)n * sizeof(s_aps[0]));
    s_n_aps = n;
    s_scanned = true;
    if (s_mode == MODE_WIFI && s_screen == UI_WIFI_LIST) list_fill();
}

void ui_wifi_join_done(int result, const char *ssid)
{
    if (s_mode != MODE_WIFI || s_screen != UI_WIFI_CONNECTING || strcmp(ssid, s_ssid) != 0) return;
    if (result == NET_JOIN_OK || result == NET_JOIN_NOT_SAVED) {
        bool first = s_first_run;
        ui_setup_close();
        char t[NET_SSID_LEN + 32], name[NET_SSID_LEN];
        hub_utf8_line(name, sizeof(name), ssid);
        snprintf(t, sizeof(t), "Connected to %s", name);
        if (result == NET_JOIN_NOT_SAVED) ui_toast("Connected, but the network could not be saved", TK.warn);
        else ui_toast(t, TK.ok);
        if (first && pair_no_credentials()) ui_setup_pair_open();
        return;
    }
    s_fail = result;
    wifi_screen(UI_WIFI_FAILED);
}

bool ui_wifi_offer_setup(void)
{
    if (s_mode == MODE_WIFI) return true;  // someone opened it already: no need for an offer
    if (!ui_layer_may_open(UI_LAYER_SETUP, UI_OPEN_URGENT)) return false;  // set-up or the test is up, or an update
    ui_setup_wifi_open(true);
    return true;
}

void ui_wifi_offer_over(void)
{
    // Past the list someone has picked a network or typed something: theirs to close.
    if (s_mode == MODE_WIFI && s_screen == UI_WIFI_LIST) ui_setup_close();
}

// On the UI task: a layout pass is too deep for the net task's stack.
static void list_scroll_back(void *y)
{
    if (s_mode != MODE_WIFI || s_screen != UI_WIFI_LIST || !s_list) return;
    lv_obj_update_layout(s_list);
    lv_obj_scroll_to_y(s_list, (int32_t)(intptr_t)y, LV_ANIM_OFF);
}

// The same for Settings' rows, which lay themselves out as they change.
static void settings_changed(void *arg)
{
    (void)arg;
    ui_settings_net_changed();
}

// Called on the net task too (net.c), whose stack is small.
void ui_wifi_changed(void)
{
    status_refresh();
    if (s_mode == MODE_WIFI && s_screen == UI_WIFI_LIST && s_scanned) {
        // The same networks, one marked differently: the list stays where it was scrolled to.
        int32_t y = s_list ? lv_obj_get_scroll_y(s_list) : 0;
        list_fill();
        if (y > 0) lv_async_call(list_scroll_back, (void *)(intptr_t)y);
    }
    lv_async_call_cancel(settings_changed, NULL);  // several changes at once: one repaint
    lv_async_call(settings_changed, NULL);
}
