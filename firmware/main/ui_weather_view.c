#include "ui_weather_view.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

#include "ui_text.h"

#define DASH "\xE2\x80\x94"

ui_wx_clock_t ui_wx_clock(const struct tm *tm)
{
    ui_wx_clock_t c = {0};
    if (!tm || tm->tm_year < 120) return c;
    c.set = true;
    c.ymd = (tm->tm_year + 1900) * 10000 + (tm->tm_mon + 1) * 100 + tm->tm_mday;
    c.minutes = tm->tm_hour * 60 + tm->tm_min;
    c.wday = tm->tm_wday;
    return c;
}

ui_wx_clock_t ui_wx_clock_now(void)
{
    time_t t = time(NULL);
    struct tm tm;
    localtime_r(&t, &tm);
    return ui_wx_clock(&tm);
}

void ui_wx_time_text(int minutes, bool h24, char *buf, int n, const char **ampm)
{
    int h = minutes / 60, m = minutes % 60;
    if (h24) {
        snprintf(buf, n, "%02d:%02d", h, m);
        *ampm = NULL;
    } else {
        snprintf(buf, n, "%d:%02d", h % 12 ? h % 12 : 12, m);
        *ampm = h < 12 ? "AM" : "PM";
    }
}

// One day's figures, from the top-level fields (the first day) or an entry of the week.
typedef struct {
    float high, low, uv, rain_mm;
    int rain_pct, sunrise, sunset;
} day_t;

static float known_or_none(float t) { return isfinite(t) ? t : UI_WX_NONE; }

static day_t day_of(const ui_weather_t *w, int i)
{
    if (i == 0) {
        return (day_t){.high = known_or_none(w->high), .low = known_or_none(w->low), .uv = w->uv, .rain_mm = w->rain_mm,
                       .rain_pct = w->rain_pct, .sunrise = w->sunrise, .sunset = w->sunset};
    }
    const ui_weather_day_t *d = &w->days[i];
    return (day_t){.high = d->high, .low = d->low, .uv = d->uv, .rain_mm = d->rain_mm, .rain_pct = d->rain_pct,
                   .sunrise = d->sunrise, .sunset = d->sunset};
}

// The next day's sunrise, or -1.
static int sunrise_after(const ui_weather_t *w, int i)
{
    if (i == 0) return w->sunrise_next >= 0 ? w->sunrise_next : (w->n_days > 1 ? w->days[1].sunrise : -1);
    return i + 1 < w->n_days ? w->days[i + 1].sunrise : -1;
}

static const char *uv_level(int uv)
{
    return uv <= 2 ? "Low" : uv <= 5 ? "Moderate" : uv <= 7 ? "High" : uv <= 10 ? "Very high" : "Extreme";
}

static bool dated(const ui_weather_t *w, const ui_wx_clock_t *c) { return c->set && w->date > 0; }

// Which entry is today: 0 is the first day (the top-level fields), k > 0 is days[k]; -1 when the
// forecast has no entry for today's date. Without a clock (or dates) the first is today.
static int today_index(const ui_weather_t *w, const ui_wx_clock_t *c)
{
    if (!dated(w, c) || c->ymd == w->date) return 0;
    for (int k = 1; k < w->n_days; k++) {
        if (w->days[k].date == c->ymd) return k;
    }
    return -1;
}

