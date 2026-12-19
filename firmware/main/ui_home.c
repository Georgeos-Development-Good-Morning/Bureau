// Home: a bento board of widget tiles over a floating dock (the dock is ui_nav.c's).
//
//   row 1  [ clock ][ weather ][ music          ]
//   row 2  [ system ][ agenda ][ transit ][ lights ]      (or shopping / "connect")
//
// While a Claude Code session waits on the user (a permission prompt, or a reply),
// a Claude tile joins row 2 with the highest priority after "connect", so the least
// urgent tile (agenda, then shopping) makes room for it until nobody is waiting.
//
// Every tile is a door to its app. Tiles whose data is missing or switched off
// leave the board and the others share the room by weight, so the board stays
// balanced from "everything" down to a clock and the weather. While the
// computer is away, its tiles step aside for one that says so.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "hub_session.h"
#include "net.h"
#include "shopping.h"
#include "ui_actions.h"
#include "ui_internal.h"
#include "ui_transit_view.h"
#include "ui_layout.h"
#include "ui_light_view.h"

enum { T_CLOCK, T_WEATHER, T_MUSIC, T_CONNECT, T_SYSTEM, T_CLAUDE, T_AGENDA, T_TRANSIT, T_LIGHTS, T_SHOPPING, T_COUNT };

static const int TILE_ID[T_COUNT] = {UI_ID_CLOCK,  UI_ID_WEATHER, UI_ID_MUSIC,   UI_ID_CONNECT, UI_ID_SYSTEM,
                                     UI_ID_CLAUDE, UI_ID_AGENDA,  UI_ID_TRANSIT, UI_ID_LIGHTS,  UI_ID_SHOPPING};
static const int TILE_TAB[T_COUNT] = {-1,
                                      UI_TAB_WEATHER,
                                      UI_TAB_MUSIC,
                                      -1,
                                      UI_TAB_SYSTEM,
                                      UI_TAB_CLAUDE,
                                      UI_TAB_AGENDA,
                                      UI_TAB_TRANSIT,
                                      UI_TAB_LIGHTS,
                                      UI_TAB_SHOPPING};
// Share of the row each tile takes (they are scaled to fill it).
static const int TILE_WEIGHT[T_COUNT] = {300, 176, 268, 380, 176, 168, 168, 152, 236, 220};
// Row 2's tiles are narrower: a little less padding gives their content the room.
#define PAD_ROW2 14
// Row 2 holds at most four tiles; when more want in, the last of these stay out (ui_layout.c).
static const int ROW2_PRIORITY[] = {T_CONNECT, T_CLAUDE, T_SYSTEM, T_LIGHTS, T_TRANSIT, T_AGENDA, T_SHOPPING};

static struct {
    lv_obj_t *obj;
    ui_pal_t pal;
    int w, h;
    bool on;
} s_tile[T_COUNT];

// clock
static lv_obj_t *s_greet_dot, *s_greet, *s_time, *s_ampm, *s_date;
// weather
static lv_obj_t *s_wx_icon, *s_wx_temp, *s_wx_text, *s_wx_hi;
static int s_wx_drawn = -1;
// music
static lv_obj_t *s_art, *s_art_ph, *s_art_ph_icon, *s_mu_title, *s_mu_artist, *s_mu_bar;
static lv_obj_t *s_mu_controls, *s_mu_prev, *s_mu_play, *s_mu_next;
// connect
static lv_obj_t *s_cn_icon, *s_cn_title, *s_cn_hint, *s_cn_host;
// system
static lv_obj_t *s_sys_group, *s_ring[3], *s_ring_val[3], *s_ring_name[3], *s_spark, *s_spark_cap;
static lv_chart_series_t *s_spark_ser;
// claude
static lv_obj_t *s_cl_icon, *s_cl_caption, *s_cl_dot, *s_cl_state, *s_cl_project, *s_cl_detail;
// agenda
static lv_obj_t *s_ag_caption, *s_ag_title;
static ui_metric_t s_ag_num;
// transit
static lv_obj_t *s_tr_glyph, *s_tr_chip, *s_tr_route, *s_tr_dest, *s_tr_then;
static ui_metric_t s_tr_min;
static int s_tr_old;  // minutes the times shown are out of date by, 0 while they are fresh
// lights
#define HOME_LIGHTS 4
static lv_obj_t *s_li_caption, *s_li_chip[HOME_LIGHTS], *s_li_name[HOME_LIGHTS];
static lv_obj_t *s_li_mark[HOME_LIGHTS];  // a light that isn't responding: a warning dot in the corner
// shopping
#define HOME_SHOP 6
static lv_obj_t *s_sh_caption, *s_sh_row[HOME_SHOP], *s_sh_more, *s_sh_empty;
// status, under the board
static lv_obj_t *s_status, *s_status_dot, *s_status_moon, *s_status_text;
// do not disturb, right of the dock
static lv_obj_t *s_dnd, *s_dnd_icon;
// battery, right of the dock (boards with one only)
static lv_obj_t *s_batt, *s_batt_icon, *s_batt_text;

static bool s_shown;

// ---- helpers --------------------------------------------------------------------------------
static lv_obj_t *text(lv_obj_t *parent, const lv_font_t *f, uint32_t c, const char *s, int x, int y)
{
    lv_obj_t *l = ui_label(parent, f, c, s);
    lv_obj_set_pos(l, x, y);
    return l;
}

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

static int tile_pad(int t) { return t >= T_CONNECT ? PAD_ROW2 : UI_PAD_TILE; }
static int content_w(int t) { return s_tile[t].w - 2 * tile_pad(t); }
static int content_h(int t) { return s_tile[t].h - 2 * tile_pad(t); }

// ---- clock ----------------------------------------------------------------------------------
// Holding the clock opens Standby; a tap starts a focus session (or offers to stop one).
static const int FOCUS_MIN[] = {15, 25, 50};

static void focus_pick_cb(int index)
{
    if (index >= 0 && index < 3) ui_focus_start(FOCUS_MIN[index]);
}

static void focus_stop_ok(void *user)
{
    (void)user;
    ui_focus_stop();
}

// Also from the moon button: during a session, do not disturb is the session's.
static void focus_open(void)
{
    if (ui_focus_active()) {
        char left[40];
        ui_focus_text(left, sizeof(left), false);
        ui_dialog("Stop focusing?", left, "Stop",
                  "Keep going", focus_stop_ok, NULL);
        return;
    }
    static const char *const labels[] = {"15 min", "25 min", "50 min"};
    ui_choice("Focus",
              "Do not disturb until the timer ends. A little celebration when it does.",
              labels, 3, 1, "Touch and hold the clock for Standby.",
              focus_pick_cb);
}

static void clock_hold_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;
    if (lv_event_get_code(e) == LV_EVENT_LONG_PRESSED) {
        if (in) lv_indev_wait_release(in);
        ui_ambient_show(true);
    } else {
        focus_open();
    }
}

static void clock_build(lv_obj_t *t, ui_pal_t p)
{
    lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
    ui_press_style(t, p.bg, p.press);
    lv_obj_add_event_cb(t, clock_hold_cb, LV_EVENT_LONG_PRESSED, NULL);
    lv_obj_add_event_cb(t, clock_hold_cb, LV_EVENT_SHORT_CLICKED, NULL);
    s_greet_dot = ui_dot(t, 10, TK.sun);
    lv_obj_set_pos(s_greet_dot, 2, 7);
    s_greet = text(t, FT.label, p.fg2, "", 20, 0);
    s_time = text(t, FT.display, p.fg, "--:--", -4, 10);
    lv_obj_set_style_text_letter_space(s_time, -2, 0);
    s_ampm = ui_label(t, FT.title, p.fg2, "");
    s_date = ui_label(t, FT.body, p.fg, "");
    lv_obj_align(s_date, LV_ALIGN_BOTTOM_LEFT, 0, 2);
}

