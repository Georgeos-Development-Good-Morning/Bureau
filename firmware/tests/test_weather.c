// Tests for weather_parse() (main/weather.c): Open-Meteo's forecast answer, a reply with
// only the current temperature, and hostile or broken input. Run by build.sh.
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "weather.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static bool parse(const char *json, ui_weather_t *w) { return weather_parse(json, strlen(json), w); }

// An answer shaped like the one the board asks for (Montréal, 28 Nov 2026, 16:30): 24 hours
// from 16:00, seven days from today. `hourly` / `daily` replace those parts when given.
static char *answer(const char *hourly, const char *daily)
{
    static char buf[8192];
    char times[1024] = "", temps[512] = "", codes[256] = "", rain[256] = "", day[256] = "";
    for (int i = 0; i < 24; i++) {
        int h = (16 + i) % 24, d = 28 + (16 + i) / 24;
        char t[32];
        snprintf(t, sizeof(t), "%s\"2026-11-%02dT%02d:00\"", i ? "," : "", d, h);
        strcat(times, t);
        snprintf(t, sizeof(t), "%s%.1f", i ? "," : "", 4.0 - i * 0.2);
        strcat(temps, t);
        snprintf(t, sizeof(t), "%s%d", i ? "," : "", i < 12 ? 3 : 61);
        strcat(codes, t);
        snprintf(t, sizeof(t), "%s%d", i ? "," : "", i * 4);
        strcat(rain, t);
        snprintf(t, sizeof(t), "%s%d", i ? "," : "", h >= 7 && h < 16);
        strcat(day, t);
    }
    char hourly_buf[3072];
    if (!hourly) {
        snprintf(hourly_buf, sizeof(hourly_buf),
                 "{\"time\":[%s],\"temperature_2m\":[%s],\"weather_code\":[%s],"
                 "\"precipitation_probability\":[%s],\"is_day\":[%s]}",
                 times, temps, codes, rain, day);
        hourly = hourly_buf;
    }
    if (!daily) {
        daily = "{\"time\":[\"2026-11-28\",\"2026-11-29\",\"2026-11-30\",\"2026-12-01\",\"2026-12-02\","
                "\"2026-12-03\",\"2026-12-04\"],"
                "\"weather_code\":[71,51,63,3,3,53,61],"
                "\"temperature_2m_max\":[4.4,7.2,8.0,2.3,4.6,10.5,10.4],"
                "\"temperature_2m_min\":[1.1,1.4,0.5,-0.7,0.0,1.9,3.1],"
                "\"precipitation_probability_max\":[87,52,100,0,0,22,49],"
                "\"precipitation_sum\":[3.70,0.70,21.15,0.00,0.00,2.10,2.50],"
                "\"uv_index_max\":[0.30,1.95,0.20,2.00,1.75,1.30,1.70],"
                "\"sunrise\":[\"2026-11-28T07:10\",\"2026-11-29T07:11\",\"2026-11-30T07:12\",\"2026-12-01T07:14\","
                "\"2026-12-02T07:15\",\"2026-12-03T07:16\",\"2026-12-04T07:17\"],"
                "\"sunset\":[\"2026-11-28T16:13\",\"2026-11-29T16:13\",\"2026-11-30T16:12\",\"2026-12-01T16:12\","
                "\"2026-12-02T16:12\",\"2026-12-03T16:11\",\"2026-12-04T16:11\"]}";
    }
    snprintf(buf, sizeof(buf),
             "{\"latitude\":45.49,\"longitude\":-73.56,\"utc_offset_seconds\":-18000,\"timezone\":\"America/Toronto\","
             "\"current\":{\"time\":\"2026-11-28T16:30\",\"interval\":900,\"temperature_2m\":3.8,"
             "\"apparent_temperature\":1.3,\"relative_humidity_2m\":94,\"weather_code\":3,\"is_day\":0,"
             "\"wind_speed_10m\":6.5,\"wind_direction_10m\":265},"
             "\"hourly\":%s,\"daily\":%s}",
             hourly, daily);
    return buf;
}

