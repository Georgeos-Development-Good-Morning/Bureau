// Home screen: clock, connection status, PC stats, now playing, shortcuts.
// 800x480, dark theme, English or French.
//
// Kept cheap to draw on the ESP32-S3: flat fills only (no shadows, gradients or
// opacity layers), and every update touches one small label or bar.
#include "ui.h"

#include <stdio.h>
#include <string.h>
#include <time.h>

#include "hub_server.h"
#include "lvgl.h"
#include "sdkconfig.h"

extern const uint8_t inter_med_start[] asm("_binary_Inter_Medium_ttf_start");
extern const uint8_t inter_med_end[] asm("_binary_Inter_Medium_ttf_end");
extern const uint8_t inter_semi_start[] asm("_binary_Inter_SemiBold_ttf_start");
extern const uint8_t inter_semi_end[] asm("_binary_Inter_SemiBold_ttf_end");

// ---- theme -----------------------------------------------------------------------
#define C_BG       0x0B0E13
#define C_CARD     0x161B23
#define C_EDGE     0x232A35  // 1 px card outline
#define C_TRACK    0x262E3A  // bar tracks, resting buttons
#define C_PRESS    0x35415A  // button while touched
#define C_TEXT     0xECEFF4
#define C_MUTED    0x8791A1
#define C_FAINT    0x566070  // placeholders ("--", "Nothing playing")
#define C_ACCENT   0x5B9CFF
#define C_ACCENT_P 0x8AB8FF  // accent while touched
#define C_VIOLET   0xB07CFF
#define C_OK       0x3DD68C
#define C_WARN     0xF5A524
#define C_HOT      0xF2555A

#define MARGIN 24
#define GAP    16

// A tile's bar turns amber, then red, as the load climbs.
#define LOAD_WARN 80
#define LOAD_HOT  92

static const lv_font_t *f_clock, *f_big, *f_text, *f_small;

static lv_font_t *ttf(const uint8_t *start, const uint8_t *end, int px)
{
    // No kerning: stb_truetype's pair lookups make redraws much slower.
    return lv_tiny_ttf_create_data_ex(start, end - start, px, LV_FONT_KERNING_NONE, 256);
}

// ---- strings -----------------------------------------------------------------------
static bool s_fr;

typedef struct {
    const char *online, *offline, *nothing_playing, *shortcuts, *no_shortcuts, *hint;
    const char *days[7], *months[12];
} strings_t;

static const strings_t EN = {
    "Connected", "Waiting for PC", "Nothing playing", "SHORTCUTS", "No shortcuts set up",
    "Start the Bureau app on your computer\nto see its stats, music and shortcuts.",
    {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"},
    {"January", "February", "March", "April", "May", "June", "July", "August",
     "September", "October", "November", "December"},
};
static const strings_t FR = {
    "Connecté", "En attente du PC", "Rien en lecture", "RACCOURCIS", "Aucun raccourci configuré",
    "Lancez l'application Bureau sur votre ordinateur\npour voir ses stats, sa musique et ses raccourcis.",
    {"dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"},
    {"janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août",
     "septembre", "octobre", "novembre", "décembre"},
};
#define STR (s_fr ? &FR : &EN)

// ---- widgets -----------------------------------------------------------------------
typedef struct {
    lv_obj_t *card, *value, *unit, *bar, *sub;
    uint32_t color;
} stat_card_t;

static lv_obj_t *s_clock, *s_date, *s_status_dot, *s_status_text;
static lv_obj_t *s_net_row, *s_net_down, *s_net_up;
static lv_obj_t *s_hint, *s_hint_text;
static stat_card_t s_cpu, s_ram, s_gpu;
static lv_obj_t *s_media_card, *s_media_title, *s_media_artist, *s_play_label;
static lv_obj_t *s_progress_row, *s_progress, *s_elapsed, *s_total;
static lv_obj_t *s_shortcut_card, *s_shortcut_title, *s_shortcut_grid, *s_shortcut_empty;
static ui_shortcut_t s_shortcuts[UI_MAX_SHORTCUTS];
static uint32_t s_caps;
static bool s_was_online;
static bool s_playing;
static int s_pos_s, s_dur_s;

// A plain container: no background, border, padding or scrolling.
static lv_obj_t *box(lv_obj_t *parent)
{
    lv_obj_t *b = lv_obj_create(parent);
    lv_obj_set_style_bg_opa(b, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(b, 0, 0);
    lv_obj_set_style_pad_all(b, 0, 0);
    lv_obj_set_style_radius(b, 0, 0);
    lv_obj_remove_flag(b, LV_OBJ_FLAG_SCROLLABLE);
    return b;
}

static lv_obj_t *card(lv_obj_t *parent)
{
    lv_obj_t *c = lv_obj_create(parent);
    lv_obj_set_style_bg_color(c, lv_color_hex(C_CARD), 0);
    lv_obj_set_style_border_color(c, lv_color_hex(C_EDGE), 0);
    lv_obj_set_style_border_width(c, 1, 0);
    lv_obj_set_style_radius(c, 20, 0);
    lv_obj_set_style_pad_all(c, 16, 0);
    lv_obj_remove_flag(c, LV_OBJ_FLAG_SCROLLABLE);
    return c;
}

static lv_obj_t *label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, font, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(color), 0);
    lv_label_set_text(l, text);
    return l;
}

