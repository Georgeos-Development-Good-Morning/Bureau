// The weather view: what the forecast says about today, from the forecast and the clock.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_weather_view.c). The forecast is
// fetched every 15 minutes and believed for two hours, so its first day may already be yesterday
// when midnight has passed. Given the forecast, the clock and the units, the view picks today's
// entry by date, the hourly entry that is "now", the next sun event, and writes the texts, so
// Home's tile, Standby, the Weather page and "All apps" cannot disagree. Unknown is "—",
// never a number from another day. While the clock is not set the first entry is today and
// the first hour is "Now".
#pragma once

#include <stdbool.h>
#include <time.h>

#include "ui_model.h"
#include "ui_text.h"

// The clock: the local date as yyyymmdd, minutes after midnight, weekday. !set: no clock yet.
typedef struct {
    bool set;
    int ymd, minutes, wday;
} ui_wx_clock_t;
ui_wx_clock_t ui_wx_clock(const struct tm *tm);
ui_wx_clock_t ui_wx_clock_now(void);

// The six details of the Weather page, in the order they are shown.
enum { UI_WXD_FEELS, UI_WXD_HUMIDITY, UI_WXD_WIND, UI_WXD_RAIN, UI_WXD_UV, UI_WXD_SUN, UI_WXD_COUNT };
enum { UI_WX_TONE_PLAIN, UI_WX_TONE_WARN, UI_WX_TONE_HOT };
typedef struct {
    char caption[12];  // "FEELS LIKE" .. "SUNSET" / "SUNRISE"
    char value[16];    // "" = unknown (shown as a dash)
    char unit[40];     // "%", "km/h NE", "AM", "Moderate"
    int tone;          // UI_WX_TONE_*
} ui_wx_detail_t;

typedef struct {
    // Now (the current reading).
    int kind;           // UI_WX_* kind, UI_WX_UNKNOWN when the forecast left the conditions out
    bool cond_known;
    char cond[24];      // "Snow"; "—" when unknown
    char temp[16];      // "-3°"
    bool is_day;
    // Today.
    bool today_known;   // an entry for today exists (false: after the forecast's last day)
    bool range_known;   // high or low known
    char high[16], low[16];  // "1°"; "—" when unknown
    ui_wx_detail_t d[UI_WXD_COUNT];
    bool any_detail;    // something to show besides "Now"
    // The hourly entries to show are hours[hour_first .. hour_first + hour_n); hour_now is the
    // index of the one called "Now", -1 when none is (every entry is still ahead).
    int hour_first, hour_n, hour_now;
    // The daily entries to show: days[day_first .. day_first + day_n), today's among them.
    int day_first, day_n;
    // For the labels.
    bool h24;
    ui_wx_clock_t clock;
} ui_wx_view_t;

// `imperial`: Fahrenheit and miles (the temperatures also follow ui_degrees); `h24`: 24-hour clock.
void ui_weather_view(const ui_weather_t *w, const ui_wx_clock_t *clock, bool imperial, bool h24, ui_wx_view_t *v);
// The same for the model now: its forecast, the board's clock and Settings' units.
void ui_weather_view_now(const ui_model_t *m, ui_wx_view_t *v);

// "Now", "13:00" / "1 PM" for hourly entry i; whether daily entry i is today; its label ("Today", "Sun").
void ui_wx_hour_label(const ui_wx_view_t *v, const ui_weather_t *w, int i, char *buf, int n);
bool ui_wx_day_is_today(const ui_wx_view_t *v, const ui_weather_t *w, int i);
void ui_wx_day_label(const ui_wx_view_t *v, const ui_weather_t *w, int i, char *buf, int n);
// "7:10" or "07:10", and "AM" / "PM" in *ampm (NULL in 24 h), for minutes after midnight.
void ui_wx_time_text(int minutes, bool h24, char *buf, int n, const char **ampm);
