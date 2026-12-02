// Weather: the forecast the board fetches itself from Open-Meteo (weather.c), so the
// page works with the computer off. Opened from Home's weather tile or "All apps".
//
//   header: Weather                          Updated 09:36  [ Hourly | 7 days ]
//   [ icon  -3°         ][ FEELS LIKE   HUMIDITY   WIND     ]
//   [ Snow              ][ RAIN TODAY   UV INDEX   SUNSET   ]
//   [ High 1°  Low -7°  ][                                  ]
//   [ Now     12:00     15:00   ...   every 3 hours, next day ]   Hourly: icons, the
//   [ icon    icon      icon                                  ]   temperature as a line
//   [  -3°      -2°                                           ]   with its values, the
//   [   •────────•────────•  ...                              ]   chance of rain as bars.
//   [  ▮ 80%    ▮ 70%     ▯ 0%                                ]
//
// 7 days: icons (a chance of rain from RAIN_MIN beside them) and each day's low to high
// as a bar on the week's scale, the high above it and the low under it. The switch is
// kept over theme rebuilds, not restarts. Details the forecast left out show as a dash;
// a forecast with no entries leaves the page (and the switch, when only one has some).
// The header says when the reading was taken, so an old one (the fetch keeps failing) is plain.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_internal.h"

#define HERO_W   292
#define HERO_ICON 64
#define ROW1_H   150
#define CELL_H   59
#define RAIN_MIN 10  // % from which a chance of rain is worth pointing out

// The forecast card; positions are in its content box (FC_W wide, from its top padding).
#define FC_H      (UI_BODY_H - ROW1_H - UI_GAP)  // 238
#define FC_W      (UI_BODY_W - 2 * UI_PAD_CARD)  // 736
#define FC_ICON   44
#define ICON_Y    24
#define LINE_TOP  100  // hourly: the warmest point
#define LINE_BOT  146  //         the coldest
#define RAIN_BASE 192  // hourly: the bottom of the rain bars
#define RAIN_MAX  36   //         a 100 % bar
#define RANGE_TOP 96   // daily: the week's warmest
#define RANGE_BOT 176  //        the week's coldest
#define BAR_W     12
#define DOT       10

enum { D_FEELS, D_HUMIDITY, D_WIND, D_RAIN, D_UV, D_SUN, D_COUNT };
enum { V_HOURS, V_DAYS, V_COUNT };

typedef struct {
    lv_obj_t *col, *label, *icon, *temp, *dot, *track, *bar, *rain;
    int drawn;  // kind * 2 + day of the icon drawn, -1 none
} hour_t;

typedef struct {
    lv_obj_t *col, *label, *icon, *rain, *bar, *hi, *lo;
    int drawn;
} day_t;

static lv_obj_t *s_hero, *s_hero_icon, *s_temp, *s_cond, *s_range, *s_updated, *s_details;
static lv_obj_t *s_cap[D_COUNT];
static ui_metric_t s_val[D_COUNT];
static lv_obj_t *s_fc, *s_view[V_COUNT], *s_seg, *s_line;
static lv_point_precise_t s_pts[UI_WX_HOURS];  // the temperature line (lv_line keeps a pointer)
static hour_t s_hour[UI_WX_HOURS];
static day_t s_day[UI_WX_DAYS];
static int s_view_sel;  // V_*: what the switch asks for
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
    bool known = w->code >= 0;  // the forecast may leave the conditions out
    int kind = known ? ui_wx_kind(w->code) : -1;
    int key = known ? kind * 2 + w->is_day : 99;  // 99: no icon
    if (s_hero_drawn != key) {
        s_hero_drawn = key;
        if (known) ui_wx_icon(s_hero_icon, HERO_ICON, kind, w->is_day, TK.surface);
        else lv_obj_clean(s_hero_icon);
    }
    char buf[48], hi[16], lo[16];
    degrees(buf, sizeof(buf), w->temp);
    set_text(s_temp, buf);
    set_text(s_cond, known ? ui_wx_text(kind) : UI_DASH);
    ui_text_color(s_cond, known ? TK.text : TK.text3);
    ui_degrees_text(hi, sizeof(hi), w->high);
    ui_degrees_text(lo, sizeof(lo), w->low);
    snprintf(buf, sizeof(buf), "High %s   Low %s", hi, lo);
    set_text(s_range, buf);
    ui_text_color(s_range, w->high > UI_WX_NONE / 2 || w->low > UI_WX_NONE / 2 ? TK.text2 : TK.text3);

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