// One line that ends in "..." when the text is too long.
static void one_line(lv_obj_t *l, const lv_font_t *font)
{
    lv_obj_set_size(l, LV_PCT(100), lv_font_get_line_height(font));
    lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
}

static void bar_style(lv_obj_t *bar, uint32_t color)
{
    lv_bar_set_range(bar, 0, 100);
    lv_obj_set_style_bg_color(bar, lv_color_hex(C_TRACK), LV_PART_MAIN);
    lv_obj_set_style_bg_opa(bar, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_bg_color(bar, lv_color_hex(color), LV_PART_INDICATOR);
    lv_obj_set_style_radius(bar, LV_RADIUS_CIRCLE, LV_PART_MAIN);
    lv_obj_set_style_radius(bar, LV_RADIUS_CIRCLE, LV_PART_INDICATOR);
    lv_obj_set_style_anim_duration(bar, 350, 0);
}

// Touch feedback: the button lightens while a finger is on it. The default
// theme's shadow and grow-on-press are turned off (both are slow to redraw).
static void button_style(lv_obj_t *b, uint32_t color, uint32_t pressed)
{
    lv_obj_set_style_bg_color(b, lv_color_hex(color), 0);
    lv_obj_set_style_bg_color(b, lv_color_hex(pressed), LV_STATE_PRESSED);
    lv_obj_set_style_shadow_width(b, 0, 0);
    lv_obj_set_style_transform_width(b, 0, LV_STATE_PRESSED);
    lv_obj_set_style_transform_height(b, 0, LV_STATE_PRESSED);
    lv_obj_set_style_color_filter_opa(b, LV_OPA_TRANSP, LV_STATE_PRESSED);
}

static void set_visible(lv_obj_t *obj, bool visible)
{
    if (visible) lv_obj_remove_flag(obj, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(obj, LV_OBJ_FLAG_HIDDEN);
}

// ---- stat tiles ----------------------------------------------------------------------
static void stat_card_make(stat_card_t *sc, lv_obj_t *row, const char *title, uint32_t color)
{
    sc->color = color;
    sc->card = card(row);
    lv_obj_set_height(sc->card, LV_PCT(100));
    lv_obj_set_flex_grow(sc->card, 1);

    // Coloured dot + name, so each tile is recognisable at a glance.
    lv_obj_t *dot = lv_obj_create(sc->card);
    lv_obj_set_size(dot, 8, 8);
    lv_obj_set_style_radius(dot, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(dot, 0, 0);
    lv_obj_set_style_bg_color(dot, lv_color_hex(color), 0);
    lv_obj_align(dot, LV_ALIGN_TOP_LEFT, 0, 7);
    lv_obj_t *t = label(sc->card, f_small, C_MUTED, title);
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, 16, 0);

    sc->sub = label(sc->card, f_small, C_MUTED, "");
    lv_obj_align(sc->sub, LV_ALIGN_TOP_RIGHT, 0, 0);

    sc->value = label(sc->card, f_big, C_FAINT, "--");
    lv_obj_align(sc->value, LV_ALIGN_TOP_LEFT, 0, 24);
    sc->unit = label(sc->card, f_text, C_MUTED, "%");
    lv_obj_add_flag(sc->unit, LV_OBJ_FLAG_HIDDEN);

    sc->bar = lv_bar_create(sc->card);
    lv_obj_set_size(sc->bar, LV_PCT(100), 8);
    lv_obj_align(sc->bar, LV_ALIGN_BOTTOM_MID, 0, 0);
    bar_style(sc->bar, color);
}

static void stat_card_set(stat_card_t *sc, float pct)
{
    if (pct < 0) {
        lv_label_set_text(sc->value, "--");
        lv_obj_set_style_text_color(sc->value, lv_color_hex(C_FAINT), 0);
        lv_obj_add_flag(sc->unit, LV_OBJ_FLAG_HIDDEN);
        lv_bar_set_value(sc->bar, 0, LV_ANIM_OFF);
        lv_label_set_text(sc->sub, "");
        return;
    }
    if (pct > 100) pct = 100;
    lv_label_set_text_fmt(sc->value, "%d", (int)(pct + 0.5f));
    lv_obj_set_style_text_color(sc->value, lv_color_hex(C_TEXT), 0);
    // The small "%" sits on the number's baseline, right after its last digit.
    lv_obj_remove_flag(sc->unit, LV_OBJ_FLAG_HIDDEN);
    lv_obj_align_to(sc->unit, sc->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 3, -6);

    uint32_t color = pct >= LOAD_HOT ? C_HOT : pct >= LOAD_WARN ? C_WARN : sc->color;
    lv_obj_set_style_bg_color(sc->bar, lv_color_hex(color), LV_PART_INDICATOR);
    lv_bar_set_value(sc->bar, (int)(pct + 0.5f), LV_ANIM_ON);
}

// ---- touch handlers (run in the LVGL task) -----------------------------------------
static void media_cb(lv_event_t *e)
{
    hub_server_send_action("media", (const char *)lv_event_get_user_data(e));
}

static void shortcut_cb(lv_event_t *e)
{
    hub_server_send_action("shortcut", (const char *)lv_event_get_user_data(e));
}

static lv_obj_t *icon_button(lv_obj_t *parent, const char *symbol, const char *id, int size, bool primary)
{
    lv_obj_t *b = lv_button_create(parent);
    lv_obj_set_size(b, size, size);
    lv_obj_set_style_radius(b, LV_RADIUS_CIRCLE, 0);
    button_style(b, primary ? C_ACCENT : C_TRACK, primary ? C_ACCENT_P : C_PRESS);
    lv_obj_add_event_cb(b, media_cb, LV_EVENT_CLICKED, (void *)id);
    lv_obj_t *l = lv_label_create(b);
    lv_obj_set_style_text_font(l, &lv_font_montserrat_24, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(primary ? C_BG : C_TEXT), 0);
    lv_label_set_text(l, symbol);
    lv_obj_center(l);
    return l;
}

// ---- now playing ---------------------------------------------------------------------
static void progress_refresh(void)
{
    if (s_dur_s <= 0) {
        lv_obj_add_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);
        return;
    }
    if (s_pos_s > s_dur_s) s_pos_s = s_dur_s;
    if (s_pos_s < 0) s_pos_s = 0;
    lv_obj_remove_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);
    lv_label_set_text_fmt(s_elapsed, "%d:%02d", s_pos_s / 60, s_pos_s % 60);
    lv_label_set_text_fmt(s_total, "%d:%02d", s_dur_s / 60, s_dur_s % 60);
    lv_bar_set_value(s_progress, (int)(100LL * s_pos_s / s_dur_s), LV_ANIM_OFF);
}