int main(void)
{
    ui_weather_t w;

    // The full answer.
    CHECK(parse(answer(NULL, NULL), &w));
    CHECK(w.valid && w.temp > 3.79f && w.temp < 3.81f && w.code == 3 && !w.is_day);
    CHECK(w.high > 4.39f && w.high < 4.41f && w.low > 1.09f && w.low < 1.11f);
    CHECK(w.feels > 1.29f && w.feels < 1.31f && w.humidity == 94);
    CHECK(w.wind_kmh > 6.49f && w.wind_kmh < 6.51f && w.wind_dir == 265);
    CHECK(w.uv > 0.29f && w.uv < 0.31f && w.rain_mm > 3.69f && w.rain_mm < 3.71f && w.rain_pct == 87);
    CHECK(w.sunrise == 7 * 60 + 10 && w.sunset == 16 * 60 + 13 && w.sunrise_next == 7 * 60 + 11);
    CHECK(w.updated == 16 * 60 + 30);
    // Every third hour from this one: 16:00, 19:00, ... 13:00 tomorrow.
    CHECK(w.n_hours == UI_WX_HOURS);
    CHECK(w.hours[0].hour == 16 && w.hours[1].hour == 19 && w.hours[2].hour == 22 && w.hours[3].hour == 1);
    CHECK(w.hours[7].hour == 13 && w.hours[7].code == 61 && w.hours[7].rain_pct == 84 && w.hours[7].is_day);
    CHECK(w.hours[0].code == 3 && w.hours[0].rain_pct == 0 && !w.hours[0].is_day);
    CHECK(w.hours[1].temp > 3.39f && w.hours[1].temp < 3.41f);
    // Seven days from Saturday 28 November.
    CHECK(w.n_days == UI_WX_DAYS);
    CHECK(w.days[0].wday == 6 && w.days[1].wday == 0 && w.days[2].wday == 1 && w.days[6].wday == 5);
    CHECK(w.days[2].code == 63 && w.days[2].rain_pct == 100 && w.days[3].low < -0.69f && w.days[3].low > -0.71f);
    // Each entry knows its date (the clock picks today by it), and each day its own UV, rain and sun.
    CHECK(w.date == 20261128 && w.days[0].date == 20261128 && w.days[3].date == 20261201 && w.days[6].date == 20261204);
    CHECK(w.hours[0].date == 20261128 && w.hours[2].date == 20261128 && w.hours[3].date == 20261129 && w.hours[7].date == 20261129);
    CHECK(w.days[2].uv > 0.19f && w.days[2].uv < 0.21f && w.days[3].uv > 1.99f && w.days[3].uv < 2.01f);
    CHECK(w.days[2].rain_mm > 21.1f && w.days[2].rain_mm < 21.2f && w.days[3].rain_mm >= 0 && w.days[3].rain_mm < 0.01f);
    CHECK(w.days[0].sunrise == 7 * 60 + 10 && w.days[0].sunset == 16 * 60 + 13 && w.days[2].sunrise == 7 * 60 + 12);
    CHECK(w.days[6].sunset == 16 * 60 + 11);

    // Only the current temperature (what the board used to ask for): the rest is unknown, not 0.
    CHECK(parse("{\"current\":{\"temperature_2m\":-12.5}}", &w));
    CHECK(w.valid && w.temp < -12.49f && isnan(w.high) && isnan(w.low) && w.code == -1 && w.is_day);
    CHECK(w.n_hours == 0 && w.n_days == 0);
    CHECK(w.feels <= UI_WX_NONE && w.humidity == -1 && w.wind_kmh < 0 && w.wind_dir == -1);
    CHECK(w.uv < 0 && w.rain_mm < 0 && w.rain_pct == -1);
    CHECK(w.sunrise == -1 && w.sunset == -1 && w.sunrise_next == -1 && w.updated == -1);
    CHECK(w.date == 0);

    // Out of range or the wrong type: clamped or unknown.
    CHECK(parse("{\"current\":{\"temperature_2m\":20,\"relative_humidity_2m\":250,\"wind_direction_10m\":400,"
                "\"wind_speed_10m\":1e9,\"apparent_temperature\":\"hot\",\"weather_code\":1234,\"time\":\"16:30\"},"
                "\"daily\":{\"precipitation_probability_max\":[-5],\"sunrise\":[\"2026-11-28T25:10\"],"
                "\"sunset\":[\"2026-11-28T16:1x\"],\"temperature_2m_max\":[22],\"temperature_2m_min\":[18],"
                "\"weather_code\":[3],\"time\":[\"2026-13-01\"]}}",
                &w));
    CHECK(w.humidity == 100 && w.wind_dir == -1 && w.wind_kmh < 0 && w.feels <= UI_WX_NONE && w.code == -1);
    CHECK(w.updated == -1 && w.rain_pct == -1 && w.sunrise == -1 && w.sunset == -1);
    CHECK(w.n_days == 1 && w.days[0].wday == -1);  // a day with a bad date keeps its weather
    CHECK(parse("{\"current\":{\"temperature_2m\":5,\"wind_direction_10m\":360}}", &w) && w.wind_dir == 0);

    // Hourly temperatures can still be shown when a condition is unknown.
    CHECK(parse(answer("{\"time\":[\"2026-11-28T16:00\",\"x\",\"x\",\"2026-11-28T19:00\",\"x\",\"x\","
                       "\"2026-11-28T22:00\"],\"temperature_2m\":[1,0,0,2,0,0,3],\"weather_code\":[0,0,0,1]}",
                       NULL),
                &w));
    CHECK(w.n_hours == 3 && w.hours[1].hour == 19 && w.hours[1].rain_pct == -1 && w.hours[1].is_day);
    CHECK(w.hours[2].code == -1);
    // A daily range is available even if its weather code is invalid.
    CHECK(parse(answer(NULL, "{\"temperature_2m_max\":[1,2,3],\"temperature_2m_min\":[0,0,0],"
                             "\"weather_code\":[0,100,0]}"),
                &w));
    CHECK(w.n_days == 3 && w.days[1].code == -1 && w.days[0].wday == -1 && w.days[0].rain_pct == -1);
    CHECK(w.date == 0 && w.days[0].date == 0 && w.days[0].uv < 0 && w.days[0].rain_mm < 0 && w.days[0].sunrise == -1);  // unknown stays unknown

    // No current temperature, broken JSON, too deep, nothing at all: not valid.
    CHECK(!parse("{\"current\":{\"weather_code\":3},\"daily\":{\"temperature_2m_max\":[4]}}", &w) && !w.valid);
    CHECK(!parse("{\"current\":{\"temperature_2m\":3", &w));
    char deep[64] = "{\"current\":{\"temperature_2m\":3},\"x\":";
    for (int i = 0; i < 20; i++) strcat(deep, "[");
    CHECK(!parse(deep, &w));
    CHECK(!weather_parse(NULL, 0, &w) && !w.valid);
    // Only `len` bytes count: the buffer need not end in 0.
    const char *cut = "{\"current\":{\"temperature_2m\":7}}GARBAGE";
    CHECK(weather_parse(cut, strlen(cut) - 7, &w) && w.temp > 6.99f);

    // A forecast is believed for 2 h whatever stops the next one (no Wi-Fi included), then not.
    CHECK(!weather_too_old(1000, 1000) && !weather_too_old(1000 + WEATHER_MAX_AGE_S - 1, 1000));
    CHECK(weather_too_old(1000 + WEATHER_MAX_AGE_S, 1000) && weather_too_old(1000 + 3 * WEATHER_MAX_AGE_S, 1000));
    CHECK(!weather_too_old(5, 0xFFFFFFF0u) && weather_too_old(WEATHER_MAX_AGE_S, 0xFFFFFFF0u));  // the clock wraps
    printf("test_weather: %d checks passed\n", checks);
    return 0;
}
