// Weather: the forecast the board fetches itself from Open-Meteo (weather.c), so the
// page works with the computer off. Opened from Home's weather tile or "All apps".
//
//   [ icon  -3°         ][ FEELS LIKE   HUMIDITY   WIND     ]
//   [ Snow              ][ RAIN TODAY   UV INDEX   SUNSET   ]
//   [ High 1°  Low -7°  ][                                  ]
//   [ Now   19:00   22:00   ...  every 3 hours, next day    ]
//   [ Today   Sun   Mon     ...  the next seven days        ]
//
// A chance of rain from RAIN_MIN shows beside its icon in the rain colour. Details the
// forecast left out show as a dash; a strip with no entries leaves the page. The header
// says when the reading was taken, so an old one (the fetch keeps failing) is plain.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_internal.h"

#define HERO_W   292
#define HERO_ICON 64
#define ROW1_H   150
#define STRIP_H  113
#define CELL_H   59
#define WX_SMALL 32
#define RAIN_MIN 10  // % from which a chance of rain is worth showing

enum { D_FEELS, D_HUMIDITY, D_WIND, D_RAIN, D_UV, D_SUN, D_COUNT };

typedef struct {
    lv_obj_t *col, *label, *icon, *rain, *temp, *low;
    int drawn;  // kind * 2 + day of the icon drawn, -1 none
} column_t;

static lv_obj_t *s_hero, *s_hero_icon, *s_temp, *s_cond, *s_range, *s_updated, *s_details, *s_hours, *s_days;
static lv_obj_t *s_cap[D_COUNT];
static ui_metric_t s_val[D_COUNT];
static column_t s_hour[UI_WX_HOURS], s_day[UI_WX_DAYS];
static int s_hero_drawn;
static int s_minute;  // the local minute last drawn for (labels and the next sun event follow the clock)
static bool s_shown;

// ---- helpers --------------------------------------------------------------------------------
static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

static bool known(float celsius) { return celsius > UI_WX_NONE / 2; }

// The local time now, or -1 while the clock is not set.
static bool local_now(struct tm *tm)
{
    time_t t = time(NULL);
    localtime_r(&t, tm);
    return tm->tm_year >= 120;
}

// Minutes after midnight now; without a clock, when the reading was taken (-1: unknown).
static int now_minutes(void)
{
    struct tm tm;
    return local_now(&tm) ? tm.tm_hour * 60 + tm.tm_min : g_ui.weather.updated;
}

// "07:10" (24-hour clock) or "7:10" with "AM" / "PM" in `ampm`, as Settings asks.
static void clock_of(int minutes, char *buf, int n, const char **ampm)
{
    int h = minutes / 60, m = minutes % 60;
    if (g_ui.set.on[SET_CLOCK_24H]) {
        snprintf(buf, n, "%02d:%02d", h, m);
        *ampm = NULL;
    } else {
        snprintf(buf, n, "%d:%02d", h % 12 ? h % 12 : 12, m);
        *ampm = h < 12 ? "AM" : "PM";
    }
}

static void degrees(char *buf, int n, float celsius) { snprintf(buf, n, "%d°", ui_degrees(celsius)); }

// ---- now ------------------------------------------------------------------------------------
static void hero_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    int kind = ui_wx_kind(w->code);
    if (s_hero_drawn != kind * 2 + w->is_day) {
        s_hero_drawn = kind * 2 + w->is_day;
        ui_wx_icon(s_hero_icon, HERO_ICON, kind, w->is_day, TK.surface);
    }
    char buf[48];
    degrees(buf, sizeof(buf), w->temp);
    set_text(s_temp, buf);
    set_text(s_cond, ui_wx_text(kind));
    snprintf(buf, sizeof(buf), "High %d°   Low %d°", ui_degrees(w->high), ui_degrees(w->low));
    set_text(s_range, buf);

    ui_show(s_updated, w->updated >= 0);
    if (w->updated >= 0) {
        char t[16];
        const char *ampm;
        clock_of(w->updated, t, sizeof(t), &ampm);
        snprintf(buf, sizeof(buf), "Updated %s%s%s", t, ampm ? " " : "", ampm ? ampm : "");
        set_text(s_updated, buf);
    }
}