static void clock_refresh(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_year < 120) {  // the clock is not set yet (no SNTP)
        set_text(s_time, "--:--");
        ui_text_color(s_time, TK.fill_tiles ? s_tile[T_CLOCK].pal.fg2 : TK.text3);
        set_text(s_greet, "Setting the clock...");
        set_text(s_date, "");
        ui_show(s_ampm, false);
        return;
    }
    ui_text_color(s_time, s_tile[T_CLOCK].pal.fg);
    char buf[48];
    if (g_ui.set.on[SET_CLOCK_24H]) {
        snprintf(buf, sizeof(buf), "%02d:%02d", tm.tm_hour, tm.tm_min);
        ui_show(s_ampm, false);
    } else {
        int h = tm.tm_hour % 12;
        snprintf(buf, sizeof(buf), "%d:%02d", h ? h : 12, tm.tm_min);
        set_text(s_ampm, tm.tm_hour < 12 ? "AM" : "PM");
        ui_show(s_ampm, true);
    }
    set_text(s_time, buf);
    // A wide clock tile (bare boards) centres the block instead of leaving the right half empty.
    int x0 = 0;
    if (content_w(T_CLOCK) > 400) {
        lv_obj_update_layout(s_time);
        int block = lv_obj_get_width(s_time) + (g_ui.set.on[SET_CLOCK_24H] ? 0 : 60);
        x0 = (content_w(T_CLOCK) - block) / 2;
    }
    lv_obj_set_x(s_time, x0 - 4);
    lv_obj_set_x(s_greet_dot, x0 + 2);
    lv_obj_set_x(s_greet, x0 + 20);
    lv_obj_align(s_date, LV_ALIGN_BOTTOM_LEFT, x0, 2);
    if (!lv_obj_has_flag(s_ampm, LV_OBJ_FLAG_HIDDEN)) lv_obj_align_to(s_ampm, s_time, LV_ALIGN_OUT_RIGHT_BOTTOM, 6, -20);
    snprintf(buf, sizeof(buf), "%s, %s %d", ui_weekday(tm.tm_wday), ui_month(tm.tm_mon), tm.tm_mday);
    set_text(s_date, buf);
    bool day = tm.tm_hour >= 6 && tm.tm_hour < 19;
    char focus[40];
    ui_focus_text(focus, sizeof(focus), false);
    // Focusing: the greeting line counts down instead, in the accent colour.
    set_text(s_greet, focus[0] ? focus : ui_greeting(&tm));
    ui_bg(s_greet_dot, focus[0] ? TK.accent : day ? TK.sun : (TK.fill_tiles ? s_tile[T_CLOCK].pal.fg2 : TK.moon));
}

// ---- weather --------------------------------------------------------------------------------
static void weather_build(lv_obj_t *t, ui_pal_t p)
{
    // Icon, then the temperature, then conditions and today's range underneath.
    s_wx_icon = ui_box(t);
    lv_obj_set_pos(s_wx_icon, -4, -6);
    s_wx_temp = ui_label(t, FT.hero, p.fg, "");
    lv_obj_align(s_wx_temp, LV_ALIGN_BOTTOM_LEFT, -2, -38);
    s_wx_text = ui_label(t, FT.label, p.fg, "");
    lv_obj_align(s_wx_text, LV_ALIGN_BOTTOM_LEFT, 0, -18);
    s_wx_hi = ui_label(t, FT.caption, p.fg2, "");
    lv_obj_align(s_wx_hi, LV_ALIGN_BOTTOM_LEFT, 0, 3);
}

// Midnight and Frost tint the weather tile, faintly, with the sky outside: warm in the sun,
// blue in the rain, cool in snow or fog. Aurora's tile already is a sky.
static uint32_t weather_tint(int kind, bool day)
{
    uint32_t base = ui_pal(UI_ID_WEATHER).bg;
    if (TK.fill_tiles || kind < 0) return base;
    uint32_t c;
    int pct;
    switch (kind) {
    case UI_WX_CLEAR: c = day ? TK.sun : TK.id[UI_ID_WEATHER]; pct = day ? 8 : 5; break;
    case UI_WX_PARTLY: c = day ? TK.sun : TK.id[UI_ID_WEATHER]; pct = 5; break;
    case UI_WX_DRIZZLE:
    case UI_WX_RAIN:
    case UI_WX_STORM: c = TK.rain; pct = TK.dark ? 9 : 7; break;
    case UI_WX_SNOW: c = TK.dark ? 0xCFE3FF : 0x7FA6D9; pct = TK.dark ? 7 : 9; break;
    default: c = TK.cloud; pct = 6; break;
    }
    return ui_mix(c, base, pct);
}

static void weather_refresh(void)
{
    if (!g_ui.weather.valid) return;
    const ui_weather_t *w = &g_ui.weather;
    bool known = w->code >= 0;  // the forecast may leave the conditions out
    int kind = known ? ui_wx_kind(w->code) : -1;
    int key = known ? kind * 2 + w->is_day : 99;  // 99: no icon
    if (s_wx_drawn != key) {
        s_wx_drawn = key;
        uint32_t bg = weather_tint(kind, w->is_day);
        s_tile[T_WEATHER].pal.bg = bg;
        if (!TK.fill_tiles) ui_bg(s_tile[T_WEATHER].obj, bg);
        if (known) ui_wx_icon(s_wx_icon, 60, kind, w->is_day, bg);
        else lv_obj_clean(s_wx_icon);
    }
    uint32_t stale = TK.fill_tiles ? s_tile[T_WEATHER].pal.fg2 : TK.text3;
    char buf[64];
    snprintf(buf, sizeof(buf), "%d°", ui_degrees(w->temp));
    set_text(s_wx_temp, buf);
    char high[16], low[16];
    ui_wx_temperature(high, sizeof(high), w->high);
    ui_wx_temperature(low, sizeof(low), w->low);
    snprintf(buf, sizeof(buf), "High %s   Low %s", high, low);
    set_text(s_wx_hi, buf);
    bool range = w->high > UI_WX_NONE / 2 || w->low > UI_WX_NONE / 2;
    ui_text_color(s_wx_hi, range ? s_tile[T_WEATHER].pal.fg2 : stale);
    set_text(s_wx_text, known ? ui_wx_text(kind) : UI_DASH);
    ui_text_color(s_wx_text, known ? s_tile[T_WEATHER].pal.fg : stale);
}

static void weather_place(void)
{
    ui_one_line(s_wx_text, content_w(T_WEATHER));
    ui_one_line(s_wx_hi, content_w(T_WEATHER));
}

// ---- music ----------------------------------------------------------------------------------
static void media_cb(lv_event_t *e)
{
    ui_actions_send(UI_ACT_MEDIA, (const char *)lv_event_get_user_data(e));
}