static void details(const ui_weather_t *w, bool imperial, bool h24, int minutes, int today, ui_wx_view_t *v)
{
    ui_wx_detail_t *d = v->d;
    snprintf(d[UI_WXD_FEELS].caption, sizeof(d[0].caption), "FEELS LIKE");
    snprintf(d[UI_WXD_HUMIDITY].caption, sizeof(d[0].caption), "HUMIDITY");
    snprintf(d[UI_WXD_WIND].caption, sizeof(d[0].caption), "WIND");
    snprintf(d[UI_WXD_RAIN].caption, sizeof(d[0].caption), "RAIN TODAY");
    snprintf(d[UI_WXD_UV].caption, sizeof(d[0].caption), "UV INDEX");
    snprintf(d[UI_WXD_SUN].caption, sizeof(d[0].caption), "SUNSET");

    if (w->feels > UI_WX_NONE / 2) snprintf(d[UI_WXD_FEELS].value, sizeof(d[0].value), "%d°", ui_degrees(w->feels));
    if (w->humidity >= 0) {
        snprintf(d[UI_WXD_HUMIDITY].value, sizeof(d[0].value), "%d", w->humidity);
        snprintf(d[UI_WXD_HUMIDITY].unit, sizeof(d[0].unit), "%%");
    }
    if (w->wind_kmh >= 0) {
        static const char *const DIR[8] = {"N", "NE", "E", "SE", "S", "SW", "W", "NW"};
        float speed = imperial ? w->wind_kmh * 0.621371f : w->wind_kmh;
        const char *unit = imperial ? "mph" : "km/h";
        snprintf(d[UI_WXD_WIND].value, sizeof(d[0].value), "%d", (int)(speed + 0.5f));
        // Where it comes from; a calm air has no direction worth naming.
        if (w->wind_dir >= 0 && w->wind_kmh >= 1)
            snprintf(d[UI_WXD_WIND].unit, sizeof(d[0].unit), "%s %s", unit, DIR[((w->wind_dir + 22) / 45) % 8]);
        else snprintf(d[UI_WXD_WIND].unit, sizeof(d[0].unit), "%s", unit);
    }

    // The rest is today's, from today's entry: none after the forecast's last day.
    if (today >= 0) {
        const day_t t = day_of(w, today);
        // Rain: the day's highest chance, with how much is expected when there is any.
        char amount[16] = "";
        if (t.rain_mm >= 0.05f) {
            if (imperial) snprintf(amount, sizeof(amount), "%.2f in", t.rain_mm / 25.4f);
            else snprintf(amount, sizeof(amount), "%.1f mm", t.rain_mm);
        }
        ui_wx_detail_t *r = &d[UI_WXD_RAIN];
        if (t.rain_pct >= 0) {
            snprintf(r->value, sizeof(r->value), "%d", t.rain_pct);
            if (*amount) snprintf(r->unit, sizeof(r->unit), "%% · %s", amount);
            else snprintf(r->unit, sizeof(r->unit), "%%");
        } else if (t.rain_mm >= 0) {
            snprintf(r->value, sizeof(r->value), imperial ? "%.2f" : "%.1f", imperial ? t.rain_mm / 25.4f : t.rain_mm);
            snprintf(r->unit, sizeof(r->unit), "%s", imperial ? "in" : "mm");
        }
        if (t.uv >= 0) {
            int uv = (int)(t.uv + 0.5f);
            ui_wx_detail_t *u = &d[UI_WXD_UV];
            snprintf(u->value, sizeof(u->value), "%d", uv);
            snprintf(u->unit, sizeof(u->unit), "%s", uv_level(uv));
            u->tone = uv >= 8 ? UI_WX_TONE_HOT : uv >= 6 ? UI_WX_TONE_WARN : UI_WX_TONE_PLAIN;
        }
        // The next sun event: before sunrise, today's sunrise; then today's sunset; after it, the
        // next sunrise. Without a clock, as of when the reading was taken.
        int now = minutes >= 0 ? minutes : w->updated;
        int at = t.sunset;
        const char *cap = "SUNSET";
        if (now >= 0 && t.sunrise >= 0 && now < t.sunrise) {
            at = t.sunrise;
            cap = "SUNRISE";
        } else if (now >= 0 && t.sunset >= 0 && now >= t.sunset) {
            at = sunrise_after(w, today);
            cap = "SUNRISE";
        }
        snprintf(d[UI_WXD_SUN].caption, sizeof(d[0].caption), "%s", cap);
        if (at >= 0) {
            const char *ampm;
            ui_wx_time_text(at, h24, d[UI_WXD_SUN].value, sizeof(d[0].value), &ampm);
            snprintf(d[UI_WXD_SUN].unit, sizeof(d[0].unit), "%s", ampm ? ampm : "");
        }
    }
    v->any_detail = false;
    for (int i = 0; i < UI_WXD_COUNT; i++) v->any_detail |= d[i].value[0] != 0;
}