// ---- details --------------------------------------------------------------------------------
// The next sunrise or sunset: before sunrise, today's sunrise; then today's sunset; after it,
// tomorrow's sunrise.
static void sun_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    int now = now_minutes();
    int at = w->sunset;
    const char *cap = "SUNSET";
    if (now >= 0 && w->sunrise >= 0 && now < w->sunrise) {
        at = w->sunrise;
        cap = "SUNRISE";
    } else if (now >= 0 && w->sunset >= 0 && now >= w->sunset) {
        at = w->sunrise_next;
        cap = "SUNRISE";
    }
    set_text(s_cap[D_SUN], cap);
    if (at < 0) {
        ui_metric_set(&s_val[D_SUN], NULL, NULL);
        return;
    }
    char buf[16];
    const char *ampm;
    clock_of(at, buf, sizeof(buf), &ampm);
    ui_metric_set(&s_val[D_SUN], buf, ampm);
}

static const char *uv_level(int uv)
{
    return uv <= 2 ? "Low" : uv <= 5 ? "Moderate" : uv <= 7 ? "High" : uv <= 10 ? "Very high" : "Extreme";
}

static void details_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    const bool imperial = g_ui.set.on[SET_FAHRENHEIT];
    char v[16], u[40];

    if (known(w->feels)) {
        degrees(v, sizeof(v), w->feels);
        ui_metric_set(&s_val[D_FEELS], v, NULL);
    } else {
        ui_metric_set(&s_val[D_FEELS], NULL, NULL);
    }

    if (w->humidity >= 0) {
        snprintf(v, sizeof(v), "%d", w->humidity);
        ui_metric_set(&s_val[D_HUMIDITY], v, "%");
    } else {
        ui_metric_set(&s_val[D_HUMIDITY], NULL, NULL);
    }

    if (w->wind_kmh >= 0) {
        static const char *const DIR[8] = {"N", "NE", "E", "SE", "S", "SW", "W", "NW"};
        float speed = imperial ? w->wind_kmh * 0.621371f : w->wind_kmh;
        const char *unit = imperial ? "mph" : "km/h";
        snprintf(v, sizeof(v), "%d", (int)(speed + 0.5f));
        // Where it comes from; a calm air has no direction worth naming.
        if (w->wind_dir >= 0 && w->wind_kmh >= 1) snprintf(u, sizeof(u), "%s %s", unit, DIR[((w->wind_dir + 22) / 45) % 8]);
        else snprintf(u, sizeof(u), "%s", unit);
        ui_metric_set(&s_val[D_WIND], v, u);
    } else {
        ui_metric_set(&s_val[D_WIND], NULL, NULL);
    }

    // Rain: the day's highest chance, with how much is expected when there is any.
    char amount[16] = "";
    if (w->rain_mm >= 0.05f) {
        if (imperial) snprintf(amount, sizeof(amount), "%.2f in", w->rain_mm / 25.4f);
        else snprintf(amount, sizeof(amount), "%.1f mm", w->rain_mm);
    }
    if (w->rain_pct >= 0) {
        snprintf(v, sizeof(v), "%d", w->rain_pct);
        if (*amount) snprintf(u, sizeof(u), "%% · %s", amount);
        else snprintf(u, sizeof(u), "%%");
        ui_metric_set(&s_val[D_RAIN], v, u);
    } else if (w->rain_mm >= 0) {
        snprintf(v, sizeof(v), imperial ? "%.2f" : "%.1f", imperial ? w->rain_mm / 25.4f : w->rain_mm);
        ui_metric_set(&s_val[D_RAIN], v, imperial ? "in" : "mm");
    } else {
        ui_metric_set(&s_val[D_RAIN], NULL, NULL);
    }

    if (w->uv >= 0) {
        int uv = (int)(w->uv + 0.5f);
        snprintf(v, sizeof(v), "%d", uv);
        ui_metric_color(&s_val[D_UV], uv >= 8 ? TK.hot : uv >= 6 ? TK.warn : TK.text);
        ui_metric_set(&s_val[D_UV], v, uv_level(uv));
    } else {
        ui_metric_set(&s_val[D_UV], NULL, NULL);
    }

    sun_refresh();

    // Nothing known at all: the card leaves and Now takes the row.
    bool any = known(w->feels) || w->humidity >= 0 || w->wind_kmh >= 0 || w->rain_pct >= 0 || w->rain_mm >= 0 ||
               w->uv >= 0 || w->sunrise >= 0 || w->sunset >= 0 || w->sunrise_next >= 0;
    ui_show(s_details, any);
    lv_obj_set_flex_grow(s_hero, any ? 0 : 1);
}

