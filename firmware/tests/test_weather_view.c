// Tests for the weather view (main/ui_weather_view.c): which entry is today, which hour is "Now",
// the next sun event and the texts, from a forecast and a clock. No LVGL. Run by build.sh.
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_model.h"
#include "ui_weather_view.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

ui_model_t g_ui;
uint32_t ui_model_now(void) { return 0; }

static ui_clock_t clk(int ymd, int h, int m, int wday)
{
    return (ui_clock_t){.set = true, .ymd = ymd, .minutes = h * 60 + m, .wday = wday};
}

// Fetched on Saturday 28 November 2026 at 16:30: every third hour from 16:00, seven days.
static ui_weather_t forecast(void)
{
    ui_weather_t w;
    memset(&w, 0, sizeof(w));
    w.valid = true;
    w.temp = 3.8f;
    w.code = 3;
    w.is_day = false;
    w.feels = 1.3f;
    w.humidity = 94;
    w.wind_kmh = 6.5f;
    w.wind_dir = 265;
    w.updated = 16 * 60 + 30;
    w.date = 20261128;
    w.high = 4.4f;
    w.low = 1.1f;
    w.uv = 0.3f;
    w.rain_mm = 3.7f;
    w.rain_pct = 87;
    w.sunrise = 7 * 60 + 10;
    w.sunset = 16 * 60 + 13;
    w.sunrise_next = 7 * 60 + 11;
    static const float HI[7] = {4.4f, 7.2f, 8.0f, 2.3f, 4.6f, 10.5f, 10.4f};
    static const float LO[7] = {1.1f, 1.4f, 0.5f, -0.7f, 0.0f, 1.9f, 3.1f};
    static const float UV[7] = {0.3f, 1.95f, 0.2f, 2.0f, 1.75f, 1.3f, 1.7f};
    static const float MM[7] = {3.7f, 0.7f, 21.15f, 0, 0, 2.1f, 2.5f};
    static const int PCT[7] = {87, 52, 100, 0, 0, 22, 49};
    static const int DATE[7] = {20261128, 20261129, 20261130, 20261201, 20261202, 20261203, 20261204};
    w.n_days = 7;
    for (int i = 0; i < 7; i++) {
        w.days[i] = (ui_weather_day_t){.date = DATE[i], .wday = (int8_t)((6 + i) % 7), .rain_pct = (int8_t)PCT[i], .code = 3,
                                       .high = HI[i], .low = LO[i], .uv = UV[i], .rain_mm = MM[i],
                                       .sunrise = 7 * 60 + 10 + i, .sunset = 16 * 60 + 13 - i / 2};
    }
    w.n_hours = 8;
    for (int k = 0; k < 8; k++) {
        int abs = 16 + 3 * k;
        w.hours[k] = (ui_weather_hour_t){.date = 20261128 + abs / 24, .hour = (int8_t)(abs % 24), .rain_pct = 10, .code = 3,
                                         .is_day = false, .temp = 4.0f - k};
    }
    return w;
}