// ---- network -------------------------------------------------------------------------
static void rate_text(lv_obj_t *l, float kbps)
{
    if (kbps < 0) kbps = 0;
    if (kbps >= 1000) lv_label_set_text_fmt(l, "%.1f Mb/s", kbps / 1000.0f);
    else lv_label_set_text_fmt(l, "%d kb/s", (int)(kbps + 0.5f));
}

static void net_arrow(lv_obj_t *parent, const char *symbol)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, &lv_font_montserrat_14, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(C_FAINT), 0);
    lv_label_set_text(l, symbol);
}

// ---- clock + status ------------------------------------------------------------------
static void refresh_static_text(void)
{
    if (lv_obj_has_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN)) {
        lv_label_set_text(s_media_title, STR->nothing_playing);
    }
    lv_label_set_text(s_shortcut_title, STR->shortcuts);
    lv_label_set_text(s_shortcut_empty, STR->no_shortcuts);
    lv_label_set_text(s_hint_text, STR->hint);
}

static void tick_cb(lv_timer_t *t)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_year >= 120) {  // clock is set (SNTP done)
#if CONFIG_BUREAU_24H
        lv_label_set_text_fmt(s_clock, "%02d:%02d", tm.tm_hour, tm.tm_min);
#else
        int h = tm.tm_hour % 12;
        lv_label_set_text_fmt(s_clock, "%d:%02d %s", h ? h : 12, tm.tm_min, tm.tm_hour < 12 ? "AM" : "PM");
#endif
        if (s_fr) {
            lv_label_set_text_fmt(s_date, "%s %d %s", STR->days[tm.tm_wday], tm.tm_mday, STR->months[tm.tm_mon]);
        } else {
            lv_label_set_text_fmt(s_date, "%s, %s %d", STR->days[tm.tm_wday], STR->months[tm.tm_mon], tm.tm_mday);
        }
    }

    bool online = hub_server_pc_online();
    lv_obj_set_style_bg_color(s_status_dot, lv_color_hex(online ? C_OK : C_WARN), 0);
    lv_label_set_text(s_status_text, online ? STR->online : STR->offline);
    set_visible(s_net_row, online && (s_caps & CAP_STATS_NET));
    // First boot (no companion has connected yet): say what to do next.
    set_visible(s_hint, !online && !(s_caps & (CAP_MEDIA | CAP_SHORTCUTS)));
    if (s_was_online && !online) {
        // PC went away: don't keep showing stale numbers.
        stat_card_set(&s_cpu, -1);
        stat_card_set(&s_ram, -1);
        stat_card_set(&s_gpu, -1);
        ui_set_media(NULL);
    }
    s_was_online = online;

    // The companion only sends `media` when something changes, so the board
    // advances the position itself between messages. `t` is NULL when this is
    // called directly (not by the 1 s timer), which must not add a second.
    if (t && s_playing && s_dur_s > 0 && s_pos_s < s_dur_s) {
        s_pos_s++;
        progress_refresh();
    }
}