void ui_weather_view(const ui_weather_t *w, const ui_wx_clock_t *clock, bool imperial, bool h24, ui_wx_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->clock = *clock;
    v->h24 = h24;
    v->hour_now = -1;
    v->kind = w->code >= 0 ? ui_wx_kind(w->code) : UI_WX_UNKNOWN;
    v->cond_known = v->kind != UI_WX_UNKNOWN;
    snprintf(v->cond, sizeof(v->cond), "%s", v->cond_known ? ui_wx_text(v->kind) : DASH);
    ui_degrees_text(v->temp, sizeof(v->temp), w->temp);
    v->is_day = w->is_day;

    const int today = today_index(w, clock);
    v->today_known = today >= 0;
    day_t t = today >= 0 ? day_of(w, today) : (day_t){.high = UI_WX_NONE, .low = UI_WX_NONE};
    ui_wx_temperature(v->high, sizeof(v->high), t.high);
    ui_wx_temperature(v->low, sizeof(v->low), t.low);
    v->range_known = t.high > UI_WX_NONE / 2 || t.low > UI_WX_NONE / 2;
    details(w, imperial, h24, clock->set ? clock->minutes : -1, today, v);

    // Hours: "Now" is the latest entry not after the current hour; earlier ones are gone.
    v->hour_n = w->n_hours;
    if (dated(w, clock) && w->n_hours > 0) {
        const long cur = (long)clock->ymd * 100 + clock->minutes / 60;
        for (int i = 0; i < w->n_hours; i++) {
            const ui_weather_hour_t *h = &w->hours[i];
            if (h->date > 0 && (long)h->date * 100 + h->hour <= cur) v->hour_now = i;
        }
        if (v->hour_now > 0) v->hour_first = v->hour_now;
        v->hour_n = w->n_hours - v->hour_first;
    } else if (w->n_hours > 0) {
        v->hour_now = 0;  // no clock: the first
    }

    // Days: from today on (an entry dated before it is over). One without a date stays.
    v->day_n = w->n_days;
    if (dated(w, clock)) {
        while (v->day_first < w->n_days && w->days[v->day_first].date > 0 && w->days[v->day_first].date < clock->ymd) v->day_first++;
        v->day_n = w->n_days - v->day_first;
    }
}

void ui_weather_view_now(const ui_model_t *m, ui_wx_view_t *v)
{
    ui_wx_clock_t c = ui_wx_clock_now();
    ui_weather_view(&m->weather, &c, m->set.on[SET_FAHRENHEIT], m->set.on[SET_CLOCK_24H], v);
}

void ui_wx_hour_label(const ui_wx_view_t *v, const ui_weather_t *w, int i, char *buf, int n)
{
    const ui_weather_hour_t *h = &w->hours[i];
    if (i == v->hour_now) snprintf(buf, n, "Now");
    else if (v->h24) snprintf(buf, n, "%02d:00", h->hour);
    else snprintf(buf, n, "%d %s", h->hour % 12 ? h->hour % 12 : 12, h->hour < 12 ? "AM" : "PM");
}

bool ui_wx_day_is_today(const ui_wx_view_t *v, const ui_weather_t *w, int i)
{
    if (!dated(w, &v->clock)) return i == 0;
    return w->days[i].date == v->clock.ymd;
}

void ui_wx_day_label(const ui_wx_view_t *v, const ui_weather_t *w, int i, char *buf, int n)
{
    if (ui_wx_day_is_today(v, w, i)) snprintf(buf, n, "Today");
    else snprintf(buf, n, "%.3s", ui_weekday(w->days[i].wday));
}
