// Adapted from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
#include "net.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_netif.h"
#include "esp_netif_sntp.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "mdns.h"
#include "sdkconfig.h"

static const char *TAG = "net";

static volatile bool s_connected;
static char s_ip[16] = "";

// Reconnect after a growing pause (1 s, 2 s, 4 s ... 30 s), so a missing
// access point or a wrong password doesn't keep the radio busy every second.
static esp_timer_handle_t s_retry_timer;
static int s_retries;

static void retry_cb(void *arg)
{
    esp_wifi_connect();
}

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_START) {
        esp_wifi_connect();
    } else if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        const wifi_event_sta_disconnected_t *ev = data;
        s_connected = false;
        s_ip[0] = 0;
        uint32_t delay_ms = s_retries >= 5 ? 30000 : 1000u << s_retries;
        if (s_retries < 5) s_retries++;
        ESP_LOGW(TAG, "wifi disconnected (reason %d), retrying in %u s", ev ? ev->reason : -1,
                 (unsigned)(delay_ms / 1000));
        if (!s_retry_timer) {
            esp_wifi_connect();
        } else if (!esp_timer_is_active(s_retry_timer)) {
            esp_timer_start_once(s_retry_timer, (uint64_t)delay_ms * 1000);
        }
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        ip_event_got_ip_t *ev = data;
        snprintf(s_ip, sizeof(s_ip), IPSTR, IP2STR(&ev->ip_info.ip));
        s_connected = true;
        s_retries = 0;
        ESP_LOGI(TAG, "connected, ip %s", s_ip);
        // Ask for the time now that there is a network. Starting SNTP before
        // Wi-Fi is up leaves it in a long retry backoff after the first failure.
        if (esp_netif_sntp_start() != ESP_OK) {
            ESP_LOGW(TAG, "sntp start failed");
        }
    }
}

static void mdns_start(void)
{
    if (mdns_init() != ESP_OK) {
        ESP_LOGW(TAG, "mdns init failed");
        return;
    }
    mdns_hostname_set(CONFIG_BUREAU_HOSTNAME);
    mdns_instance_name_set("Bureau");
    mdns_service_add(NULL, "_bureau", "_tcp", 80, NULL, 0);
}

void net_start(void)
{
    setenv("TZ", CONFIG_BUREAU_TZ, 1);
    tzset();

    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());
    esp_netif_t *netif = esp_netif_create_default_wifi_sta();
    esp_netif_set_hostname(netif, CONFIG_BUREAU_HOSTNAME);

    const esp_timer_create_args_t retry = {.callback = retry_cb, .name = "wifi_retry"};
    esp_timer_create(&retry, &s_retry_timer);

    wifi_init_config_t init = WIFI_INIT_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_wifi_init(&init));
    ESP_ERROR_CHECK(esp_event_handler_register(WIFI_EVENT, ESP_EVENT_ANY_ID, on_event, NULL));
    ESP_ERROR_CHECK(esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, on_event, NULL));

    wifi_config_t cfg = {0};
    strlcpy((char *)cfg.sta.ssid, CONFIG_BUREAU_WIFI_SSID, sizeof(cfg.sta.ssid));
    strlcpy((char *)cfg.sta.password, CONFIG_BUREAU_WIFI_PASSWORD, sizeof(cfg.sta.password));
    // With a password, never join an open network that merely has the same name.
    cfg.sta.threshold.authmode = cfg.sta.password[0] ? WIFI_AUTH_WEP : WIFI_AUTH_OPEN;
    cfg.sta.pmf_cfg.capable = true;
    cfg.sta.sae_pwe_h2e = WPA3_SAE_PWE_BOTH;

    // Set up SNTP now but start it from the GOT_IP handler, once the network exists.
    esp_sntp_config_t sntp = ESP_NETIF_SNTP_DEFAULT_CONFIG_MULTIPLE(2, ESP_SNTP_SERVER_LIST("time.google.com", "pool.ntp.org"));
    sntp.start = false;
    esp_netif_sntp_init(&sntp);

    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    ESP_ERROR_CHECK(esp_wifi_set_config(WIFI_IF_STA, &cfg));
    ESP_ERROR_CHECK(esp_wifi_start());
    // Power save adds latency to every web socket frame; the hub is mains powered.
    esp_wifi_set_ps(WIFI_PS_NONE);

    mdns_start();
}

bool net_connected(void)
{
    return s_connected;
}

bool net_time_valid(void)
{
    return time(NULL) > 1700000000;
}

const char *net_ip(void)
{
    return s_ip;
}