// ---- public API ------------------------------------------------------------------------
void ui_init(void)
{
    f_clock = ttf(inter_semi_start, inter_semi_end, 72);
    f_big = ttf(inter_semi_start, inter_semi_end, 40);
    f_text = ttf(inter_med_start, inter_med_end, 22);
    f_small = ttf(inter_med_start, inter_med_end, 18);

    lv_obj_t *scr = lv_screen_active();
    lv_obj_set_style_bg_color(scr, lv_color_hex(C_BG), 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);

    // Header, left: clock and date.
    s_clock = label(scr, f_clock, C_TEXT, "--:--");
    lv_obj_align(s_clock, LV_ALIGN_TOP_LEFT, MARGIN, 4);
    s_date = label(scr, f_text, C_MUTED, "");
    lv_obj_align(s_date, LV_ALIGN_TOP_LEFT, MARGIN + 3, 88);

    // Header, right: connection pill, with network speed under it.
    lv_obj_t *pill = card(scr);
    lv_obj_set_size(pill, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(pill, 14, 0);
    lv_obj_set_style_pad_ver(pill, 8, 0);
    lv_obj_set_style_radius(pill, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_flex_flow(pill, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(pill, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(pill, 8, 0);
    lv_obj_align(pill, LV_ALIGN_TOP_RIGHT, -MARGIN, 22);
    s_status_dot = lv_obj_create(pill);
    lv_obj_set_size(s_status_dot, 10, 10);
    lv_obj_set_style_radius(s_status_dot, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(s_status_dot, 0, 0);
    lv_obj_set_style_bg_color(s_status_dot, lv_color_hex(C_WARN), 0);
    s_status_text = label(pill, f_small, C_TEXT, EN.offline);

    s_net_row = box(scr);
    lv_obj_set_size(s_net_row, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_flex_flow(s_net_row, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(s_net_row, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(s_net_row, 6, 0);
    lv_obj_align(s_net_row, LV_ALIGN_TOP_RIGHT, -MARGIN - 4, 88);
    net_arrow(s_net_row, LV_SYMBOL_DOWN);
    s_net_down = label(s_net_row, f_small, C_MUTED, "0 kb/s");
    lv_obj_set_style_margin_right(s_net_down, 10, 0);
    net_arrow(s_net_row, LV_SYMBOL_UP);
    s_net_up = label(s_net_row, f_small, C_MUTED, "0 kb/s");
    lv_obj_add_flag(s_net_row, LV_OBJ_FLAG_HIDDEN);

    // Stats row. Flex layout, so hidden tiles (missing capability) just collapse.
    lv_obj_t *row = box(scr);
    lv_obj_set_size(row, 800 - 2 * MARGIN, 116);
    lv_obj_align(row, LV_ALIGN_TOP_LEFT, MARGIN, 128);
    lv_obj_set_style_pad_column(row, GAP, 0);
    lv_obj_set_flex_flow(row, LV_FLEX_FLOW_ROW);
    stat_card_make(&s_cpu, row, "CPU", C_ACCENT);
    stat_card_make(&s_ram, row, "RAM", C_VIOLET);
    stat_card_make(&s_gpu, row, "GPU", C_OK);

    // Bottom row: now playing + shortcuts. Also flex, so if one card is hidden
    // the other takes the full width.
    lv_obj_t *bottom = box(scr);
    lv_obj_set_size(bottom, 800 - 2 * MARGIN, 204);
    lv_obj_align(bottom, LV_ALIGN_TOP_LEFT, MARGIN, 128 + 116 + GAP);
    lv_obj_set_style_pad_column(bottom, GAP, 0);
    lv_obj_set_flex_flow(bottom, LV_FLEX_FLOW_ROW);

    // Now playing: title, artist, progress, controls.
    s_media_card = card(bottom);
    lv_obj_set_height(s_media_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_media_card, 1);
    s_media_title = label(s_media_card, f_text, C_FAINT, EN.nothing_playing);
    one_line(s_media_title, f_text);
    s_media_artist = label(s_media_card, f_small, C_MUTED, "");
    one_line(s_media_artist, f_small);
    lv_obj_align(s_media_artist, LV_ALIGN_TOP_LEFT, 0, 30);
    lv_obj_add_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN);

    s_progress_row = box(s_media_card);
    lv_obj_set_size(s_progress_row, LV_PCT(100), 22);
    lv_obj_align(s_progress_row, LV_ALIGN_TOP_LEFT, 0, 62);
    lv_obj_set_flex_flow(s_progress_row, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(s_progress_row, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(s_progress_row, 10, 0);
    s_elapsed = label(s_progress_row, f_small, C_MUTED, "0:00");
    s_progress = lv_bar_create(s_progress_row);
    lv_obj_set_height(s_progress, 6);
    lv_obj_set_flex_grow(s_progress, 1);
    bar_style(s_progress, C_TEXT);
    s_total = label(s_progress_row, f_small, C_MUTED, "0:00");
    lv_obj_add_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);

    lv_obj_t *controls = box(s_media_card);
    lv_obj_set_size(controls, LV_PCT(100), 68);
    lv_obj_align(controls, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_obj_set_flex_flow(controls, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(controls, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(controls, 28, 0);
    icon_button(controls, LV_SYMBOL_PREV, "prev", 56, false);
    s_play_label = icon_button(controls, LV_SYMBOL_PLAY, "play_pause", 68, true);
    icon_button(controls, LV_SYMBOL_NEXT, "next", 56, false);

    // Shortcuts: a 3 x 2 grid that stretches with the card.
    s_shortcut_card = card(bottom);
    lv_obj_set_height(s_shortcut_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_shortcut_card, 1);
    s_shortcut_title = label(s_shortcut_card, f_small, C_MUTED, EN.shortcuts);
    lv_obj_set_style_text_letter_space(s_shortcut_title, 1, 0);
    s_shortcut_grid = box(s_shortcut_card);
    lv_obj_set_size(s_shortcut_grid, LV_PCT(100), 140);
    lv_obj_align(s_shortcut_grid, LV_ALIGN_BOTTOM_MID, 0, 0);
    static const int32_t cols[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    static const int32_t rows[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    lv_obj_set_grid_dsc_array(s_shortcut_grid, cols, rows);
    lv_obj_set_style_pad_gap(s_shortcut_grid, 10, 0);
    s_shortcut_empty = label(s_shortcut_card, f_small, C_FAINT, EN.no_shortcuts);
    lv_obj_align(s_shortcut_empty, LV_ALIGN_CENTER, 0, 12);

    // Setup hint, in the bottom area while it is still empty.
    s_hint = box(scr);
    lv_obj_set_size(s_hint, 800 - 2 * MARGIN, 204);
    lv_obj_align(s_hint, LV_ALIGN_TOP_LEFT, MARGIN, 128 + 116 + GAP);
    lv_obj_set_flex_flow(s_hint, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_hint, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(s_hint, 12, 0);
    s_hint_text = label(s_hint, f_text, C_MUTED, EN.hint);
    lv_obj_set_style_text_align(s_hint_text, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_style_text_line_space(s_hint_text, 6, 0);
    label(s_hint, f_small, C_FAINT, CONFIG_BUREAU_HOSTNAME ".local");
    lv_obj_add_flag(s_hint, LV_OBJ_FLAG_HIDDEN);

    // Until a companion says what it supports, show the basics.
    ui_set_capabilities(CAP_STATS_CPU | CAP_STATS_RAM);

    lv_timer_create(tick_cb, 1000, NULL);
    tick_cb(NULL);
}

void ui_set_capabilities(uint32_t caps)
{
    s_caps = caps;
    set_visible(s_cpu.card, caps & CAP_STATS_CPU);
    set_visible(s_ram.card, caps & CAP_STATS_RAM);
    set_visible(s_gpu.card, caps & CAP_STATS_GPU);
    set_visible(s_media_card, caps & CAP_MEDIA);
    set_visible(s_shortcut_card, caps & CAP_SHORTCUTS);
    if (!(caps & CAP_STATS_NET)) lv_obj_add_flag(s_net_row, LV_OBJ_FLAG_HIDDEN);
}

void ui_set_stats(const ui_stats_t *s)
{
    stat_card_set(&s_cpu, s->cpu_load);
    stat_card_set(&s_ram, s->ram_pct);
    stat_card_set(&s_gpu, s->gpu_load);

    // Top-right detail of each tile: temperature and/or memory in use.
    if (s->cpu_load >= 0 && s->cpu_temp >= 0) {
        lv_label_set_text_fmt(s_cpu.sub, "%d °C", (int)(s->cpu_temp + 0.5f));
    } else {
        lv_label_set_text(s_cpu.sub, "");
    }
    if (s->ram_pct >= 0 && s->ram_total_mb > 0) {
        lv_label_set_text_fmt(s_ram.sub, "%.1f / %d GB", s->ram_used_mb / 1024.0f,
                              (s->ram_total_mb + 512) / 1024);
    }
    if (s->gpu_load >= 0 && s->vram_total_mb > 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_gpu.sub, "%d° · %.1f/%d GB", (int)(s->gpu_temp + 0.5f),
                              s->vram_used_mb / 1024.0f, (s->vram_total_mb + 512) / 1024);
    } else if (s->gpu_load >= 0 && s->vram_total_mb > 0) {
        lv_label_set_text_fmt(s_gpu.sub, "%.1f / %d GB", s->vram_used_mb / 1024.0f,
                              (s->vram_total_mb + 512) / 1024);
    } else if (s->gpu_load >= 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_gpu.sub, "%d °C", (int)(s->gpu_temp + 0.5f));
    } else {
        lv_label_set_text(s_gpu.sub, "");
    }

    rate_text(s_net_down, s->net_down_kbps);
    rate_text(s_net_up, s->net_up_kbps);
}

void ui_set_media(const ui_media_t *m)
{
    bool has_track = m && m->title && *m->title;
    if (!has_track) {
        lv_label_set_text(s_media_title, STR->nothing_playing);
        lv_obj_set_style_text_color(s_media_title, lv_color_hex(C_FAINT), 0);
        lv_obj_add_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN);
        s_pos_s = s_dur_s = 0;
    } else {
        lv_label_set_text(s_media_title, m->title);
        lv_obj_set_style_text_color(s_media_title, lv_color_hex(C_TEXT), 0);
        lv_label_set_text(s_media_artist, m->artist ? m->artist : "");
        set_visible(s_media_artist, m->artist && *m->artist);
        s_pos_s = m->position_s;
        s_dur_s = m->duration_s;
    }
    s_playing = m && m->playing;
    lv_label_set_text(s_play_label, s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
    progress_refresh();
}

void ui_set_shortcuts(const ui_shortcut_t *items, int n)
{
    lv_obj_clean(s_shortcut_grid);
    if (n > UI_MAX_SHORTCUTS) n = UI_MAX_SHORTCUTS;
    set_visible(s_shortcut_empty, n <= 0);
    for (int i = 0; i < n; i++) {
        s_shortcuts[i] = items[i];  // static copy: the button keeps a pointer to the id
        lv_obj_t *b = lv_button_create(s_shortcut_grid);
        lv_obj_set_grid_cell(b, LV_GRID_ALIGN_STRETCH, i % 3, 1, LV_GRID_ALIGN_STRETCH, i / 3, 1);
        lv_obj_set_style_pad_hor(b, 2, 0);
        lv_obj_set_style_radius(b, 14, 0);
        button_style(b, C_TRACK, C_PRESS);
        lv_obj_add_event_cb(b, shortcut_cb, LV_EVENT_CLICKED, s_shortcuts[i].id);
        // Two words or more wrap onto a second line; a single long word ends
        // in "..." instead of breaking in the middle.
        lv_obj_t *l = label(b, f_small, C_TEXT, s_shortcuts[i].label);
        if (strchr(s_shortcuts[i].label, ' ')) {
            lv_obj_set_width(l, LV_PCT(100));
            lv_obj_set_style_text_line_space(l, 0, 0);
        } else {
            one_line(l, f_small);
        }
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_center(l);
    }
}

void ui_set_lang_fr(bool fr)
{
    if (fr == s_fr) return;
    s_fr = fr;
    refresh_static_text();
    tick_cb(NULL);
}
