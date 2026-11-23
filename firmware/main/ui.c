// Home screen: clock, connection status, PC stats, now playing, shortcuts.
// 800x480, dark theme, English or French.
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
#define C_BG      0x0E1116
#define C_CARD    0x1A1F27
#define C_TEXT    0xE8ECF1
#define C_MUTED   0x8A94A3
#define C_ACCENT  0x5B9CFF
#define C_OK      0x3DD68C
#define C_WARN    0xF5A524

static const lv_font_t *f_clock, *f_big, *f_text, *f_small;

static lv_font_t *ttf(const uint8_t *start, const uint8_t *end, int px)
{
    // No kerning: stb_truetype's pair lookups make redraws much slower.
    return lv_tiny_ttf_create_data_ex(start, end - start, px, LV_FONT_KERNING_NONE, 256);
}

// ---- strings -----------------------------------------------------------------------
static bool s_fr;

typedef struct {
    const char *online, *offline, *nothing_playing, *shortcuts;
    const char *days[7], *months[12];
} strings_t;

static const strings_t EN = {
    "Connected", "Waiting for PC", "Nothing playing", "Shortcuts",
    {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"},
    {"January", "February", "March", "April", "May", "June", "July", "August",
     "September", "October", "November", "December"},
};
static const strings_t FR = {
    "Connecté", "En attente du PC", "Rien en lecture", "Raccourcis",
    {"dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"},
    {"janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août",
     "septembre", "octobre", "novembre", "décembre"},
};
#define STR (s_fr ? &FR : &EN)

// ---- widgets -----------------------------------------------------------------------
typedef struct {
    lv_obj_t *card, *value, *bar, *sub;
} stat_card_t;

static lv_obj_t *s_clock, *s_date, *s_status_dot, *s_status_text;
static stat_card_t s_cpu, s_ram, s_gpu;
static lv_obj_t *s_media_card, *s_media_title, *s_media_artist, *s_play_label;
static lv_obj_t *s_shortcut_card, *s_shortcut_title, *s_shortcut_grid;
static ui_shortcut_t s_shortcuts[UI_MAX_SHORTCUTS];
static uint32_t s_caps;
static bool s_was_online;

static lv_obj_t *card(lv_obj_t *parent)
{
    lv_obj_t *c = lv_obj_create(parent);
    lv_obj_set_style_bg_color(c, lv_color_hex(C_CARD), 0);
    lv_obj_set_style_border_width(c, 0, 0);
    lv_obj_set_style_radius(c, 18, 0);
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

static void stat_card_make(stat_card_t *sc, lv_obj_t *row, const char *title, uint32_t color)
{
    sc->card = card(row);
    lv_obj_set_height(sc->card, LV_PCT(100));
    lv_obj_set_flex_grow(sc->card, 1);

    lv_obj_t *t = label(sc->card, f_small, C_MUTED, title);
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, 0, 0);

    sc->value = label(sc->card, f_big, C_TEXT, "--");
    lv_obj_align(sc->value, LV_ALIGN_TOP_LEFT, 0, 26);

    sc->sub = label(sc->card, f_small, C_MUTED, "");
    lv_obj_align(sc->sub, LV_ALIGN_TOP_RIGHT, 0, 0);

    sc->bar = lv_bar_create(sc->card);
    lv_obj_set_size(sc->bar, LV_PCT(100), 10);
    lv_obj_align(sc->bar, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_bar_set_range(sc->bar, 0, 100);
    lv_obj_set_style_bg_color(sc->bar, lv_color_hex(0x2A313C), LV_PART_MAIN);
    lv_obj_set_style_bg_color(sc->bar, lv_color_hex(color), LV_PART_INDICATOR);
}

static void stat_card_set(stat_card_t *sc, float pct)
{
    if (pct < 0) {
        lv_label_set_text(sc->value, "--");
        lv_bar_set_value(sc->bar, 0, LV_ANIM_OFF);
        return;
    }
    lv_label_set_text_fmt(sc->value, "%d%%", (int)(pct + 0.5f));
    lv_bar_set_value(sc->bar, (int)pct, LV_ANIM_ON);
}

static void set_visible(lv_obj_t *obj, bool visible)
{
    if (visible) lv_obj_remove_flag(obj, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(obj, LV_OBJ_FLAG_HIDDEN);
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

static lv_obj_t *icon_button(lv_obj_t *parent, const char *symbol, const char *id, int size)
{
    lv_obj_t *b = lv_button_create(parent);
    lv_obj_set_size(b, size, size);
    lv_obj_set_style_radius(b, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_bg_color(b, lv_color_hex(0x2A313C), 0);
    lv_obj_set_style_shadow_width(b, 0, 0);
    lv_obj_add_event_cb(b, media_cb, LV_EVENT_CLICKED, (void *)id);
    lv_obj_t *l = lv_label_create(b);
    lv_obj_set_style_text_font(l, &lv_font_montserrat_24, 0);
    lv_label_set_text(l, symbol);
    lv_obj_center(l);
    return l;
}

// ---- clock + status ------------------------------------------------------------------
static void refresh_static_text(void)
{
    if (s_media_title && lv_obj_has_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN)) {
        lv_label_set_text(s_media_title, STR->nothing_playing);
    }
    lv_label_set_text(s_shortcut_title, STR->shortcuts);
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
    if (s_was_online && !online) {
        // PC went away: don't keep showing stale numbers.
        stat_card_set(&s_cpu, -1);
        stat_card_set(&s_ram, -1);
        stat_card_set(&s_gpu, -1);
        lv_label_set_text(s_ram.sub, "");
        ui_set_media(false, NULL, NULL);
    }
    s_was_online = online;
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

    // Header: clock, date, connection pill.
    s_clock = label(scr, f_clock, C_TEXT, "--:--");
    lv_obj_align(s_clock, LV_ALIGN_TOP_LEFT, 24, 8);
    s_date = label(scr, f_text, C_MUTED, "");
    lv_obj_align(s_date, LV_ALIGN_TOP_LEFT, 28, 92);

    lv_obj_t *pill = card(scr);
    lv_obj_set_size(pill, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(pill, 14, 0);
    lv_obj_set_style_pad_ver(pill, 8, 0);
    lv_obj_set_style_radius(pill, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_flex_flow(pill, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(pill, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(pill, 8, 0);
    lv_obj_align(pill, LV_ALIGN_TOP_RIGHT, -24, 24);
    s_status_dot = lv_obj_create(pill);
    lv_obj_set_size(s_status_dot, 10, 10);
    lv_obj_set_style_radius(s_status_dot, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(s_status_dot, 0, 0);
    lv_obj_set_style_bg_color(s_status_dot, lv_color_hex(C_WARN), 0);
    s_status_text = label(pill, f_small, C_TEXT, EN.offline);

    // Stats row. Flex layout, so hidden cards (missing capability) just collapse.
    lv_obj_t *row = lv_obj_create(scr);
    lv_obj_set_size(row, 752, 130);
    lv_obj_align(row, LV_ALIGN_TOP_LEFT, 24, 136);
    lv_obj_set_style_bg_opa(row, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(row, 0, 0);
    lv_obj_set_style_pad_all(row, 0, 0);
    lv_obj_set_style_pad_column(row, 16, 0);
    lv_obj_set_flex_flow(row, LV_FLEX_FLOW_ROW);
    lv_obj_remove_flag(row, LV_OBJ_FLAG_SCROLLABLE);
    stat_card_make(&s_cpu, row, "CPU", C_ACCENT);
    stat_card_make(&s_ram, row, "RAM", 0xB07CFF);
    stat_card_make(&s_gpu, row, "GPU", C_OK);

    // Now playing.
    s_media_card = card(scr);
    lv_obj_set_size(s_media_card, 368, 186);
    lv_obj_align(s_media_card, LV_ALIGN_TOP_LEFT, 24, 282);
    s_media_title = label(s_media_card, f_text, C_TEXT, EN.nothing_playing);
    lv_obj_set_size(s_media_title, LV_PCT(100), lv_font_get_line_height(f_text));
    lv_label_set_long_mode(s_media_title, LV_LABEL_LONG_DOT);
    s_media_artist = label(s_media_card, f_small, C_MUTED, "");
    lv_obj_set_size(s_media_artist, LV_PCT(100), lv_font_get_line_height(f_small));
    lv_label_set_long_mode(s_media_artist, LV_LABEL_LONG_DOT);
    lv_obj_align(s_media_artist, LV_ALIGN_TOP_LEFT, 0, 32);
    lv_obj_add_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN);

    lv_obj_t *controls = lv_obj_create(s_media_card);
    lv_obj_set_size(controls, LV_PCT(100), 72);
    lv_obj_align(controls, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_obj_set_style_bg_opa(controls, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(controls, 0, 0);
    lv_obj_set_style_pad_all(controls, 0, 0);
    lv_obj_set_flex_flow(controls, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(controls, LV_FLEX_ALIGN_SPACE_EVENLY, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    icon_button(controls, LV_SYMBOL_PREV, "prev", 60);
    s_play_label = icon_button(controls, LV_SYMBOL_PLAY, "play_pause", 72);
    icon_button(controls, LV_SYMBOL_NEXT, "next", 60);

    // Shortcuts.
    s_shortcut_card = card(scr);
    lv_obj_set_size(s_shortcut_card, 368, 186);
    lv_obj_align(s_shortcut_card, LV_ALIGN_TOP_RIGHT, -24, 282);
    s_shortcut_title = label(s_shortcut_card, f_small, C_MUTED, EN.shortcuts);
    s_shortcut_grid = lv_obj_create(s_shortcut_card);
    lv_obj_set_size(s_shortcut_grid, LV_PCT(100), 124);
    lv_obj_align(s_shortcut_grid, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_obj_set_style_bg_opa(s_shortcut_grid, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_shortcut_grid, 0, 0);
    lv_obj_set_style_pad_all(s_shortcut_grid, 0, 0);
    lv_obj_set_style_pad_gap(s_shortcut_grid, 10, 0);
    lv_obj_set_flex_flow(s_shortcut_grid, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_remove_flag(s_shortcut_grid, LV_OBJ_FLAG_SCROLLABLE);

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
}

void ui_set_stats(const ui_stats_t *s)
{
    stat_card_set(&s_cpu, s->cpu_load);
    stat_card_set(&s_ram, s->ram_pct);
    stat_card_set(&s_gpu, s->gpu_load);
    if (s->ram_total_mb > 0) {
        lv_label_set_text_fmt(s_ram.sub, "%.1f / %d GB", s->ram_used_mb / 1024.0f,
                              (s->ram_total_mb + 512) / 1024);
    }
}

void ui_set_media(bool playing, const char *title, const char *artist)
{
    if (!title || !*title) {
        lv_label_set_text(s_media_title, STR->nothing_playing);
        lv_obj_add_flag(s_media_artist, LV_OBJ_FLAG_HIDDEN);
    } else {
        lv_label_set_text(s_media_title, title);
        lv_label_set_text(s_media_artist, artist ? artist : "");
        set_visible(s_media_artist, artist && *artist);
    }
    lv_label_set_text(s_play_label, playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
}

void ui_set_shortcuts(const ui_shortcut_t *items, int n)
{
    lv_obj_clean(s_shortcut_grid);
    for (int i = 0; i < n && i < UI_MAX_SHORTCUTS; i++) {
        s_shortcuts[i] = items[i];  // static copy: the button keeps a pointer to the id
        lv_obj_t *b = lv_button_create(s_shortcut_grid);
        // 3 per row: (336 - 2 * 10 gap) / 3 = 105 px.
        lv_obj_set_size(b, 105, 56);
        lv_obj_set_style_pad_hor(b, 4, 0);
        lv_obj_set_style_radius(b, 12, 0);
        lv_obj_set_style_bg_color(b, lv_color_hex(0x2A313C), 0);
        lv_obj_set_style_shadow_width(b, 0, 0);
        lv_obj_add_event_cb(b, shortcut_cb, LV_EVENT_CLICKED, s_shortcuts[i].id);
        lv_obj_t *l = label(b, f_small, C_TEXT, s_shortcuts[i].label);
        // Fixed one-line height so long labels end in "..." instead of wrapping.
        lv_obj_set_size(l, LV_PCT(100), lv_font_get_line_height(f_small));
        lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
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