// ---- strips ---------------------------------------------------------------------------------
static void column_icon(column_t *c, int code, bool day)
{
    int kind = ui_wx_kind(code);
    if (c->drawn == kind * 2 + day) return;
    c->drawn = kind * 2 + day;
    ui_wx_icon(c->icon, WX_SMALL, kind, day, TK.surface);
}

static void column_rain(column_t *c, int pct)
{
    bool show = pct >= RAIN_MIN;
    ui_show(c->rain, show);
    if (!show) return;
    char buf[16];
    snprintf(buf, sizeof(buf), "%d%%", pct);
    set_text(c->rain, buf);
}

static void hours_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    struct tm tm;
    int now_h = local_now(&tm) ? tm.tm_hour : -1;
    for (int i = 0; i < UI_WX_HOURS; i++) {
        column_t *c = &s_hour[i];
        ui_show(c->col, i < w->n_hours);
        if (i >= w->n_hours) continue;
        const ui_weather_hour_t *h = &w->hours[i];
        // "Now" for this hour (the first entry while the clock is not set).
        bool now = now_h >= 0 ? h->hour == now_h : i == 0;
        char buf[16];
        if (now) snprintf(buf, sizeof(buf), "Now");
        else if (g_ui.set.on[SET_CLOCK_24H]) snprintf(buf, sizeof(buf), "%02d:00", h->hour);
        else snprintf(buf, sizeof(buf), "%d %s", h->hour % 12 ? h->hour % 12 : 12, h->hour < 12 ? "AM" : "PM");
        set_text(c->label, buf);
        ui_text_color(c->label, now ? TK.text : TK.text2);
        column_icon(c, h->code, h->is_day);
        column_rain(c, h->rain_pct);
        degrees(buf, sizeof(buf), h->temp);
        set_text(c->temp, buf);
    }
    ui_show(s_hours, w->n_hours > 0);
}

static void days_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    struct tm tm;
    int today = local_now(&tm) ? tm.tm_wday : -1;
    for (int i = 0; i < UI_WX_DAYS; i++) {
        column_t *c = &s_day[i];
        ui_show(c->col, i < w->n_days);
        if (i >= w->n_days) continue;
        const ui_weather_day_t *d = &w->days[i];
        bool is_today = today >= 0 ? d->wday == today : i == 0;
        char buf[16];
        if (is_today) snprintf(buf, sizeof(buf), "Today");
        else snprintf(buf, sizeof(buf), "%.3s", ui_weekday(d->wday));
        set_text(c->label, buf);
        ui_text_color(c->label, is_today ? TK.text : TK.text2);
        column_icon(c, d->code, true);
        column_rain(c, d->rain_pct);
        degrees(buf, sizeof(buf), d->high);
        set_text(c->temp, buf);
        degrees(buf, sizeof(buf), d->low);
        set_text(c->low, buf);
    }
    ui_show(s_days, w->n_days > 0);
}

static void refresh(void)
{
    s_minute = now_minutes();
    if (!g_ui.weather.valid) return;  // the page is about to close (ui_set_weather -> ui_nav_layout)
    hero_refresh();
    details_refresh();
    hours_refresh();
    days_refresh();
}