// ---- forecast -------------------------------------------------------------------------------
static void draw_icon(lv_obj_t *icon, int *drawn, int code, bool day)
{
    int kind = ui_wx_kind(code);
    if (*drawn == kind * 2 + day) return;
    *drawn = kind * 2 + day;
    ui_wx_icon(icon, FC_ICON, kind, day, TK.surface);
}

// The y of `t` from `bot` (at lo) up to `top` (at hi); the middle when they are equal.
static int scale_y(float t, float lo, float hi, int top, int bot)
{
    if (hi - lo < 0.1f) return (top + bot) / 2;
    return bot - (int)((t - lo) * (bot - top) / (hi - lo) + 0.5f);
}

static void place(lv_obj_t *o, int y) { lv_obj_align(o, LV_ALIGN_TOP_MID, 0, y); }

// Columns share the width; with fewer entries they widen, so the chart keeps its span.
static void place_column(lv_obj_t *col, int i, int n)
{
    lv_obj_set_pos(col, i * (FC_W / n), 0);
    lv_obj_set_width(col, FC_W / n);
}

static void hours_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    const int n = w->n_hours;
    struct tm tm;
    const int now_h = local_now(&tm) ? tm.tm_hour : -1;
    const int lh = lv_font_get_line_height(FT.heading);
    float lo = 0, hi = 0;
    for (int i = 0; i < n; i++) {
        float t = w->hours[i].temp;
        if (i == 0 || t < lo) lo = t;
        if (i == 0 || t > hi) hi = t;
    }
    for (int i = 0; i < UI_WX_HOURS; i++) {
        hour_t *c = &s_hour[i];
        ui_show(c->col, i < n);
        if (i >= n) continue;
        const ui_weather_hour_t *h = &w->hours[i];
        place_column(c->col, i, n);
        // "Now" for this hour (the first entry while the clock is not set).
        bool now = now_h >= 0 ? h->hour == now_h : i == 0;
        char buf[16];
        if (now) snprintf(buf, sizeof(buf), "Now");
        else if (g_ui.set.on[SET_CLOCK_24H]) snprintf(buf, sizeof(buf), "%02d:00", h->hour);
        else snprintf(buf, sizeof(buf), "%d %s", h->hour % 12 ? h->hour % 12 : 12, h->hour < 12 ? "AM" : "PM");
        set_text(c->label, buf);
        ui_text_color(c->label, now ? TK.text : TK.text2);
        draw_icon(c->icon, &c->drawn, h->code, h->is_day);

        // The temperature line: a dot per entry, its value above it.
        int y = scale_y(h->temp, lo, hi, LINE_TOP, LINE_BOT);
        s_pts[i].x = i * (FC_W / n) + FC_W / n / 2;
        s_pts[i].y = y;
        place(c->dot, y - DOT / 2);
        degrees(buf, sizeof(buf), h->temp);
        set_text(c->temp, buf);
        place(c->temp, y - DOT / 2 - lh);

        // The chance of rain: a bar on its track, the number under it.
        bool rain = h->rain_pct >= 0;
        ui_show(c->track, rain);
        ui_show(c->rain, rain);
        int bh = rain ? h->rain_pct * RAIN_MAX / 100 : 0;
        if (rain && h->rain_pct > 0 && bh < 3) bh = 3;  // a little rain still shows
        ui_show(c->bar, bh > 0);
        if (bh > 0) {
            lv_obj_set_height(c->bar, bh);
            place(c->bar, RAIN_BASE - bh);
        }
        if (rain) {
            snprintf(buf, sizeof(buf), "%d%%", h->rain_pct);
            set_text(c->rain, buf);
            // text3 is for unknown values; a known low chance is only quieter.
            ui_text_color(c->rain, h->rain_pct >= RAIN_MIN ? TK.rain : TK.text2);
        }
    }
    ui_show(s_line, n > 1);
    if (n > 1) lv_line_set_points(s_line, s_pts, (uint32_t)n);
}

