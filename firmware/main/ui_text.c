// Words and numbers for the screen (ui_text.h). No LVGL.
#include "ui_text.h"

#include <math.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "sdkconfig.h"
#include "ui_model.h"

int ui_degrees(float c)
{
    float t = g_ui.set.on[SET_FAHRENHEIT] ? c * 9 / 5 + 32 : c;
    return (int)(t + (t < 0 ? -0.5f : 0.5f));
}

const char *ui_temp_unit(void) { return g_ui.set.on[SET_FAHRENHEIT] ? "°F" : "°C"; }

void ui_degrees_text(char *buf, int n, float celsius)
{
    if (celsius > UI_WX_NONE / 2) snprintf(buf, n, "%d°", ui_degrees(celsius));
    else snprintf(buf, n, "%s", "\xE2\x80\x94");  // UI_DASH
}

int ui_wx_kind(int code)
{
    if (code < 0 || code > 99) return UI_WX_UNKNOWN;
    if (code <= 1) return UI_WX_CLEAR;
    if (code == 2) return UI_WX_PARTLY;
    if (code == 3) return UI_WX_CLOUDY;
    if (code <= 48) return UI_WX_FOG;
    if (code <= 57) return UI_WX_DRIZZLE;
    if (code <= 67) return UI_WX_RAIN;
    if (code <= 77) return UI_WX_SNOW;
    if (code <= 82) return UI_WX_RAIN;  // rain showers
    if (code <= 86) return UI_WX_SNOW;  // snow showers
    return UI_WX_STORM;
}

void ui_wx_temperature(char *buf, size_t n, float celsius)
{
    if (isfinite(celsius) && celsius > UI_WX_NONE / 2) snprintf(buf, n, "%d°", ui_degrees(celsius));
    else snprintf(buf, n, "%s", "\xE2\x80\x94");  // UI_DASH
}

const char *ui_wx_text(int kind)
{
    static const char *const en[8] = {"Clear", "Partly cloudy", "Cloudy", "Fog", "Drizzle", "Rain", "Snow", "Thunderstorm"};
    if (kind < 0 || kind > 7) return "\xE2\x80\x94";  // UI_DASH
    return en[kind];
}

const char *ui_weekday(int wday)
{
    static const char *const en[7] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
    if (wday < 0 || wday > 6) return "";
    return en[wday];
}

const char *ui_month(int mon)
{
    static const char *const en[12] = {"January", "February", "March", "April", "May", "June", "July",
                                       "August", "September", "October", "November", "December"};
    if (mon < 0 || mon > 11) return "";
    return en[mon];
}

int ui_date_wday(const struct tm *today, int month, int day)
{
    if (month < 1 || month > 12 || day < 1 || day > 31) return -1;
    bool passed = month - 1 < today->tm_mon || (month - 1 == today->tm_mon && day < today->tm_mday);
    struct tm tm = {.tm_year = today->tm_year + passed, .tm_mon = month - 1, .tm_mday = day, .tm_hour = 12,
                    .tm_isdst = -1};
    if (mktime(&tm) == (time_t)-1 || tm.tm_mon != month - 1) return -1;  // e.g. 31 April
    return tm.tm_wday;
}

void ui_time_text(char *buf, int n, int hour, int min, bool h24, const char **ampm)
{
    if (h24) {
        snprintf(buf, n, "%02d:%02d", hour, min);
        if (ampm) *ampm = NULL;
    } else {
        int h = hour % 12;
        snprintf(buf, n, "%d:%02d", h ? h : 12, min);
        if (ampm) *ampm = hour < 12 ? "AM" : "PM";
    }
}

bool ui_clock_format(char *buf, int n, const struct tm *tm, bool h24)
{
    if (!ui_clock_of(tm).set) {  // no SNTP yet
        snprintf(buf, n, "--:--");
        return false;
    }
    ui_time_text(buf, n, tm->tm_hour, tm->tm_min, h24, NULL);
    return true;
}

bool ui_clock_text(char *buf, int n, int *hour24)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (hour24) *hour24 = tm.tm_hour;
    return ui_clock_format(buf, n, &tm, g_ui.set.on[SET_CLOCK_24H]);
}

void ui_thousands(int v, char *buf, int n)
{
    char digits[16];
    snprintf(digits, sizeof(digits), "%d", v < 0 ? -v : v);
    int len = (int)strlen(digits), o = 0;
    if (v < 0 && o < n - 1) buf[o++] = '-';
    for (int i = 0; i < len && o < n - 1; i++) {
        if (i > 0 && (len - i) % 3 == 0 && o < n - 1) buf[o++] = ',';
        if (o < n - 1) buf[o++] = digits[i];
    }
    if (n > 0) buf[o] = '\0';
}

void ui_rate_text(float kbps, char *num, int n, const char **unit)
{
    if (!(kbps > 0)) kbps = 0;  // also NaN
    if (kbps < 1000) {
        snprintf(num, n, "%d", (int)(kbps + 0.5f));
        *unit = "kb/s";
    } else if (kbps < 100000) {
        snprintf(num, n, "%.1f", kbps / 1000.0f);
        *unit = "Mb/s";
    } else if (kbps < 999500) {
        snprintf(num, n, "%d", (int)(kbps / 1000.0f + 0.5f));
        *unit = "Mb/s";
    } else {
        snprintf(num, n, "%.1f", kbps / 1e6f > 999 ? 999.0f : kbps / 1e6f);
        *unit = "Gb/s";
    }
}