static void test_same_day(void)
{
    ui_weather_t w = forecast();
    ui_clock_t c = clk(20261128, 16, 45, 6);
    ui_wx_view_t v;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.temp, "4°");
    STR(v.cond, "Cloudy");
    CHECK(v.cond_known && v.today_known && v.range_known);
    STR(v.high, "4°");
    STR(v.low, "1°");
    STR(v.d[UI_WXD_FEELS].value, "1°");
    STR(v.d[UI_WXD_HUMIDITY].value, "94");
    STR(v.d[UI_WXD_WIND].value, "7");
    STR(v.d[UI_WXD_WIND].unit, "km/h W");
    STR(v.d[UI_WXD_RAIN].value, "87");
    STR(v.d[UI_WXD_RAIN].unit, "% · 3.7 mm");
    STR(v.d[UI_WXD_UV].value, "0");
    STR(v.d[UI_WXD_UV].unit, "Low");
    // After today's sunset the next event is tomorrow's sunrise.
    STR(v.d[UI_WXD_SUN].caption, "SUNRISE");
    STR(v.d[UI_WXD_SUN].value, "07:11");
    CHECK(v.any_detail);
    CHECK(v.hour_first == 0 && v.hour_now == 0 && v.hour_n == 8);
    CHECK(v.day_first == 0 && v.day_n == 7);
    char b[16];
    ui_wx_hour_label(&v, 0, b, sizeof(b));
    STR(b, "Now");
    ui_wx_hour_label(&v, 1, b, sizeof(b));
    STR(b, "19:00");
    CHECK(ui_wx_day_is_today(&v, 0) && !ui_wx_day_is_today(&v, 1));
    ui_wx_day_label(&v, 0, b, sizeof(b));
    STR(b, "Today");
    ui_wx_day_label(&v, 1, b, sizeof(b));
    STR(b, "Sun");

    // Morning: the sun event is today's sunrise, then the sunset; 12-hour clock.
    c = clk(20261128, 6, 0, 6);
    ui_weather_view(&w, &c, false, false, &v);
    STR(v.d[UI_WXD_SUN].caption, "SUNRISE");
    STR(v.d[UI_WXD_SUN].value, "7:10");
    STR(v.d[UI_WXD_SUN].unit, "AM");
    c = clk(20261128, 12, 0, 6);
    ui_weather_view(&w, &c, false, false, &v);
    STR(v.d[UI_WXD_SUN].caption, "SUNSET");
    STR(v.d[UI_WXD_SUN].value, "4:13");
    STR(v.d[UI_WXD_SUN].unit, "PM");
    ui_wx_hour_label(&v, 1, b, sizeof(b));
    STR(b, "7 PM");
    // Imperial units.
    ui_weather_view(&w, &c, true, true, &v);
    STR(v.d[UI_WXD_WIND].unit, "mph W");
    STR(v.d[UI_WXD_RAIN].unit, "% · 0.15 in");
}

static void test_after_midnight(void)
{
    ui_weather_t w = forecast();
    // 00:20 on Sunday 29 November: the forecast still starts yesterday.
    ui_clock_t c = clk(20261129, 0, 20, 0);
    ui_wx_view_t v;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.high, "7°");  // Sunday's, not Saturday's 4°
    STR(v.low, "1°");
    STR(v.d[UI_WXD_RAIN].value, "52");
    STR(v.d[UI_WXD_RAIN].unit, "% · 0.7 mm");
    STR(v.d[UI_WXD_UV].value, "2");
    // Before Sunday's sunrise: Sunday's sunrise.
    STR(v.d[UI_WXD_SUN].caption, "SUNRISE");
    STR(v.d[UI_WXD_SUN].value, "07:11");
    // The week starts today (Sunday); Saturday is gone.
    CHECK(v.day_first == 1 && v.day_n == 6);
    char b[16];
    CHECK(!ui_wx_day_is_today(&v, 0) && ui_wx_day_is_today(&v, 1));
    ui_wx_day_label(&v, 1, b, sizeof(b));
    STR(b, "Today");
    // The hours: 22:00 Saturday is the latest not after 00:20 Sunday: "Now", the one before is gone.
    CHECK(v.hour_now == 2 && v.hour_first == 2 && v.hour_n == 6);
    ui_wx_hour_label(&v, 2, b, sizeof(b));
    STR(b, "Now");
    ui_wx_hour_label(&v, 3, b, sizeof(b));
    STR(b, "01:00");

    // Two days on: Monday. Its figures, and the sunrise after sunset is Tuesday's.
    c = clk(20261130, 17, 0, 1);
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.high, "8°");
    STR(v.low, "1°");  // 0.5 rounds away from zero
    STR(v.d[UI_WXD_RAIN].value, "100");
    STR(v.d[UI_WXD_RAIN].unit, "% · 21.1 mm");
    STR(v.d[UI_WXD_SUN].caption, "SUNRISE");
    STR(v.d[UI_WXD_SUN].value, "07:13");
    CHECK(v.day_first == 2 && v.day_n == 5);
    // The clock is a day past the last: nothing of today is known, and nothing is old news.
    c = clk(20261205, 8, 0, 6);
    ui_weather_view(&w, &c, false, true, &v);
    CHECK(!v.today_known && !v.range_known);
    STR(v.high, "\xE2\x80\x94");
    STR(v.low, "\xE2\x80\x94");
    STR(v.d[UI_WXD_RAIN].value, "");
    STR(v.d[UI_WXD_UV].value, "");
    STR(v.d[UI_WXD_SUN].value, "");
    CHECK(v.day_n == 0);
    CHECK(v.hour_now == 7 && v.hour_first == 7 && v.hour_n == 1);  // the last entry is still the latest not after it
    STR(v.d[UI_WXD_HUMIDITY].value, "94");  // the current reading is the current reading
}