static void days_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    const int n = w->n_days;
    struct tm tm;
    const int today = local_now(&tm) ? tm.tm_wday : -1;
    const int lh = lv_font_get_line_height(FT.heading);
    // The week's scale: its coldest night to its warmest afternoon.
    float lo = 0, hi = 0;
    for (int i = 0; i < n; i++) {
        if (i == 0 || w->days[i].low < lo) lo = w->days[i].low;
        if (i == 0 || w->days[i].high > hi) hi = w->days[i].high;
    }
    for (int i = 0; i < UI_WX_DAYS; i++) {
        day_t *c = &s_day[i];
        ui_show(c->col, i < n);
        if (i >= n) continue;
        const ui_weather_day_t *d = &w->days[i];
        place_column(c->col, i, n);
        bool is_today = today >= 0 ? d->wday == today : i == 0;
        char buf[16];
        if (is_today) snprintf(buf, sizeof(buf), "Today");
        else snprintf(buf, sizeof(buf), "%.3s", ui_weekday(d->wday));
        set_text(c->label, buf);
        ui_text_color(c->label, is_today ? TK.text : TK.text2);
        draw_icon(c->icon, &c->drawn, d->code, true);
        bool rain = d->rain_pct >= RAIN_MIN;
        ui_show(c->rain, rain);
        if (rain) {
            snprintf(buf, sizeof(buf), "%d%%", d->rain_pct);
            set_text(c->rain, buf);
        }

        // Low to high on the week's scale; a day that barely changes is still a round bar.
        int top = scale_y(d->high, lo, hi, RANGE_TOP, RANGE_BOT);
        int bot = scale_y(d->low, lo, hi, RANGE_TOP, RANGE_BOT);
        if (bot - top < BAR_W) {
            top = (top + bot) / 2 - BAR_W / 2;
            bot = top + BAR_W;
        }
        lv_obj_set_height(c->bar, bot - top);
        place(c->bar, top);
        degrees(buf, sizeof(buf), d->high);
        set_text(c->hi, buf);
        place(c->hi, top - 2 - lh);
        degrees(buf, sizeof(buf), d->low);
        set_text(c->lo, buf);
        place(c->lo, bot + 2);
    }
}

// Shows the view the switch asks for, or the one that has entries.
static void views_refresh(void)
{
    const ui_weather_t *w = &g_ui.weather;
    const bool has[V_COUNT] = {w->n_hours > 0, w->n_days > 0};
    int v = s_view_sel;
    if (!has[v] && has[!v]) v = !v;
    for (int k = 0; k < V_COUNT; k++) ui_show(s_view[k], k == v);
    ui_show(s_fc, has[V_HOURS] || has[V_DAYS]);
    ui_show(s_seg, has[V_HOURS] && has[V_DAYS]);
    ui_segmented_set(s_seg, v);
}

static void view_cb(lv_event_t *e)
{
    s_view_sel = (int)(intptr_t)lv_event_get_user_data(e);
    views_refresh();
}

static void refresh(void)
{
    s_minute = now_minutes();
    if (!g_ui.weather.valid) return;  // the page is about to close (ui_set_weather -> ui_nav_layout)
    hero_refresh();
    details_refresh();
    hours_refresh();
    days_refresh();
    views_refresh();
}