void ui_duration_text(char *buf, int n, int sec, bool short_form)
{
    if (sec < 0) sec = 0;
    int d = sec / 86400, h = sec / 3600 % 24, m = sec / 60 % 60;
    if (sec < 60) snprintf(buf, n, "%d s", sec);
    else if (sec < 3600) snprintf(buf, n, "%d min", sec / 60);
    else if (d == 0 && (short_form || m == 0)) snprintf(buf, n, "%d h", sec / 3600);
    else if (d == 0) snprintf(buf, n, "%d h %d min", h, m);
    else if (short_form || h == 0) snprintf(buf, n, "%d d", d);
    else snprintf(buf, n, "%d d %d h", d, h);
}

bool ui_night_hour(int h)
{
    int start = CONFIG_BUREAU_NIGHT_START, end = CONFIG_BUREAU_NIGHT_END;
    return start > end ? (h >= start || h < end) : (h >= start && h < end);  // usually spans midnight
}

bool ui_night_now(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (!ui_clock_of(&tm).set) return false;
    return ui_night_hour(tm.tm_hour);
}

time_t ui_night_next_change(time_t now)
{
    struct tm tm;
    localtime_r(&now, &tm);
    if (!ui_clock_of(&tm).set) return 0;
    bool night = ui_night_hour(tm.tm_hour);
    for (int i = 1; i <= 24; i++) {
        struct tm t = tm;
        t.tm_hour += i;
        t.tm_min = t.tm_sec = 0;
        t.tm_isdst = -1;
        time_t at = mktime(&t);
        if (ui_night_hour(t.tm_hour) != night) return at;
    }
    return 0;  // the night starts and ends at the same hour: it never changes
}

bool ui_morning_hour(int h) { return h >= g_ui.set.num[SETN_MORNING_START] && h < g_ui.set.num[SETN_MORNING_END]; }

bool ui_morning_now(void)
{
    if (!g_ui.set.on[SET_MORNING] || ui_night_now()) return false;
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    return ui_clock_of(&tm).set && ui_morning_hour(tm.tm_hour);
}

const char *ui_greeting(const struct tm *tm)
{
    int h = tm->tm_hour, wd = tm->tm_wday;  // 0 = Sunday
    if (h < 5) return "Still up?";
    if (wd == 1 && h < 12) return "New week, let's go";
    if (wd == 5 && h >= 12 && h < 18) return "Happy Friday";
    if ((wd == 6 || wd == 0) && h >= 8 && h < 18) return "Happy weekend";
    int part = h < 12 ? 0 : h < 18 ? 1 : h < 22 ? 2 : 3;
    static const char *const en[4] = {"Good morning", "Good afternoon", "Good evening", "Good night"};
    return en[part];
}

const char *ui_reason_text(const char *error)
{
    // The standard reasons in PROTOCOL.md ("action_result") are already readable English.
    return error ? error : "";
}

// Days since 1970-01-01 of a civil date (proleptic Gregorian, Howard Hinnant's algorithm).
static long days_from_civil(int y, int m, int d)
{
    y -= m <= 2;
    long era = (y >= 0 ? y : y - 399) / 400;
    long yoe = y - era * 400;
    long doy = (153L * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    long doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

ui_clock_t ui_clock_of(const struct tm *tm)
{
    ui_clock_t c = {0};
    if (!tm || tm->tm_year < 120) return c;  // the one rule: before 2020 the clock is not set (no SNTP yet)
    c.set = true;
    c.ymd = (tm->tm_year + 1900) * 10000 + (tm->tm_mon + 1) * 100 + tm->tm_mday;
    c.minutes = tm->tm_hour * 60 + tm->tm_min;
    c.wday = tm->tm_wday;
    return c;
}

ui_clock_t ui_clock_now(void)
{
    time_t t = time(NULL);
    struct tm tm;
    localtime_r(&t, &tm);
    return ui_clock_of(&tm);
}

int ui_countdown_days(const ui_countdown_t *e, const struct tm *now)
{
    if (!ui_clock_of(now).set || e->year < 2000 || e->month < 1 || e->month > 12 || e->day < 1 || e->day > 31)
        return e->days;
    long d = days_from_civil(e->year, e->month, e->day) - days_from_civil(now->tm_year + 1900, now->tm_mon + 1, now->tm_mday);
    return d < 0 || d > 100000 ? -1 : (int)d;
}

int ui_countdown_left(const ui_countdown_t *e)
{
    time_t t = time(NULL);
    struct tm tm;
    localtime_r(&t, &tm);
    return ui_countdown_days(e, &tm);
}

void ui_countdown_words(int days, char *buf, int n)
{
    if (days < 0) snprintf(buf, n, "%s", "\xE2\x80\x94");  // UI_DASH
    else if (days == 0) snprintf(buf, n, "%s", "Today");
    else if (days == 1) snprintf(buf, n, "%s", "Tomorrow");
    else snprintf(buf, n, "In %d days", days);
}

void ui_to_buy_text(int left, char *buf, int n)
{
    if (left > 0) snprintf(buf, n, "%d to buy", left);
    else snprintf(buf, n, "Nothing to buy");
}
