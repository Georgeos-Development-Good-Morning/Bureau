// Weather from Open-Meteo, fetched by the board over HTTPS every 15 minutes: now, the
// details of today, every hour of the next day and the next seven days.
//
// weather_parse() has no ESP-IDF dependencies and is also built on the host by
// firmware/tests (WEATHER_HOST_TEST).
#include "weather.h"

#include <math.h>
#include <string.h>

#include "cJSON.h"
#include "hub_proto.h"

#define HOUR_STEP 3  // the Weather page shows every third hour of the 24 fetched

// The number at `i` of a list (daily and hourly values), or the value itself for i = 0.
// Finite and in a sane range, so the casts to int below are defined; else `fallback`.
static float number_at(const cJSON *obj, const char *key, int i, float fallback)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    if (cJSON_IsArray(v)) v = cJSON_GetArrayItem(v, i);
    else if (i > 0) v = NULL;
    return cJSON_IsNumber(v) && isfinite(v->valuedouble) && fabs(v->valuedouble) < 10000 ? (float)v->valuedouble
                                                                                           : fallback;
}

static const char *string_at(const cJSON *obj, const char *key, int i)
{
    return cJSON_GetStringValue(cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(obj, key), i));
}

// 0-100, rounded; -1 when missing.
static int percent_at(const cJSON *obj, const char *key, int i)
{
    float v = number_at(obj, key, i, -1);
    if (v < 0) return -1;
    return v > 100 ? 100 : (int)(v + 0.5f);
}

// A WMO code is 0-99; anything else is treated as missing.
static int code_at(const cJSON *obj, const char *key, int i)
{
    float v = number_at(obj, key, i, -1);
    return v >= 0 && v < 100 && v == (int)v ? (int)v : -1;
}

// `n` decimal digits at s, or -1.
static int digits(const char *s, int n)
{
    int v = 0;
    for (int i = 0; i < n; i++) {
        if (s[i] < '0' || s[i] > '9') return -1;
        v = v * 10 + (s[i] - '0');
    }
    return v;
}

// "2026-11-28T16:30" (local time) -> 990 minutes after midnight; -1 for anything else.
static int minutes_of(const char *s)
{
    if (!s || strnlen(s, 16) < 16 || s[10] != 'T' || s[13] != ':') return -1;
    int h = digits(s + 11, 2), m = digits(s + 14, 2);
    return h >= 0 && h < 24 && m >= 0 && m < 60 ? h * 60 + m : -1;
}

// "2026-11-28" -> 20261128; 0 for anything else (a day that doesn't exist included).
static int date_of(const char *s)
{
    if (!s || strnlen(s, 10) < 10 || s[4] != '-' || s[7] != '-') return 0;
    int y = digits(s, 4), m = digits(s + 5, 2), d = digits(s + 8, 2);
    if (y < 1 || m < 1 || m > 12 || d < 1 || d > 31) return 0;
    return y * 10000 + m * 100 + d;
}

// "2026-11-28" -> 6 (Saturday), 0 = Sunday; -1 for anything else.
static int weekday_of(const char *s)
{
    if (!s || strnlen(s, 10) < 10 || s[4] != '-' || s[7] != '-') return -1;
    int y = digits(s, 4), m = digits(s + 5, 2), d = digits(s + 8, 2);
    if (y < 1 || m < 1 || m > 12 || d < 1 || d > 31) return -1;
    static const int T[12] = {0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4};  // Sakamoto
    if (m < 3) y -= 1;
    return (y + y / 4 - y / 100 + y / 400 + T[m - 1] + d) % 7;
}

bool weather_parse(const char *body, size_t len, ui_weather_t *out)
{
    memset(out, 0, sizeof(*out));
    // cJSON recurses once per nesting level; the weather task's stack holds far fewer than
    // the 1,000 it allows. The same bound as messages from the companion.
    cJSON *root = body && hub_json_depth_ok(body, len, HUB_JSON_MAX_DEPTH) ? cJSON_ParseWithLength(body, len) : NULL;
    const cJSON *current = cJSON_GetObjectItemCaseSensitive(root, "current");
    const cJSON *hourly = cJSON_GetObjectItemCaseSensitive(root, "hourly");
    const cJSON *daily = cJSON_GetObjectItemCaseSensitive(root, "daily");

    float temp = number_at(current, "temperature_2m", 0, UI_WX_NONE);
    out->valid = temp > UI_WX_NONE / 2;
    out->temp = out->valid ? temp : 0;
    out->code = code_at(current, "weather_code", 0);
    out->is_day = number_at(current, "is_day", 0, 1) > 0.5f;
    out->high = number_at(daily, "temperature_2m_max", 0, NAN);
    out->low = number_at(daily, "temperature_2m_min", 0, NAN);

    out->feels = number_at(current, "apparent_temperature", 0, UI_WX_NONE);
    out->humidity = percent_at(current, "relative_humidity_2m", 0);
    out->wind_kmh = number_at(current, "wind_speed_10m", 0, -1);
    float dir = number_at(current, "wind_direction_10m", 0, -1);
    out->wind_dir = dir >= 0 && dir <= 360 ? (int)(dir + 0.5f) % 360 : -1;
    out->uv = number_at(daily, "uv_index_max", 0, -1);
    out->rain_mm = number_at(daily, "precipitation_sum", 0, -1);
    out->rain_pct = percent_at(daily, "precipitation_probability_max", 0);
    out->sunrise = minutes_of(string_at(daily, "sunrise", 0));
    out->sunset = minutes_of(string_at(daily, "sunset", 0));
    out->sunrise_next = minutes_of(string_at(daily, "sunrise", 1));
    out->date = date_of(string_at(daily, "time", 0));
    out->updated = minutes_of(cJSON_GetStringValue(cJSON_GetObjectItemCaseSensitive(current, "time")));

    // The hourly list starts at this hour; every HOUR_STEP-th, up to the first gap.
    for (int k = 0; k < UI_WX_HOURS; k++) {
        int i = k * HOUR_STEP;
        int at = minutes_of(string_at(hourly, "time", i));
        float t = number_at(hourly, "temperature_2m", i, UI_WX_NONE);
        int code = code_at(hourly, "weather_code", i);
        if (at < 0 || t <= UI_WX_NONE / 2) break;
        ui_weather_hour_t *h = &out->hours[out->n_hours++];
        h->date = date_of(string_at(hourly, "time", i));
        h->hour = (int8_t)(at / 60);
        h->temp = t;
        h->code = code;
        h->is_day = number_at(hourly, "is_day", i, 1) > 0.5f;
        h->rain_pct = (int8_t)percent_at(hourly, "precipitation_probability", i);
    }
    // Today first, up to the first gap.
    for (int i = 0; i < UI_WX_DAYS; i++) {
        float hi = number_at(daily, "temperature_2m_max", i, UI_WX_NONE);
        float lo = number_at(daily, "temperature_2m_min", i, UI_WX_NONE);
        int code = code_at(daily, "weather_code", i);
        if (hi <= UI_WX_NONE / 2 || lo <= UI_WX_NONE / 2) break;
        ui_weather_day_t *d = &out->days[out->n_days++];
        d->wday = (int8_t)weekday_of(string_at(daily, "time", i));
        d->date = date_of(string_at(daily, "time", i));
        d->uv = number_at(daily, "uv_index_max", i, -1);
        d->rain_mm = number_at(daily, "precipitation_sum", i, -1);
        d->sunrise = minutes_of(string_at(daily, "sunrise", i));
        d->sunset = minutes_of(string_at(daily, "sunset", i));
        d->high = hi;
        d->low = lo;
        d->code = code;
        d->rain_pct = (int8_t)percent_at(daily, "precipitation_probability_max", i);
    }
    cJSON_Delete(root);
    return out->valid;
}

