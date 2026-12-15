#include "board.h"
#include "display.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_random.h"
#include "hub_server.h"
#include "net.h"
#include "nvs_flash.h"
#include "ota.h"
#include "pair.h"
#include "shopping.h"
#include "tls_identity.h"
#include "ui.h"
#include "weather.h"

void app_main(void)
{
    ota_trial_begin();  // first: a new firmware that hangs while starting goes back by itself
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    ESP_ERROR_CHECK(err);

    ESP_ERROR_CHECK(board_init());
    pair_init();  // paired computers, before the UI or the server ask about them
    // Wi-Fi first, so its internal-RAM buffers are allocated before the UI grows.
    net_start();
    // The board's TLS key, made on the first start: after Wi-Fi, whose radio makes the RNG truly
    // random (before it, esp_fill_random() is only pseudo-random). Before the web server.
    tls_identity_init();
    ota_confirm_when_healthy();  // before the screen: it also restarts one that never gets going
    ESP_ERROR_CHECK(display_start());

    display_lock();
    shopping_init((uint16_t)esp_random());
    ui_init();
    display_unlock();
    net_ui_ready();  // from now on Wi-Fi may open its set-up screen

    hub_server_start();
#ifdef CONFIG_BUREAU_WEATHER
    weather_start();
#endif
    ESP_LOGI("main", "free internal %u, psram %u",
             (unsigned)heap_caps_get_free_size(MALLOC_CAP_INTERNAL),
             (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM));
}