static void music_build(lv_obj_t *t, ui_pal_t p)
{
    s_art_ph = ui_rect(t, 0, 0, UI_THUMB, UI_THUMB, p.track, UI_R_THUMB);
    s_art_ph_icon = ui_label(s_art_ph, FT.icon, p.hi, LV_SYMBOL_AUDIO);
    lv_obj_center(s_art_ph_icon);
    s_art = lv_image_create(t);
    lv_obj_set_pos(s_art, 0, 0);
    lv_obj_set_size(s_art, UI_THUMB, UI_THUMB);
    lv_obj_set_style_radius(s_art, UI_R_THUMB, 0);
    lv_obj_set_style_clip_corner(s_art, true, 0);
    lv_obj_add_flag(s_art, LV_OBJ_FLAG_HIDDEN);

    s_mu_title = text(t, FT.heading, p.fg, "", UI_THUMB + 14, 6);
    s_mu_artist = text(t, FT.label, p.fg2, "", UI_THUMB + 14, 33);

    s_mu_bar = ui_bar(t, p.hi, p.track);
    lv_obj_set_height(s_mu_bar, 4);
    lv_obj_set_pos(s_mu_bar, 0, UI_THUMB + 14);
    lv_obj_set_style_anim_duration(s_mu_bar, 0, 0);

    s_mu_controls = ui_box(t);
    lv_obj_set_flex_flow(s_mu_controls, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(s_mu_controls, LV_FLEX_ALIGN_SPACE_BETWEEN, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_height(s_mu_controls, UI_TAP_L);
    lv_obj_align(s_mu_controls, LV_ALIGN_BOTTOM_MID, 0, 4);
    s_mu_prev = ui_icon_btn(s_mu_controls, LV_SYMBOL_PREV, UI_TAP, UI_BTN_SECONDARY, media_cb, "prev");
    s_mu_play = ui_icon_btn(s_mu_controls, LV_SYMBOL_PLAY, UI_TAP_L, UI_BTN_PRIMARY, media_cb, "play_pause");
    s_mu_next = ui_icon_btn(s_mu_controls, LV_SYMBOL_NEXT, UI_TAP, UI_BTN_SECONDARY, media_cb, "next");
    // The buttons sit on a tile that is itself a door: a near miss must not open Music.
    lv_obj_add_flag(s_mu_controls, LV_OBJ_FLAG_CLICKABLE);
}

// Colours that follow the music accent (the artwork's colour when there is one).
static void music_paint(void)
{
    uint32_t acc = ui_music_accent();
    ui_pal_t *p = &s_tile[T_MUSIC].pal;
    if (TK.fill_tiles) {
        // Aurora: the whole tile takes the colour; controls in white.
        p->bg = p->bg2 = acc;
        p->fg = 0xFFFFFF;
        p->fg2 = ui_mix(0xFFFFFF, acc, 74);
        p->track = ui_mix(0xFFFFFF, acc, 22);
        p->btn = ui_mix(0xFFFFFF, acc, 16);
        p->press = ui_mix(0x000000, acc, 16);
        ui_press_style(s_tile[T_MUSIC].obj, p->bg, p->press);
        ui_text_color(s_mu_title, p->fg);
        ui_text_color(s_mu_artist, p->fg2);
        ui_bg(s_art_ph, p->track);
        ui_text_color(s_art_ph_icon, p->fg);
        lv_obj_set_style_bg_color(s_mu_bar, UI_HEX(p->track), LV_PART_MAIN);
        lv_obj_set_style_bg_color(s_mu_bar, UI_HEX(p->fg), LV_PART_INDICATOR);
        ui_btn_colors(s_mu_prev, p->btn, p->fg, p->press);
        ui_btn_colors(s_mu_next, p->btn, p->fg, p->press);
        ui_btn_colors(s_mu_play, 0xFFFFFF, acc, ui_mix(acc, 0xFFFFFF, 20));
    } else {
        ui_text_color(s_art_ph_icon, acc);
        lv_obj_set_style_bg_color(s_mu_bar, UI_HEX(acc), LV_PART_INDICATOR);
        ui_btn_colors(s_mu_play, acc, ui_ink_on(acc), ui_mix(TK.dark ? 0xFFFFFF : 0x000000, acc, 25));
    }
    ui_text_color(s_mu_title, g_ui.media.has_track ? p->fg : p->fg2);
}

static void music_place(void)
{
    int w = content_w(T_MUSIC);
    lv_obj_set_width(s_mu_bar, w);
    lv_obj_set_width(s_mu_controls, w > 300 ? 300 : w);
}

static void music_refresh(void)
{
    const bool track = g_ui.media.has_track;
    set_text(s_mu_title, track ? g_ui.media.title : "Nothing playing");
    set_text(s_mu_artist, track ? g_ui.media.artist : "Play something on your computer");
    ui_text_color(s_mu_title, track ? s_tile[T_MUSIC].pal.fg : s_tile[T_MUSIC].pal.fg2);
    // Idle: a smaller placeholder, so "Nothing playing" and a hint fit beside it.
    int ph = track ? UI_THUMB : 56, tx = ph + 14, tw = content_w(T_MUSIC) - tx;
    lv_obj_set_size(s_art_ph, ph, ph);
    lv_obj_set_pos(s_art_ph, 0, track ? 0 : 6);
    lv_obj_set_pos(s_mu_title, tx, 6);
    ui_one_line(s_mu_title, tw);
    lv_obj_set_pos(s_mu_artist, tx, track ? 33 : 34);
    lv_obj_set_style_text_font(s_mu_artist, track ? FT.label : FT.caption, 0);
    lv_obj_set_width(s_mu_artist, tw);
    lv_label_set_long_mode(s_mu_artist, track ? LV_LABEL_LONG_DOT : LV_LABEL_LONG_WRAP);
    lv_obj_set_height(s_mu_artist, track ? lv_font_get_line_height(FT.label) : 2 * lv_font_get_line_height(FT.caption));
    ui_text_color(s_mu_artist, track ? s_tile[T_MUSIC].pal.fg2 : (TK.fill_tiles ? s_tile[T_MUSIC].pal.fg2 : TK.text3));
    bool art = track && g_art.thumb.data;
    if (art) lv_image_set_src(s_art, &g_art.thumb);
    ui_show(s_art, art);
    ui_show(s_art_ph, !art);
    bool progress = track && g_ui.media.dur_s > 0;
    ui_show(s_mu_bar, progress);
    if (progress) lv_bar_set_value(s_mu_bar, (int)(100LL * g_ui.media.pos_s / g_ui.media.dur_s), LV_ANIM_OFF);
    lv_label_set_text(ui_btn_label(s_mu_play), g_ui.media.playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
    // Nothing to skip without a track; play stays, to resume the last player.
    ui_enable(s_mu_prev, track);
    ui_enable(s_mu_next, track);
}

// ---- connect --------------------------------------------------------------------------------
static void connect_build(lv_obj_t *t, ui_pal_t p)
{
    uint32_t warn = TK.warn;
    s_cn_icon = ui_rect(t, 0, 0, 52, 52, TK.fill_tiles ? p.track : ui_mix(warn, p.bg, 16), UI_R_FULL);
    lv_obj_center(ui_label(s_cn_icon, FT.icon, warn, LV_SYMBOL_WIFI));
    s_cn_title = text(t, FT.heading, p.fg, "", 68, 2);
    s_cn_hint = text(t, FT.label, p.fg2, "", 68, 32);
    // Works without the computer: say what the address is for.
#ifdef CONFIG_BUREAU_SHOPPING
    s_cn_host = ui_label(t, FT.caption, p.fg2,
                         "Shopping list from your phone: http://" CONFIG_BUREAU_HOSTNAME ".local");
#else
    s_cn_host = ui_label(t, FT.caption, p.fg2, "Board address: " CONFIG_BUREAU_HOSTNAME ".local");
#endif
    lv_obj_align(s_cn_host, LV_ALIGN_BOTTOM_LEFT, 68, 2);
}

// Below this the board's own Wi-Fi is the likely reason the computer keeps dropping
// (large messages stall; seen at -72 dBm). Same line as the companion's smaller album art.
#define WEAK_RSSI_DBM -67

static void connect_hint(void)
{
    if (!g_ui.ever_online) return;
    int rssi = net_rssi();  // 0: not connected
    if (rssi != 0 && rssi < WEAK_RSSI_DBM) {
        char buf[112];
        snprintf(buf, sizeof(buf), "Weak Wi-Fi here (%d dBm): the connection may drop. "
                                   "Move the board closer to the router.", rssi);
        set_text(s_cn_hint, buf);
    } else {
        set_text(s_cn_hint, "Its stats, music and lights come back when the Bureau app reconnects.");
    }
}

static void connect_refresh(void)
{
    if (g_ui.ever_online) {
        set_text(s_cn_title, "Computer away");
        connect_hint();
    } else {
        set_text(s_cn_title, "Connect your computer");
        set_text(s_cn_hint, "Start the Bureau app on your computer to see its stats, music and shortcuts.");
    }
    ui_pulse(s_cn_icon, s_tile[T_CONNECT].on && s_shown, UI_DUR_PULSE);
}

static void connect_place(void)
{
    int w = content_w(T_CONNECT) - 68;
    ui_one_line(s_cn_title, w);
    lv_obj_set_width(s_cn_hint, w);
    lv_obj_set_height(s_cn_hint, 3 * lv_font_get_line_height(FT.label));
    lv_label_set_long_mode(s_cn_hint, LV_LABEL_LONG_DOT);
}

// ---- system ---------------------------------------------------------------------------------
#define RING     92  // largest; a narrow tile gets smaller rings so the legend keeps its room
#define RING_W   9
#define RING_GAP 3
#define SYS_LEGEND_GAP 10
static int s_sys_group_w = RING + SYS_LEGEND_GAP + 52;

static void system_build(lv_obj_t *t, ui_pal_t p)
{
    s_sys_group = ui_box(t);
    lv_obj_set_size(s_sys_group, s_sys_group_w, 3 * 44);
    for (int i = 0; i < 3; i++) {
        s_ring[i] = ui_arc(s_sys_group, RING, RING_W, 270, 360, TK.metric[i], p.track);
        s_ring_val[i] = text(s_sys_group, FT.heading, TK.text3, UI_DASH, RING + 10, 0);
        s_ring_name[i] = text(s_sys_group, FT.caption, p.fg2, "", RING + 10, 0);
    }
    s_spark = ui_sparkline(t, 100, 60, UI_CHART_POINTS, TK.metric[0]);
    s_spark_ser = lv_chart_get_series_next(s_spark, NULL);
    lv_obj_add_flag(s_spark, LV_OBJ_FLAG_HIDDEN);
    s_spark_cap = ui_label(t, FT.caption, p.fg2, "CPU · 1 min");
    lv_obj_add_flag(s_spark_cap, LV_OBJ_FLAG_HIDDEN);
}

// Sizes the rings to what the legend leaves ("Disque" and "100%" must not touch the edge).
static void system_rings_fit(int w)
{
    int legend = lv_text_get_width("100%", 4, FT.heading, 0);
    const char *names[2] = {"CPU", "Disk"};
    for (int i = 0; i < 2; i++) {
        int nw = lv_text_get_width(names[i], strlen(names[i]), FT.caption, 0);
        if (nw > legend) legend = nw;
    }
    int ring = w - SYS_LEGEND_GAP - legend - 4;
    if (ring > RING) ring = RING;
    if (ring < 64) ring = 64;
    s_sys_group_w = ring + SYS_LEGEND_GAP + legend + 4;
    int step = (ring / 2 - RING_W - 6) / 2;  // three rings fill the radius, a hole stays in the middle
    if (step > RING_W + RING_GAP) step = RING_W + RING_GAP;
    lv_obj_set_width(s_sys_group, s_sys_group_w);
    for (int i = 0; i < 3; i++) {
        int sz = ring - i * 2 * step;
        lv_obj_set_size(s_ring[i], sz, sz);
        lv_obj_set_style_arc_width(s_ring[i], step - RING_GAP, LV_PART_MAIN);
        lv_obj_set_style_arc_width(s_ring[i], step - RING_GAP, LV_PART_INDICATOR);
        lv_obj_set_pos(s_ring[i], (ring - sz) / 2, (3 * 44 - ring) / 2 + (ring - sz) / 2);
        lv_obj_set_x(s_ring_val[i], ring + SYS_LEGEND_GAP);
        lv_obj_set_x(s_ring_name[i], ring + SYS_LEGEND_GAP);
    }
}

// Which metrics the tile shows: CPU, RAM, then GPU, or the disk when there is no GPU.
static int system_slots(int which[3], float pct[3], const char *name[3])
{
    const ui_stats_t *s = &g_ui.stats;
    int n = 0;
    bool have = g_ui.have_stats;
    if (g_ui.caps & CAP_STATS_CPU) { which[n] = 0; pct[n] = have ? s->cpu_load : -1; name[n++] = "CPU"; }
    if (g_ui.caps & CAP_STATS_RAM) { which[n] = 1; pct[n] = have ? s->ram_pct : -1; name[n++] = "RAM"; }
    if (g_ui.caps & CAP_STATS_GPU) {
        which[n] = 2; pct[n] = have ? s->gpu_load : -1; name[n++] = "GPU";
    } else if (g_ui.caps & CAP_STATS_DISK) {
        which[n] = 2;
        pct[n] = have ? ui_disk_pct(s) : -1;
        name[n++] = "Disk";
    }
    return n;
}

static void system_refresh(void)
{
    int which[3];
    float pct[3];
    const char *name[3];
    int n = system_slots(which, pct, name);
    int step = 44, top = (3 * 44 - n * step) / 2;
    for (int i = 0; i < 3; i++) {
        bool on = i < n;
        ui_show(s_ring[i], on);
        ui_show(s_ring_val[i], on);
        ui_show(s_ring_name[i], on);
        if (!on) continue;
        uint32_t c = ui_load_color(pct[i], TK.metric[which[i]]);
        lv_obj_set_style_arc_color(s_ring[i], UI_HEX(c), LV_PART_INDICATOR);
        ui_arc_set(s_ring[i], pct[i] < 0 ? 0 : (int)(pct[i] + 0.5f));
        char buf[16];
        if (pct[i] >= 0) snprintf(buf, sizeof(buf), "%d%%", (int)(pct[i] + 0.5f) > 100 ? 100 : (int)(pct[i] + 0.5f));
        ui_value_text(s_ring_val[i], pct[i] >= 0 ? buf : NULL, c);
        set_text(s_ring_name[i], name[i]);
        lv_obj_set_y(s_ring_val[i], top + i * step);
        lv_obj_set_y(s_ring_name[i], top + i * step + 23);
    }
    // Wide tile: the last minute of CPU load beside the rings.
    if (!lv_obj_has_flag(s_spark, LV_OBJ_FLAG_HIDDEN)) {
        ui_chart_history(s_spark, s_spark_ser, g_ui.hist[0]);
        float cpu = g_ui.have_stats ? g_ui.stats.cpu_load : -1;
        lv_chart_set_series_color(s_spark, s_spark_ser, UI_HEX(ui_load_color(cpu, TK.metric[0])));
        lv_chart_refresh(s_spark);
    }
}

static void system_place(void)
{
    int w = content_w(T_SYSTEM), h = content_h(T_SYSTEM);
    bool wide = w >= 290;
    ui_show(s_spark, wide);
    ui_show(s_spark_cap, wide);
    system_rings_fit(w);
    lv_obj_set_pos(s_sys_group, wide ? 0 : (w - s_sys_group_w) / 2, (h - 3 * 44) / 2);
    if (wide) {
        int x = s_sys_group_w + 32;
        lv_obj_set_pos(s_spark_cap, x, 0);
        ui_one_line(s_spark_cap, w - x);
        lv_obj_set_size(s_spark, w - x, h - 36);
        lv_obj_set_pos(s_spark, x, 32);
    }
}

// ---- claude ---------------------------------------------------------------------------------
// Only on the board while a session waits on the user: what it waits for, in which project.
static void claude_build(lv_obj_t *t, ui_pal_t p)
{
    s_cl_icon = ui_icon(t, UI_GLYPH_AGENT, 22, p.hi);
    lv_obj_set_pos(s_cl_icon, 0, -2);
    s_cl_caption = text(t, FT.caption, p.hi, "Agent", 30, 0);
    s_cl_dot = ui_dot(t, 10, TK.warn);
    lv_obj_align(s_cl_dot, LV_ALIGN_TOP_RIGHT, 0, 3);
    s_cl_state = text(t, FT.heading, p.fg, "", 0, 32);
    s_cl_project = ui_label(t, FT.title, p.fg, "");
    lv_obj_align(s_cl_project, LV_ALIGN_BOTTOM_LEFT, 0, -24);
    s_cl_detail = ui_label(t, FT.caption, p.fg2, "");
    lv_obj_align(s_cl_detail, LV_ALIGN_BOTTOM_LEFT, 0, 2);
}

static void claude_place(void)
{
    int w = content_w(T_CLAUDE);
    ui_one_line(s_cl_caption, w - 30 - 16);
    ui_one_line(s_cl_state, w);
    ui_one_line(s_cl_project, w);
    ui_one_line(s_cl_detail, w);
    lv_obj_align(s_cl_project, LV_ALIGN_BOTTOM_LEFT, 0, -24);
    lv_obj_align(s_cl_detail, LV_ALIGN_BOTTOM_LEFT, 0, 2);
}

static void claude_refresh(void)
{
    int i = ui_claude_waiting(true);
    if (i < 0 || !s_tile[T_CLAUDE].on) {
        ui_pulse(s_cl_dot, false, UI_DUR_PULSE);
        return;
    }
    ui_pal_t p = s_tile[T_CLAUDE].pal;
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    bool perm = ui_claude_blocked(s->state);
    // Aurora's tile is the identity colour already: the words stay white, the dot says it.
    uint32_t c = TK.fill_tiles ? p.fg : perm ? TK.warn : TK.id[UI_ID_CLAUDE];
    set_text(s_cl_caption, s->agent[0] ? s->agent : "Agent");  // which AI tool is waiting
    set_text(s_cl_state, s->state == UI_CLAUDE_QUESTION ? "Question"
                         : perm                         ? "Approve?"
                                                        : "Your turn");
    ui_text_color(s_cl_state, c);
    ui_bg(s_cl_dot, TK.fill_tiles ? (perm ? TK.warn : p.fg) : c);
    if (TK.fill_tiles) {
        lv_obj_set_style_border_width(s_cl_dot, perm ? 2 : 0, 0);
        lv_obj_set_style_border_color(s_cl_dot, UI_HEX(p.fg), 0);
    }
    if (s->project[0]) ui_value_text(s_cl_project, s->project, p.fg);
    else ui_value_text(s_cl_project, NULL, p.fg);
    char d[24], buf[64];
    int age = ui_claude_age(s->age_s);
    d[0] = 0;
    if (age >= 0) ui_duration_text(d, sizeof(d), age, true);
    if (perm && s->detail[0] && d[0]) snprintf(buf, sizeof(buf), "%s · %s", s->detail, d);
    else if (perm && s->detail[0]) snprintf(buf, sizeof(buf), "%s", s->detail);
    else if (d[0]) snprintf(buf, sizeof(buf), "for %s", d);
    else buf[0] = 0;
    set_text(s_cl_detail, buf);
    ui_pulse(s_cl_dot, perm && s_shown && !ui_dnd_active(), UI_DUR_PULSE);
}

// ---- agenda ---------------------------------------------------------------------------------
static void agenda_build(lv_obj_t *t, ui_pal_t p)
{
    s_ag_caption = text(t, FT.caption, p.hi, "", 0, 0);
    ui_metric_make(&s_ag_num, t, FT.hero, FT.label, p.fg);
    ui_metric_pos(&s_ag_num, -2, 16);
    s_ag_title = ui_label(t, FT.label, p.fg, "");
    lv_label_set_long_mode(s_ag_title, LV_LABEL_LONG_DOT);
}

static void agenda_refresh(void)
{
    ui_pal_t p = s_tile[T_AGENDA].pal;
    int w = content_w(T_AGENDA);
    int down = 0, first_down = -1, up = 0, failed = 0;
    for (int i = 0; i < g_ui.n_sites; i++) {
        if (g_ui.sites[i].state == UI_SITE_DOWN && down++ == 0) first_down = i;
        up += g_ui.sites[i].state == UI_SITE_UP;
        failed += g_ui.sites[i].state == UI_SITE_ERROR;
    }
    char buf[64];
    if (g_ui.n_countdowns > 0) {
        const ui_countdown_t *e = ui_countdown_next();
        int days = e->days;
        set_text(s_ag_title, e->title);
        if (days == 0) {
            // Today: the word is the hero, in the largest size that fits.
            set_text(s_ag_caption, "Up next");
            ui_text_color(s_ag_caption, p.hi);
            ui_show(s_ag_num.value, true);
            const char *word = "Today";
            static const lv_font_t *fonts[3];
            fonts[0] = FT.hero;
            fonts[1] = FT.metric;
            fonts[2] = FT.title;
            const lv_font_t *f = ui_fit_font(word, fonts, 3, w + 4);
            lv_obj_set_style_text_font(s_ag_num.value, f, 0);
            ui_metric_pos(&s_ag_num, f == FT.hero ? -2 : 0, f == FT.hero ? 16 : f == FT.metric ? 26 : 32);
            ui_metric_set(&s_ag_num, word, NULL);
            ui_metric_color(&s_ag_num, TK.fill_tiles ? p.fg : TK.hot);
            lv_obj_set_style_text_font(s_ag_title, FT.label, 0);
            lv_obj_set_size(s_ag_title, w, 2 * lv_font_get_line_height(FT.label));
            lv_obj_align(s_ag_title, LV_ALIGN_BOTTOM_LEFT, 0, 2);
        } else {
            set_text(s_ag_caption, "Up next");
            ui_text_color(s_ag_caption, p.hi);
            ui_show(s_ag_num.value, true);
            lv_obj_set_style_text_font(s_ag_num.value, FT.hero, 0);
            ui_metric_pos(&s_ag_num, -2, 16);
            if (days < 0) {  // unknown: a dash, no unit
                ui_metric_set(&s_ag_num, NULL, NULL);
                if (TK.fill_tiles) ui_text_color(s_ag_num.value, p.fg2);  // text3 is lost on a filled tile
            } else {
                snprintf(buf, sizeof(buf), "%d", days);
                ui_metric_set(&s_ag_num, buf, days == 1 ? "day" : "days");
                ui_metric_color(&s_ag_num, days <= 3 && !TK.fill_tiles ? TK.id[UI_ID_AGENDA] : p.fg);
            }
            lv_obj_set_style_text_font(s_ag_title, FT.label, 0);
            lv_obj_set_size(s_ag_title, w, 2 * lv_font_get_line_height(FT.label));
            lv_obj_align(s_ag_title, LV_ALIGN_BOTTOM_LEFT, 0, 2);
        }
    } else {
        // Only websites: how many answer.
        set_text(s_ag_caption, "Websites");
        ui_text_color(s_ag_caption, p.hi);
        ui_show(s_ag_num.value, true);
        lv_obj_set_style_text_font(s_ag_num.value, FT.hero, 0);
        ui_metric_pos(&s_ag_num, -2, 16);
        if (!down && !up) {  // no check worked: nobody knows, which is not "0 up"
            ui_metric_set(&s_ag_num, NULL, NULL);
            if (TK.fill_tiles) ui_text_color(s_ag_num.value, p.fg2);  // text3 is lost on a filled tile
        } else {
            snprintf(buf, sizeof(buf), "%d", down ? down : up);
            ui_metric_set(&s_ag_num, buf, down ? "down" : "up");
            ui_metric_color(&s_ag_num, down ? (TK.fill_tiles ? p.fg : TK.hot) : p.fg);
        }
        // A failed check is not "down" and not "answering" either.
        char sub[48];
        if (down) snprintf(sub, sizeof(sub), "%s", g_ui.sites[first_down].name);
        else if (failed) snprintf(sub, sizeof(sub), "%d not checked", failed);
        else snprintf(sub, sizeof(sub), "%s", "All answering");
        set_text(s_ag_title, sub);
        lv_obj_set_style_text_font(s_ag_title, FT.label, 0);
        lv_obj_set_size(s_ag_title, w, 2 * lv_font_get_line_height(FT.label));
        lv_obj_align(s_ag_title, LV_ALIGN_BOTTOM_LEFT, 0, 2);
    }
}

// ---- transit --------------------------------------------------------------------------------
// A little bus, from rectangles: 24 x 22.
static lv_obj_t *bus_glyph(lv_obj_t *parent, uint32_t c, uint32_t hole)
{
    lv_obj_t *g = ui_box(parent);
    lv_obj_set_size(g, 24, 24);
    ui_rect(g, 0, 0, 24, 19, c, 5);
    ui_rect(g, 4, 4, 16, 6, hole, 2);
    ui_rect(g, 3, 17, 6, 6, c, 3);
    ui_rect(g, 15, 17, 6, 6, c, 3);
    return g;
}

static void transit_build(lv_obj_t *t, ui_pal_t p)
{
    s_tr_glyph = bus_glyph(t, p.hi, p.bg);
    lv_obj_set_pos(s_tr_glyph, 0, 1);
    s_tr_chip = ui_rect(t, 32, -1, 44, 26, TK.fill_tiles ? p.fg : ui_mix(p.hi, p.bg, 20), 8);
    lv_obj_set_width(s_tr_chip, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(s_tr_chip, UI_SP_S, 0);
    s_tr_route = ui_label(s_tr_chip, FT.caption, TK.fill_tiles ? p.bg : p.hi, "");
    lv_obj_center(s_tr_route);
    ui_metric_make(&s_tr_min, t, FT.hero, FT.label, p.fg);
    ui_metric_pos(&s_tr_min, -2, 16);
    s_tr_dest = ui_label(t, FT.label, p.fg, "");
    lv_obj_align(s_tr_dest, LV_ALIGN_BOTTOM_LEFT, 0, -20);
    s_tr_then = ui_label(t, FT.caption, p.fg2, "");
    lv_obj_align(s_tr_then, LV_ALIGN_BOTTOM_LEFT, 0, 2);
}

static void transit_refresh(void)
{
    const ui_transit_dep_t *d = ui_transit_next(&g_ui);
    if (!d) return;
    ui_transit_bus_t b;
    int age = ui_transit_age_s(&g_ui, ui_model_now());
    ui_transit_bus(d, age, 2, &b);
    s_tr_old = b.stale ? age / 60 : 0;
    set_text(s_tr_route, d->route);
    lv_obj_set_style_text_font(s_tr_min.value, b.unit ? FT.hero : FT.metric, 0);  // "Now" is a word
    ui_metric_pos(&s_tr_min, b.unit ? -2 : 0, b.unit ? 16 : 28);
    ui_metric_set(&s_tr_min, b.min, b.unit ? "min" : NULL);
    // Out-of-date minutes go grey and the line under them says how old they are.
    ui_pal_t *p = &s_tile[T_TRANSIT].pal;
    ui_metric_color(&s_tr_min, b.stale                                         ? (TK.fill_tiles ? p->fg2 : TK.text3)
                               : b.tone == UI_BUS_TONE_NOW && !TK.fill_tiles ? TK.ok
                                                                             : p->fg);
    ui_text_color(s_tr_then, b.stale && !TK.fill_tiles ? TK.warn : p->fg2);
    set_text(s_tr_dest, d->label);
    set_text(s_tr_then, b.stale ? b.old : b.then);
}

// Nothing is sent when times grow old, so the second's tick looks.
static void transit_tick(void)
{
    int age = ui_transit_age_s(&g_ui, ui_model_now());
    if ((age >= UI_TRANSIT_STALE_S ? age / 60 : 0) != s_tr_old) transit_refresh();
}

static void transit_place(void)
{
    ui_one_line(s_tr_dest, content_w(T_TRANSIT));
    ui_one_line(s_tr_then, content_w(T_TRANSIT));
    lv_obj_align(s_tr_dest, LV_ALIGN_BOTTOM_LEFT, 0, -20);
    lv_obj_align(s_tr_then, LV_ALIGN_BOTTOM_LEFT, 0, 2);
}

// ---- lights ---------------------------------------------------------------------------------
#define LI_PAD PAD_ROW2

static void lights_refresh(void);

// The chip acts on the light it showed when the finger went down, whatever the list does before it lifts.
static void chip_down_cb(lv_event_t *e)
{
    ui_taps_hold((int)(intptr_t)lv_event_get_user_data(e));
}

static void chip_cb(lv_event_t *e)
{
    int i = ui_taps_held((int)(intptr_t)lv_event_get_user_data(e));
    if (i < 0 || i >= g_ui.n_lights) return;
    ui_light_t *l = &g_ui.lights[i];
    if (l->scene) {
        if (ui_tap(i)->state == TAP_SENT) return;  // just sent: a double tap runs it once
        ui_lights_ask(i, TAP_RUN, -1);  // through the ledger, so the Lights page says "Sent" too
        ui_toast(l->name, TK.id[UI_ID_LIGHTS]);
        return;
    }
    ui_light_tap_t tap = ui_light_tap(l);
    if (tap.what == UI_LIGHT_TAP_EXPLAIN) {  // being looked for / not responding: say so, send nothing
        ui_lights_explain(l);
        return;
    }
    // State unknown with On / Off on the Lights page (an Apple switch): a toggle here would be a
    // guess, so open the page where the choice is explicit.
    if (tap.what == UI_LIGHT_TAP_CHOOSE) {
        ui_nav_show(UI_TAB_LIGHTS);
        return;
    }
    // The chip keeps showing the reported state and pulses until the companion confirms the
    // change (the Lights page times the request out); it never claims the light switched.
    // A second tap while that is pending would send another toggle and undo the first.
    if (ui_taps_pending(i)) return;
    ui_lights_ask(i, TAP_TOGGLE, l->on == 1 ? 0 : 1);  // sends, starts the clock, tells the pages
}

static void lights_build(lv_obj_t *t, ui_pal_t p)
{
    s_li_caption = text(t, FT.caption, p.hi, "", 4, 2);
    for (int i = 0; i < HOME_LIGHTS; i++) {
        lv_obj_t *c = ui_box(t);
        lv_obj_set_style_radius(c, UI_R_CHIP, 0);
        lv_obj_add_flag(c, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(c, chip_down_cb, LV_EVENT_PRESSED, (void *)(intptr_t)i);
        lv_obj_add_event_cb(c, chip_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        s_li_chip[i] = c;
        s_li_name[i] = ui_label(c, FT.label, p.fg, "");
        lv_obj_set_style_text_align(s_li_name[i], LV_TEXT_ALIGN_CENTER, 0);
        s_li_mark[i] = ui_dot(c, 8, TK.warn);
        ui_show(s_li_mark[i], false);
    }
}

static void lights_place(void)
{
    int w = s_tile[T_LIGHTS].w - 2 * LI_PAD, h = s_tile[T_LIGHTS].h - 2 * LI_PAD;
    int top = 30, g = 6, cw = (w - g) / 2, ch = (h - top - g) / 2;
    for (int i = 0; i < HOME_LIGHTS; i++) {
        lv_obj_set_size(s_li_chip[i], cw, ch);
        lv_obj_set_pos(s_li_chip[i], (i % 2) * (cw + g), top + (i / 2) * (ch + g));
        ui_one_line(s_li_name[i], cw - 8);
        lv_obj_center(s_li_name[i]);
        lv_obj_align(s_li_mark[i], LV_ALIGN_TOP_RIGHT, -6, 6);
    }
}

static void lights_refresh(void)
{
    ui_pal_t p = s_tile[T_LIGHTS].pal;
    char buf[48];
    snprintf(buf, sizeof(buf), "%s · %d %s", "Lights", ui_lights_tally(g_ui.lights, g_ui.n_lights).on, "on");
    set_text(s_li_caption, buf);
    uint32_t ident = TK.id[UI_ID_LIGHTS];
    for (int i = 0; i < HOME_LIGHTS; i++) {
        bool shown = i < g_ui.n_lights;
        ui_show(s_li_chip[i], shown);
        if (!shown) continue;
        const ui_light_t *l = &g_ui.lights[i];
        ui_light_view_t v;  // the chip paints the light view: lit, unknown (fainter), not responding
        ui_light_view(l, ui_tap(i), g_ui.online, &v);
        bool lit = v.lit;
        uint32_t bg, fg;
        if (TK.fill_tiles) {
            bg = lit ? 0xFFFFFF : p.btn;
            fg = lit ? 0x17162A : p.fg2;
        } else if (TK.dark) {
            bg = lit ? ui_mix(ident, TK.surface, 22) : TK.surface2;
            fg = lit ? ident : v.unknown ? TK.text3 : TK.text2;
        } else {
            bg = lit ? ui_mix(ident, 0xFFFFFF, 18) : TK.surface2;
            fg = lit ? ui_mix(ident, 0x000000, 80) : v.unknown ? TK.text3 : TK.text2;
        }
        ui_press_style(s_li_chip[i], bg, TK.fill_tiles ? ui_mix(0x000000, bg, 12) : TK.press);
        ui_text_color(s_li_name[i], fg);
        set_text(s_li_name[i], l->name);
        ui_show(s_li_mark[i], v.mark);
        // Tapped but not confirmed yet: the chip breathes (or stays dimmed without animations).
        ui_pending(s_li_chip[i], v.pending);
    }
}

// ---- shopping -------------------------------------------------------------------------------
static void shopping_build(lv_obj_t *t, ui_pal_t p)
{
    s_sh_caption = text(t, FT.caption, p.hi, "", 0, 0);
    for (int i = 0; i < HOME_SHOP; i++) {
        lv_obj_t *row = ui_box(t);
        lv_obj_set_height(row, 26);
        lv_obj_t *c = ui_dot(row, 14, p.bg);
        lv_obj_set_style_border_width(c, 2, 0);
        lv_obj_set_style_border_color(c, UI_HEX(TK.fill_tiles ? p.fg2 : p.hi), 0);
        lv_obj_align(c, LV_ALIGN_LEFT_MID, 0, 0);
        lv_obj_t *l = ui_label(row, FT.label, p.fg, "");
        lv_obj_align(l, LV_ALIGN_LEFT_MID, 24, 0);
        s_sh_row[i] = row;
    }
    s_sh_more = ui_label(t, FT.caption, p.fg2, "");
    s_sh_empty = ui_label(t, FT.label, p.fg2, "");
    lv_obj_set_pos(s_sh_empty, 0, 30);
}

static int s_sh_cols, s_sh_per_col;

// Three rows a column; a wide tile gets two columns.
static void shopping_place(void)
{
    int w = content_w(T_SHOPPING);
    s_sh_cols = w >= 330 ? 2 : 1;
    s_sh_per_col = (content_h(T_SHOPPING) - 30) / 30;
    if (s_sh_per_col * s_sh_cols > HOME_SHOP) s_sh_per_col = HOME_SHOP / s_sh_cols;
    int cw = (w - (s_sh_cols - 1) * 16) / s_sh_cols;
    for (int i = 0; i < HOME_SHOP; i++) {
        lv_obj_set_width(s_sh_row[i], cw);
        lv_obj_set_pos(s_sh_row[i], (i / s_sh_per_col) * (cw + 16), 30 + (i % s_sh_per_col) * 30);
        ui_one_line(lv_obj_get_child(s_sh_row[i], 1), cw - 24);
    }
    lv_obj_set_width(s_sh_empty, w);
}

static void shopping_refresh(void)
{
    int total = shopping_count(), left = 0;
    for (int i = 0; i < total; i++) left += !shopping_item(i)->done;
    char buf[48];
    if (left) snprintf(buf, sizeof(buf), "%s · %d %s", "Shopping", left, "left");
    else snprintf(buf, sizeof(buf), "%s", "Shopping");
    set_text(s_sh_caption, buf);
    int rows = s_sh_cols * s_sh_per_col;
    int shown = 0;
    for (int i = 0; i < total && shown < rows; i++) {
        const shop_item_t *it = shopping_item(i);
        if (it->done) continue;
        set_text(lv_obj_get_child(s_sh_row[shown], 1), it->text);
        shown++;
    }
    // With more to buy than fits, the last row says how many more.
    bool more = left > shown;
    if (more && shown == rows) shown--;
    for (int i = 0; i < HOME_SHOP; i++) ui_show(s_sh_row[i], i < shown);
    ui_show(s_sh_more, more);
    if (more) {
        snprintf(buf, sizeof(buf), "+ %d more", left - shown);
        set_text(s_sh_more, buf);
        lv_obj_align_to(s_sh_more, s_sh_row[shown], LV_ALIGN_TOP_LEFT, 24, 3);
    }
    ui_show(s_sh_empty, left == 0);
    set_text(s_sh_empty, total ? "All done. Add more from your phone."
                               : "Your list is empty. Add items from your phone.");
}

// ---- status under the board -----------------------------------------------------------------
static int s_status_tab = -1;

static void status_cb(lv_event_t *e)
{
    (void)e;
    if (s_status_tab >= 0) ui_nav_show(s_status_tab);
}

// One line left of the dock: the connection, or the one thing that needs
// attention (a website down, CI failing, a metro disruption), which opens its
// page when tapped.
static void status_build(lv_obj_t *page)
{
    int cy = UI_HOME_DOCK_Y + UI_HOME_DOCK_H / 2;
    s_status = ui_box(page);
    lv_obj_set_pos(s_status, UI_MARGIN - 6, cy - UI_TAP / 2);
    lv_obj_set_size(s_status, 216, UI_TAP);
    lv_obj_set_style_radius(s_status, UI_R_FULL, 0);
    lv_obj_add_event_cb(s_status, status_cb, LV_EVENT_CLICKED, NULL);
    s_status_dot = ui_dot(s_status, 10, TK.ok);
    lv_obj_align(s_status_dot, LV_ALIGN_LEFT_MID, 12, 0);
    s_status_moon = ui_icon(s_status, UI_GLYPH_MOON, 20, TK.text2);
    lv_obj_align(s_status_moon, LV_ALIGN_LEFT_MID, 5, 0);
    lv_obj_add_flag(s_status_moon, LV_OBJ_FLAG_HIDDEN);
    s_status_text = ui_label(s_status, FT.label, TK.text2, "");
    ui_one_line(s_status_text, 216 - 30 - 8);
    lv_obj_align(s_status_text, LV_ALIGN_LEFT_MID, 30, 0);
}

static void status_refresh(void)
{
    bool on = g_ui.online;
    const char *msg = ui_attention_text(&s_status_tab);
    bool alert = msg != NULL;
    if (!alert) s_status_tab = -1;
    // Do not disturb: one quiet line instead (the dots and pages still show what is wrong).
    bool dnd = ui_dnd_active();
    ui_show(s_status_moon, dnd);
    ui_show(s_status_dot, !dnd);
    if (dnd) {
        s_status_tab = -1;
        char focus[40];
        ui_focus_text(focus, sizeof(focus), true);
        set_text(s_status_text, focus[0] ? focus : "Do not disturb");
        ui_text_color(s_status_text, TK.text2);
        lv_obj_set_height(s_status_text, lv_font_get_line_height(FT.label));
        lv_obj_align(s_status_text, LV_ALIGN_LEFT_MID, 30, 0);
        ui_pulse(s_status_dot, false, UI_DUR_PULSE);
        lv_obj_remove_flag(s_status, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_style_bg_opa(s_status, LV_OPA_TRANSP, 0);
        return;
    }
    // Claude waiting on you is amber (nothing is broken); failures are red.
    uint32_t ac = s_status_tab == UI_TAB_CLAUDE ? (ui_claude_waiting(false) >= 0 ? TK.warn : TK.id[UI_ID_CLAUDE]) : TK.hot;
    ui_bg(s_status_dot, alert ? ac : on ? TK.ok : TK.warn);
    // Short (one line beside the dock); the Home card says the rest. Like that card, "offline"
    // only once a computer has been here since boot.
    const char *line = alert ? msg
                       : on  ? "Connected"
                       : g_ui.ever_online ? "Offline"
                                          : "Not connected";
    set_text(s_status_text, line);
    ui_text_color(s_status_text, alert ? ac : TK.text2);
    // A long alert ("bureau attend votre accord") takes two lines rather than losing its end.
    int lh = lv_font_get_line_height(FT.label);
    bool two = lv_text_get_width(line, strlen(line), FT.label, 0) > lv_obj_get_width(s_status_text);
    lv_obj_set_height(s_status_text, two ? 2 * lh : lh);
    lv_obj_align(s_status_text, LV_ALIGN_LEFT_MID, 30, 0);
    ui_pulse(s_status_dot, (alert || !on) && s_shown, UI_DUR_PULSE);
    if (alert) {
        lv_obj_add_flag(s_status, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(s_status, TK.bg, TK.surface);
    } else {
        lv_obj_remove_flag(s_status, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_style_bg_opa(s_status, LV_OPA_TRANSP, 0);
    }
}

// ---- do not disturb, right of the dock -------------------------------------------------------
// A moon button: tap to turn do not disturb on or off. Lit (accent) while it is on.
static void dnd_cb(lv_event_t *e)
{
    (void)e;
    if (ui_focus_active()) focus_open();  // the session holds do not disturb: offer to end it
    else ui_dnd_toggle();
}

static void dnd_build(lv_obj_t *page)
{
    s_dnd = ui_box(page);
    lv_obj_set_size(s_dnd, UI_TAP, UI_TAP);
    lv_obj_set_pos(s_dnd, UI_SCREEN_W - UI_MARGIN - UI_TAP, UI_HOME_DOCK_Y + (UI_HOME_DOCK_H - UI_TAP) / 2);
    lv_obj_set_style_radius(s_dnd, UI_R_FULL, 0);
    lv_obj_add_flag(s_dnd, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_ext_click_area(s_dnd, UI_SP_S);
    lv_obj_add_event_cb(s_dnd, dnd_cb, LV_EVENT_CLICKED, NULL);
    s_dnd_icon = ui_icon(s_dnd, UI_GLYPH_MOON, 24, TK.text2);
    lv_obj_center(s_dnd_icon);
}

static void dnd_refresh(void)
{
    bool on = ui_dnd_active();
    ui_press_style(s_dnd, on ? TK.accent : TK.surface, on ? TK.accent_press : TK.press);
    ui_icon_color(s_dnd_icon, on ? TK.on_accent : TK.text2);
}

// ---- battery, right of the dock ------------------------------------------------------------
// Only on boards that have one (g_ui.power.present); the 7 inch has none, so it is never built.
static lv_obj_t *s_page;

static void battery_build(void)
{
    s_batt = ui_hbox(s_page, UI_SP_XS);
    lv_obj_set_height(s_batt, UI_TAP);
    s_batt_icon = ui_label(s_batt, FT.icon, TK.text2, LV_SYMBOL_BATTERY_FULL);
    s_batt_text = ui_label(s_batt, FT.label, TK.text2, "");
}

static void battery_refresh(void)
{
    if (!g_ui.power.present) {
        if (s_batt) ui_show(s_batt, false);
        return;
    }
    if (!s_batt) battery_build();
    ui_show(s_batt, true);
    int p = g_ui.power.pct;
    const char *sym = g_ui.power.charging ? LV_SYMBOL_CHARGE
                      : p >= 88           ? LV_SYMBOL_BATTERY_FULL
                      : p >= 63           ? LV_SYMBOL_BATTERY_3
                      : p >= 38           ? LV_SYMBOL_BATTERY_2
                      : p >= 13           ? LV_SYMBOL_BATTERY_1
                                          : LV_SYMBOL_BATTERY_EMPTY;
    uint32_t c = g_ui.power.charging ? TK.ok : p < 13 ? TK.hot : p < 25 ? TK.warn : TK.text2;
    set_text(s_batt_icon, sym);
    ui_text_color(s_batt_icon, c);
    char buf[16];
    snprintf(buf, sizeof(buf), "%d %%", p);
    set_text(s_batt_text, buf);
    ui_text_color(s_batt_text, p < 25 && !g_ui.power.charging ? c : TK.text2);
    lv_obj_align(s_batt, LV_ALIGN_TOP_RIGHT, -(UI_MARGIN + UI_TAP + UI_SP_M), UI_HOME_DOCK_Y + UI_HOME_DOCK_H / 2 - UI_TAP / 2);
}

// ---- layout ---------------------------------------------------------------------------------
static bool transit_has(void)
{
    return ui_tab_available(UI_TAB_TRANSIT) && ui_transit_next(&g_ui) != NULL;
}

static void layout(void)
{
    bool want[T_COUNT] = {0};
    const bool online = g_ui.online;
    want[T_CLOCK] = true;
    want[T_WEATHER] = g_ui.weather.valid && g_ui.set.on[SET_HOME_WEATHER];
    want[T_MUSIC] = online && (g_ui.caps & CAP_MEDIA) && g_ui.set.on[SET_HOME_MEDIA];
    want[T_CONNECT] = !online;
    want[T_SYSTEM] = online && g_ui.set.on[SET_HOME_LOAD] &&
                     (g_ui.caps & (CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU));
    want[T_CLAUDE] = online && ui_tab_available(UI_TAB_CLAUDE) && ui_claude_waiting(true) >= 0;
    want[T_AGENDA] = ui_tab_available(UI_TAB_AGENDA) && (g_ui.n_countdowns > 0 || g_ui.n_sites > 0);
    want[T_TRANSIT] = transit_has();
    want[T_LIGHTS] = ui_tab_available(UI_TAB_LIGHTS) && g_ui.n_lights > 0;
    want[T_SHOPPING] = ui_tab_available(UI_TAB_SHOPPING);

    // Which tiles make it and where: ui_layout.c (pure, host-tested).
    static const ui_home_spec_t SPEC = {
        .n = T_COUNT, .row1_count = T_CONNECT, .weight = TILE_WEIGHT,
        .row2_priority = ROW2_PRIORITY, .n_priority = sizeof(ROW2_PRIORITY) / sizeof(ROW2_PRIORITY[0]),
        .row2_max = 4, .screen_w = UI_SCREEN_W, .margin = UI_MARGIN, .gap = UI_GAP,
        .row1_y = UI_HOME_ROW1_Y, .row1_h = UI_HOME_ROW1_H,
        .row1_h_alone = UI_HOME_DOCK_Y - UI_HOME_ROW1_Y - UI_GAP,
        .row2_y = UI_HOME_ROW2_Y, .row2_h = UI_HOME_ROW2_H,
    };
    ui_home_tile_t at[T_COUNT];
    ui_home_layout(&SPEC, want, at);
    for (int t = 0; t < T_COUNT; t++) {
        s_tile[t].on = at[t].on;
        ui_show(s_tile[t].obj, at[t].on);
        if (!at[t].on) continue;  // a hidden tile keeps its last size (its parts stay placed for it)
        s_tile[t].w = at[t].at.w;
        s_tile[t].h = at[t].at.h;
        lv_obj_set_pos(s_tile[t].obj, at[t].at.x, at[t].at.y);
        lv_obj_set_size(s_tile[t].obj, at[t].at.w, at[t].at.h);
    }
    weather_place();
    music_place();
    connect_place();
    system_place();
    claude_place();
    transit_place();
    lights_place();
    shopping_place();
}

static void refresh_all(void)
{
    layout();
    clock_refresh();
    weather_refresh();
    music_paint();
    music_refresh();
    connect_refresh();
    system_refresh();
    claude_refresh();
    agenda_refresh();
    transit_refresh();
    lights_refresh();
    shopping_refresh();
    status_refresh();
    dnd_refresh();
    battery_refresh();
}

// ---- page -----------------------------------------------------------------------------------
static void home_build(lv_obj_t *page)
{
    static void (*const build[T_COUNT])(lv_obj_t *, ui_pal_t) = {
        clock_build,  weather_build, music_build,  connect_build, system_build,
        claude_build, agenda_build,  transit_build, lights_build, shopping_build,
    };
    s_wx_drawn = -1;
    s_shown = false;
    for (int t = 0; t < T_COUNT; t++) {
        s_tile[t].pal = ui_pal(TILE_ID[t]);
        s_tile[t].obj = ui_tile(page, TILE_ID[t], TILE_TAB[t]);
        lv_obj_set_style_pad_all(s_tile[t].obj, tile_pad(t), 0);
        s_tile[t].w = TILE_WEIGHT[t];
        s_tile[t].h = UI_HOME_ROW2_H;
        build[t](s_tile[t].obj, s_tile[t].pal);
    }
    status_build(page);
    dnd_build(page);
    s_page = page;
    s_batt = NULL;
    refresh_all();
}

static void home_event(int ev)
{
    switch (ev) {
    case UI_EV_STATS: system_refresh(); break;
    case UI_EV_MEDIA:
    case UI_EV_ART: music_refresh(); break;
    case UI_EV_ACCENT: music_paint(); break;
    case UI_EV_TICK:
        clock_refresh();
        if (ui_focus_active()) status_refresh();  // its minutes count down (the text only changes once a minute)
        if (g_ui.media.playing) music_refresh();
        if (s_tile[T_TRANSIT].on) transit_tick();
        if (s_tile[T_CLAUDE].on) {
            // A finished turn leaves Home after 15 minutes (ui_claude_waiting), without a message.
            if (ui_claude_waiting(true) < 0) refresh_all();
            else claude_refresh();
        }
        if (s_tile[T_CONNECT].on && s_shown) {  // the signal moves: look again every 10 s
            static int ticks;
            if (++ticks >= 10) {
                ticks = 0;
                connect_hint();
            }
        }
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        music_refresh();
        connect_refresh();
        claude_refresh();
        status_refresh();
        break;
    case UI_EV_CLAUDE: {
        // The tile comes and goes with a waiting session; otherwise only its texts change.
        bool want = g_ui.online && ui_tab_available(UI_TAB_CLAUDE) && ui_claude_waiting(true) >= 0;
        if (want != s_tile[T_CLAUDE].on) refresh_all();
        else {
            claude_refresh();
            status_refresh();
        }
        break;
    }
    case UI_EV_SHOPPING:
        shopping_refresh();
        break;
    case UI_EV_GITHUB: status_refresh(); break;
    case UI_EV_DND:
        status_refresh();
        dnd_refresh();
        claude_refresh();
        break;
    case UI_EV_FOCUS:
        clock_refresh();
        status_refresh();
        break;
    case UI_EV_POWER: battery_refresh(); break;
    case UI_EV_DESTROY:
        s_shown = false;
        s_batt = NULL;
        break;
    case UI_EV_AGENDA:
        refresh_all();
        break;
    case UI_EV_RESULT: {  // a refused light request ends its chip's pulse
        static uint32_t seen;
        if (ui_taps_refusals() != seen) {
            seen = ui_taps_refusals();
            refresh_all();
        }
        break;
    }
    case UI_EV_WEATHER:
    case UI_EV_TRANSIT:
    case UI_EV_LIGHTS:
    case UI_EV_LAYOUT:
    case UI_EV_ONLINE: refresh_all(); break;
    default: break;
    }
}

const ui_page_t ui_page_home = {
    .name = "Home", .key = "home", .glyph = UI_GLYPH_HOME, .identity = UI_ID_HOME,
    .setting = UI_PAGE_NO_SWITCH,
    .build = home_build, .event = home_event,
};
