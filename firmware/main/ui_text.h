// Words and numbers for the screen: the formatters and the clock rules the pages share.
//
// No LVGL in here, so the host tests can drive it (firmware/tests/test_agents.c). Each has a
// pure core taking the time or value it works from (ui_clock_format, ui_night_hour, ...)
// and, where it reads the clock, a thin wrapper that asks the C library.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <time.h>

#include "ui_types.h"

struct tm;

// A temperature in whole degrees in the unit chosen in Settings, and that unit.
int ui_degrees(float celsius);
const char *ui_temp_unit(void);
// "12°" in that unit; "—" for UI_WX_NONE (the forecast left it out).
void ui_degrees_text(char *buf, int n, float celsius);
// English names; "" when out of range. wday 0 = Sunday, mon 0-11.
const char *ui_weekday(int wday);
const char *ui_month(int mon);
// The weekday (0 = Sunday) of the next month/day from `today` on: this year's date, or next
// year's once it has passed. Worked out at noon, so a daylight-saving change cannot move it to
// another day. -1 when month/day is not a date.
int ui_date_wday(const struct tm *today, int month, int day);

// A time of day: "09:41" in 24 h; "9:41" in 12 h with *ampm "AM" / "PM" (NULL in 24 h; `ampm`
// may be NULL). Every clock time the board shows is written by this.
void ui_time_text(char *buf, int n, int hour, int min, bool h24, const char **ampm);
// "9:41" / "21:41" (no AM/PM) for that time, in 24 h or 12 h; false while the clock is not set
// (then "--:--").
bool ui_clock_format(char *buf, int n, const struct tm *tm, bool h24);
// The same for now, in the format chosen in Settings; *hour24 gets the hour either way.
bool ui_clock_text(char *buf, int n, int *hour24);

// The weather's kind from its WMO code (UI_WX_UNKNOWN out of range), its words ("Snow"; "—"
// when unknown), and a temperature as "12°" in the chosen unit, "—" when left out or not finite.
enum { UI_WX_CLEAR, UI_WX_PARTLY, UI_WX_CLOUDY, UI_WX_FOG, UI_WX_DRIZZLE, UI_WX_RAIN, UI_WX_SNOW, UI_WX_STORM, UI_WX_UNKNOWN };
int ui_wx_kind(int wmo_code);
const char *ui_wx_text(int kind);
void ui_wx_temperature(char *buf, size_t n, float celsius);

// A whole number with thousands grouped: "1,284".
void ui_thousands(int v, char *buf, int n);
// A network rate: the number and its unit ("2.3", "Mb/s"). Negative / NaN reads 0 kb/s.
void ui_rate_text(float kbps, char *num, int n, const char **unit);
// "2 h 10 min" / "3 min" / "12 s". `short_form` drops the minutes after hours ("2 h"); days
// show as "3 d".
void ui_duration_text(char *buf, int n, int seconds, bool short_form);

// The night hours from menuconfig (CONFIG_BUREAU_NIGHT_START..END), usually spanning midnight.
bool ui_night_hour(int hour);
// ...and the clock is set.
bool ui_night_now(void);
// When the night hours next start or end, on the hour; 0 before the clock is set.
time_t ui_night_next_change(time_t now);
// Standby's morning summary is due: SET_MORNING, the clock is set, between SETN_MORNING_START and
// SETN_MORNING_END (settings.h), and not during the night hours (the night face wins).
bool ui_morning_hour(int hour);
bool ui_morning_now(void);

// The Home clock's greeting for that local time ("Good morning", "Happy Friday", ...).
const char *ui_greeting(const struct tm *tm);
// A failure reason from `action_result`, shown as sent. NULL becomes "".
const char *ui_reason_text(const char *error);

// The board's clock: the local date as yyyymmdd, minutes after midnight, weekday. !set: no clock yet.
// `.set` is the one test of "the clock is set" (tm may be NULL: not set).
typedef struct {
    bool set;
    int ymd, minutes, wday;
} ui_clock_t;
ui_clock_t ui_clock_of(const struct tm *tm);
ui_clock_t ui_clock_now(void);

// Days from `now` to a countdown's date: counted from the date when the board's clock is set (`now`
// is set: ui_clock_of(now).set) and the event came with a full date, else the days the computer
// sent (< 0: unknown). An event whose date has passed is -1 (unknown), not a negative number.
// So "Today" and "Tomorrow" turn over at the board's midnight, not at the next message.
int ui_countdown_days(const ui_countdown_t *e, const struct tm *now);
// The same for the clock now (the board's own, or no clock when it isn't set).
int ui_countdown_left(const ui_countdown_t *e);
// "Today", "Tomorrow", "In 5 days"; "—" for unknown.
void ui_countdown_words(int days, char *buf, int n);

// The shopping list's open items as the Shopping page words them: "7 to buy", "Nothing to buy".
void ui_to_buy_text(int left, char *buf, int n);