// ---- page -----------------------------------------------------------------------------------
static lv_obj_t *column(lv_obj_t *view)
{
    lv_obj_t *col = ui_box(view);
    lv_obj_set_height(col, LV_PCT(100));
    return col;
}

static lv_obj_t *icon_box(lv_obj_t *parent)
{
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, FC_ICON, FC_ICON);
    return b;
}

static void forecast_build(lv_obj_t *body)
{
    s_fc = ui_card(body);
    lv_obj_set_size(s_fc, LV_PCT(100), FC_H);
    lv_obj_set_style_pad_ver(s_fc, UI_SP_M, 0);
    for (int v = 0; v < V_COUNT; v++) {
        s_view[v] = ui_box(s_fc);
        lv_obj_set_size(s_view[v], LV_PCT(100), LV_PCT(100));
    }

    // Hourly. The line first, so the dots sit on it.
    s_line = lv_line_create(s_view[V_HOURS]);
    lv_obj_set_style_line_width(s_line, 3, 0);
    lv_obj_set_style_line_color(s_line, UI_HEX(TK.sun), 0);
    lv_obj_set_style_line_rounded(s_line, true, 0);
    for (int i = 0; i < UI_WX_HOURS; i++) {
        hour_t *c = &s_hour[i];
        c->drawn = -1;
        c->col = column(s_view[V_HOURS]);
        c->label = ui_label(c->col, FT.label, TK.text2, "");
        place(c->label, 0);
        c->icon = icon_box(c->col);
        place(c->icon, ICON_Y);
        c->temp = ui_label(c->col, FT.heading, TK.text, "");
        c->dot = ui_dot(c->col, DOT, TK.sun);
        c->track = ui_rect(c->col, 0, 0, BAR_W, RAIN_MAX, TK.surface2, 4);
        place(c->track, RAIN_BASE - RAIN_MAX);
        c->bar = ui_rect(c->col, 0, 0, BAR_W, RAIN_MAX, TK.rain, 4);
        c->rain = ui_label(c->col, FT.caption, TK.text2, "");
        place(c->rain, RAIN_BASE + 2);
    }

    // 7 days.
    for (int i = 0; i < UI_WX_DAYS; i++) {
        day_t *c = &s_day[i];
        c->drawn = -1;
        c->col = column(s_view[V_DAYS]);
        c->label = ui_label(c->col, FT.label, TK.text2, "");
        place(c->label, 0);
        lv_obj_t *mid = ui_hbox(c->col, UI_SP_XS);
        place(mid, ICON_Y);
        c->icon = icon_box(mid);
        c->rain = ui_label(mid, FT.caption, TK.rain, "");
        // No track behind it: the low under the bar would sit on one.
        c->bar = ui_rect(c->col, 0, 0, BAR_W, BAR_W, TK.sun, UI_R_FULL);
        c->hi = ui_label(c->col, FT.heading, TK.text, "");
        c->lo = ui_label(c->col, FT.heading, TK.text2, "");
    }
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_hero_drawn = -1;
    lv_obj_set_flex_flow(body, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(body, UI_GAP, 0);

    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_WEATHER);
    s_updated = ui_label(actions, FT.label, TK.text2, "");
    static const char *const VIEWS[V_COUNT] = {"Hourly", "7 days"};
    s_seg = ui_segmented(actions, VIEWS, V_COUNT, s_view_sel, view_cb);
    lv_obj_set_width(s_seg, 232);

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

    forecast_build(body);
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

// The board fetches the forecast itself (no capability): shown once there is one.
static bool available(void) { return g_ui.weather.valid; }

const ui_page_t ui_page_weather = {
    .name = "Weather", .key = "weather", .glyph = UI_GLYPH_SUN, .identity = UI_ID_WEATHER,
    .setting = SET_TAB_WEATHER, .dock_rank = 10,
    .build = build, .event = event, .available = available,
};
