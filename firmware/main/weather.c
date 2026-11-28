// Weather from Open-Meteo, fetched by the board over HTTPS every 15 minutes.
#include "weather.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>

#include "cJSON.h"
#include "display.h"
#include "esp_crt_bundle.h"
#include "esp_heap_caps.h"
#include "esp_http_client.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "hub_server.h"
#include "net.h"
#include "sdkconfig.h"
#include "ui.h"

static const char *TAG = "weather";

#define URL                                                                        \
    "https://api.open-meteo.com/v1/forecast"                                       \
    "?latitude=" CONFIG_BUREAU_LATITUDE "&longitude=" CONFIG_BUREAU_LONGITUDE      \
    "&current=temperature_2m,weather_code,is_day"                                  \
    "&daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto"

#define REFRESH_S   (15 * 60)
#define RETRY_S     60
#define MAX_FAILS   (2 * 60 * 60 / RETRY_S)  // after 2 h without data, hide the widget
#define BODY_MAX    4096

static float number(const cJSON *obj, const char *key, float fallback)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    if (cJSON_IsArray(v)) v = cJSON_GetArrayItem(v, 0);  // daily values come as lists
    // Finite and in a sane range, so the casts to int below are defined.
    return cJSON_IsNumber(v) && isfinite(v->valuedouble) && fabs(v->valuedouble) < 10000 ? (float)v->valuedouble
                                                                                           : fallback;
}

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
        int len = esp_http_client_read_response(client, body, BODY_MAX - 1);
        int status = esp_http_client_get_status_code(client);
        if (len > 0 && status == 200) {
            body[len] = 0;
            // cJSON recurses once per nesting level; this task's stack holds far fewer than
            // the 1,000 it allows. The same bound as messages from the companion.
            cJSON *root = hub_json_depth_ok(body, (size_t)len, HUB_JSON_MAX_DEPTH) ? cJSON_Parse(body) : NULL;
            const cJSON *current = cJSON_GetObjectItemCaseSensitive(root, "current");
            const cJSON *daily = cJSON_GetObjectItemCaseSensitive(root, "daily");
            float temp = number(current, "temperature_2m", -1000);
            if (temp > -500) {
                out->valid = true;
                out->temp = temp;
                out->code = (int)number(current, "weather_code", 0);
                out->is_day = number(current, "is_day", 1) > 0.5f;
                out->high = number(daily, "temperature_2m_max", temp);
                out->low = number(daily, "temperature_2m_min", temp);
                ok = true;
            }
            cJSON_Delete(root);
        } else {
            ESP_LOGW(TAG, "HTTP status %d, %d bytes", status, len);
        }
    }
    esp_http_client_close(client);
    esp_http_client_cleanup(client);
    free(body);
    return ok;
}

static void weather_task(void *arg)
{
    int fails = 0;
    while (true) {
        if (!net_connected()) {
            vTaskDelay(pdMS_TO_TICKS(2000));
            continue;
        }
        ui_weather_t w = {0};
        if (fetch(&w)) {
            fails = 0;
            ESP_LOGI(TAG, "%.1f C, code %d", w.temp, w.code);
            display_lock();
            ui_set_weather(&w);
            display_unlock();
            vTaskDelay(pdMS_TO_TICKS(REFRESH_S * 1000));
        } else {
            ESP_LOGW(TAG, "fetch failed");
            if (++fails == MAX_FAILS) {
                display_lock();
                ui_set_weather(NULL);  // too old to trust
                display_unlock();
            }
            vTaskDelay(pdMS_TO_TICKS(RETRY_S * 1000));
        }
    }
}

void weather_start(void)
{
    // The TLS handshake needs a generous stack.
    xTaskCreate(weather_task, "weather", 10 * 1024, NULL, 3, NULL);
}