static void test_no_clock(void)
{
    ui_weather_t w = forecast();
    ui_clock_t c = {0};
    ui_wx_view_t v;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.high, "4°");
    CHECK(v.hour_now == 0 && v.hour_first == 0 && v.hour_n == 8 && v.day_first == 0 && v.day_n == 7);
    char b[16];
    CHECK(ui_wx_day_is_today(&v, 0) && !ui_wx_day_is_today(&v, 3));
    ui_wx_day_label(&v, 0, b, sizeof(b));
    STR(b, "Today");
    // The sun event as of when the reading was taken (16:30: after sunset).
    STR(v.d[UI_WXD_SUN].caption, "SUNRISE");
    STR(v.d[UI_WXD_SUN].value, "07:11");
    // A forecast without dates: the clock cannot place it, so the first is today.
    w.date = 0;
    c = clk(20261203, 8, 0, 4);
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.high, "4°");
    CHECK(v.day_first == 0 && v.hour_now == 0);
    // Every hour still ahead of the clock: nothing is "Now".
    w = forecast();
    c = clk(20261128, 9, 0, 6);
    ui_weather_view(&w, &c, false, true, &v);
    CHECK(v.hour_now == -1 && v.hour_first == 0 && v.hour_n == 8);
}

static void test_unknown(void)
{
    ui_weather_t w;
    memset(&w, 0, sizeof(w));
    w.valid = true;
    w.temp = -12.5f;
    w.code = -1;
    w.is_day = true;
    w.high = w.low = NAN;
    w.feels = UI_WX_NONE;
    w.humidity = -1;
    w.wind_kmh = -1;
    w.wind_dir = -1;
    w.uv = -1;
    w.rain_mm = -1;
    w.rain_pct = -1;
    w.sunrise = w.sunset = w.sunrise_next = w.updated = -1;
    ui_clock_t c = clk(20261128, 9, 0, 6);
    ui_wx_view_t v;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.temp, "-13°");
    STR(v.cond, "\xE2\x80\x94");
    CHECK(!v.cond_known && v.kind == UI_WX_UNKNOWN);
    CHECK(!v.range_known && !v.any_detail);
    STR(v.high, "\xE2\x80\x94");
    for (int i = 0; i < UI_WXD_COUNT; i++) STR(v.d[i].value, "");
    CHECK(v.hour_n == 0 && v.day_n == 0);
    // Rain known only as an amount.
    w.rain_mm = 2.0f;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.d[UI_WXD_RAIN].value, "2.0");
    STR(v.d[UI_WXD_RAIN].unit, "mm");
    // A dark sky shows a high UV in a loud tone.
    w.uv = 9.4f;
    ui_weather_view(&w, &c, false, true, &v);
    STR(v.d[UI_WXD_UV].unit, "Very high");
    CHECK(v.d[UI_WXD_UV].tone == UI_WX_TONE_HOT);
    w.uv = 6.2f;
    ui_weather_view(&w, &c, false, true, &v);
    CHECK(v.d[UI_WXD_UV].tone == UI_WX_TONE_WARN);
    // The clock helper.
    struct tm tm;
    memset(&tm, 0, sizeof(tm));
    CHECK(!ui_clock_of(&tm).set);
    tm.tm_year = 2026 - 1900;
    tm.tm_mon = 10;
    tm.tm_mday = 28;
    tm.tm_hour = 16;
    tm.tm_min = 30;
    tm.tm_wday = 6;
    c = ui_clock_of(&tm);
    CHECK(c.set && c.ymd == 20261128 && c.minutes == 990 && c.wday == 6);
}

// "All apps": the temperature and the conditions, from the same view as Home and the page.
static void test_line(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    char b[48];
    ui_weather_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "") == 0);  // no forecast: nothing said
    g_ui.weather.valid = true;
    g_ui.weather.temp = -3.4f;
    g_ui.weather.code = 73;
    ui_weather_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "-3\xC2\xB0 Snow") == 0);
    g_ui.weather.code = -1;  // unknown conditions: the temperature alone, no dash after it
    ui_weather_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "-3\xC2\xB0") == 0);
}

int main(void)
{
    test_same_day();
    test_after_midnight();
    test_no_clock();
    test_unknown();
    test_line();
    printf("weather_view: %d checks passed\n", checks);
    return 0;
}