// ---- page -----------------------------------------------------------------------------------
// A strip of equal columns: label on top, icon (and chance of rain) in the middle, then the
// temperature (days: high and low).
static lv_obj_t *strip(lv_obj_t *body, column_t *cols, int n, bool days)
{
    lv_obj_t *card = ui_card(body);
    lv_obj_set_size(card, LV_PCT(100), STRIP_H);
    lv_obj_set_style_pad_ver(card, UI_SP_M, 0);
    lv_obj_set_flex_flow(card, LV_FLEX_FLOW_ROW);
    for (int i = 0; i < n; i++) {
        column_t *c = &cols[i];
        c->drawn = -1;
        c->col = ui_box(card);
        lv_obj_set_height(c->col, LV_PCT(100));
        lv_obj_set_flex_grow(c->col, 1);
        c->label = ui_label(c->col, FT.label, TK.text2, "");
        lv_obj_align(c->label, LV_ALIGN_TOP_MID, 0, 0);
        lv_obj_t *mid = ui_hbox(c->col, UI_SP_XS);
        lv_obj_align(mid, LV_ALIGN_CENTER, 0, 0);
        c->icon = ui_box(mid);
        lv_obj_set_size(c->icon, WX_SMALL, WX_SMALL);
        c->rain = ui_label(mid, FT.caption, TK.rain, "");
        lv_obj_t *temps = ui_hbox(c->col, UI_SP_S);
        lv_obj_align(temps, LV_ALIGN_BOTTOM_MID, 0, 0);
        c->temp = ui_label(temps, FT.heading, TK.text, "");
        c->low = days ? ui_label(temps, FT.heading, TK.text2, "") : NULL;
    }
    return card;
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_hero_drawn = -1;
    lv_obj_set_flex_flow(body, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(body, UI_GAP, 0);

    s_updated = ui_label(ui_nav_header_actions(UI_TAB_WEATHER), FT.label, TK.text2, "");

    lv_obj_t *row = ui_card_row(body, 0, ROW1_H);

    // Now: icon and temperature, conditions, today's range.
    lv_obj_t *hero = s_hero = ui_card(row);
    lv_obj_set_size(hero, HERO_W, LV_PCT(100));
    s_hero_icon = ui_box(hero);
    lv_obj_set_size(s_hero_icon, HERO_ICON, HERO_ICON);
    s_temp = ui_label(hero, FT.hero, TK.text, "");
    lv_obj_set_pos(s_temp, HERO_ICON + UI_SP_M, (HERO_ICON - lv_font_get_line_height(FT.hero)) / 2);
    s_cond = ui_label(hero, FT.heading, TK.text, "");
    ui_one_line(s_cond, HERO_W - 2 * UI_PAD_CARD);
    lv_obj_set_pos(s_cond, 0, HERO_ICON + UI_SP_S);
    s_range = ui_label(hero, FT.label, TK.text2, "");
    ui_one_line(s_range, HERO_W - 2 * UI_PAD_CARD);
    lv_obj_align(s_range, LV_ALIGN_BOTTOM_LEFT, 0, 0);

    // Details: two rows of three.
    lv_obj_t *det = s_details = ui_card(row);
    lv_obj_set_height(det, LV_PCT(100));
    lv_obj_set_flex_grow(det, 1);
    static const char *const CAP[D_COUNT] = {"FEELS LIKE", "HUMIDITY", "WIND", "RAIN TODAY", "UV INDEX", "SUNSET"};
    const int cell_w = (UI_BODY_W - HERO_W - UI_GAP - 2 * UI_PAD_CARD) / 3;
    for (int i = 0; i < D_COUNT; i++) {
        int x = (i % 3) * cell_w, y = (i / 3) * CELL_H;
        s_cap[i] = ui_section(det, CAP[i], TK.text2);
        lv_obj_set_pos(s_cap[i], x, y);
        ui_metric_make(&s_val[i], det, FT.title, FT.caption, TK.text);
        ui_text_color(s_val[i].unit, TK.text2);
        ui_metric_pos(&s_val[i], x, y + 22);
    }

    s_hours = strip(body, s_hour, UI_WX_HOURS, false);
    s_days = strip(body, s_day, UI_WX_DAYS, true);
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_WEATHER:
    case UI_EV_LAYOUT: refresh(); break;  // layout: units and clock format
    case UI_EV_SHOW:
        s_shown = true;
        refresh();
        break;
    case UI_EV_HIDE:
    case UI_EV_DESTROY: s_shown = false; break;
    case UI_EV_TICK:
        if (s_shown && now_minutes() != s_minute) refresh();
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_WEATHER] && g_ui.weather.valid; }

const ui_page_t ui_page_weather = {
    .name = "Weather", .glyph = UI_GLYPH_SUN, .identity = UI_ID_WEATHER,
    .build = build, .event = event, .available = available,
};