bool weather_too_old(uint32_t now_s, uint32_t last_ok_s) { return now_s - last_ok_s >= WEATHER_MAX_AGE_S; }

#ifndef WEATHER_HOST_TEST
#include <stdlib.h>

#include "display.h"
#include "esp_crt_bundle.h"
#include "esp_heap_caps.h"
#include "esp_http_client.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "net.h"
#include "sdkconfig.h"
#include "ui.h"  // ui_set_weather(): the fetching task, not the pure parser above

static const char *TAG = "weather";

#define URL                                                                                          \
    "https://api.open-meteo.com/v1/forecast"                                                         \
    "?latitude=" CONFIG_BUREAU_LATITUDE "&longitude=" CONFIG_BUREAU_LONGITUDE                        \
    "&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,"         \
    "wind_speed_10m,wind_direction_10m"                                                              \
    "&hourly=temperature_2m,weather_code,precipitation_probability,is_day&forecast_hours=24"         \
    "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,"       \
    "precipitation_sum,uv_index_max,sunrise,sunset&forecast_days=7&timezone=auto"

#define REFRESH_S   (15 * 60)
#define RETRY_S     60
#define BODY_MAX    8192                     // the answer is about 2.5 KB

static bool fetch(ui_weather_t *out)
{
    esp_http_client_config_t cfg = {
        .url = URL,
        .crt_bundle_attach = esp_crt_bundle_attach,
        .timeout_ms = 10000,
    };
    esp_http_client_handle_t client = esp_http_client_init(&cfg);
    if (!client) return false;

    bool ok = false;
    char *body = heap_caps_malloc(BODY_MAX, MALLOC_CAP_SPIRAM);
    if (body && esp_http_client_open(client, 0) == ESP_OK && esp_http_client_fetch_headers(client) >= 0) {
        int len = esp_http_client_read_response(client, body, BODY_MAX);
        int status = esp_http_client_get_status_code(client);
        if (len > 0 && status == 200) ok = weather_parse(body, (size_t)len, out);
        else ESP_LOGW(TAG, "HTTP status %d, %d bytes", status, len);
    }
    esp_http_client_close(client);
    esp_http_client_cleanup(client);
    free(body);
    return ok;
}

static uint32_t seconds_now(void) { return (uint32_t)(esp_timer_get_time() / 1000000); }

static void weather_task(void *arg)
{
    uint32_t last_ok = 0;  // seconds_now() of the forecast on screen
    bool shown = false;
    while (true) {
        // Old data goes after WEATHER_MAX_AGE_S however the fetching fails, with Wi-Fi down too.
        if (shown && weather_too_old(seconds_now(), last_ok)) {
            shown = false;
            display_lock();
            ui_set_weather(NULL);  // too old to trust
            display_unlock();
        }
        if (!net_connected()) {
            vTaskDelay(pdMS_TO_TICKS(2000));
            continue;
        }
        ui_weather_t w;
        if (fetch(&w)) {
            last_ok = seconds_now();
            shown = true;
            ESP_LOGI(TAG, "%.1f C, code %d, %d hours, %d days", w.temp, w.code, w.n_hours, w.n_days);
            display_lock();
            ui_set_weather(&w);
            display_unlock();
            vTaskDelay(pdMS_TO_TICKS(REFRESH_S * 1000));
        } else {
            ESP_LOGW(TAG, "fetch failed");
            vTaskDelay(pdMS_TO_TICKS(RETRY_S * 1000));
        }
    }
}

void weather_start(void)
{
    // The TLS handshake needs a generous stack.
    xTaskCreate(weather_task, "weather", 10 * 1024, NULL, 3, NULL);
}
#endif  // WEATHER_HOST_TEST
