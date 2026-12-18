// See diag.h.
#include "diag.h"

#include "display.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "ui.h"

// hub_reset_reason_name() lists esp_reset_reason_t in order.
_Static_assert(ESP_RST_POWERON == 1 && ESP_RST_PANIC == 4 && ESP_RST_BROWNOUT == 9 && ESP_RST_CPU_LOCKUP == 15,
               "esp_reset_reason_t changed: update hub_reset_reason_name()");

void diag_collect(hub_diag_t *out)
{
    hub_diag_t d = {
        .firmware = esp_app_get_description()->version,
        .uptime_s = (uint32_t)(esp_timer_get_time() / 1000000),
        .internal_free = heap_caps_get_free_size(MALLOC_CAP_INTERNAL),
        .internal_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL),
        .internal_largest = heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL),
        .psram_free = heap_caps_get_free_size(MALLOC_CAP_SPIRAM),
        .psram_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_SPIRAM),
        .reset_reason = (int)esp_reset_reason(),
        .stack_free = (int)uxTaskGetStackHighWaterMark(NULL),  // bytes on ESP-IDF
    };
    wifi_ap_record_t ap;
    if (esp_wifi_sta_get_ap_info(&ap) == ESP_OK) d.rssi = ap.rssi;
    display_lock();
    d.lv_objects = ui_obj_count();
    display_unlock();
    *out = d;
}
