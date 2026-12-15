// Adapted from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// One task ("net") drives Wi-Fi: it picks a network, connects, waits for the
// connection to drop, and serves the set-up screen's scan / join requests in
// between. The event handler only records what happened and wakes the task.
// Passwords are never logged.
#include "net.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "board_caps.h"
#include "display.h"
#include "esp_event.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_netif.h"
#include "esp_netif_sntp.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_proto.h"
#include "mdns.h"
#include "sdkconfig.h"
#include "wifi_store.h"

static const char *TAG = "net";

#define CONNECT_TIMEOUT_MS 15000  // association + DHCP
#define MAX_BACKOFF_S      30
#define SETUP_AFTER_MS     ((int64_t)CONFIG_BUREAU_WIFI_SETUP_AFTER_S * 1000)

enum { EV_GOT_IP = 1 << 0, EV_DISCONNECTED = 1 << 1, EV_REQUEST = 1 << 2 };

static volatile bool s_connected;
static char s_ip[NET_IP_LEN];
static portMUX_TYPE s_ip_mux = portMUX_INITIALIZER_UNLOCKED;
static volatile int s_reason;
static EventGroupHandle_t s_ev;

// Guards everything below. Never held while calling into the UI.
static SemaphoreHandle_t s_mx;
static wifi_list_t s_list;
static char s_cur[NET_SSID_LEN];
static bool s_ui_ready, s_setup_active;
// Scan results and the network being tried: PSRAM, allocated when the task starts
// (internal RAM is the scarce kind). Only the net task touches them.
static net_ap_t *s_aps;
static wifi_seen_t *s_seen;
static struct {
    bool scan, join, use_saved;
    uint8_t authmode;
    char ssid[NET_SSID_LEN];
    char pass[WIFI_PASS_MAX + 1];
} s_req;

static void lock(void) { xSemaphoreTake(s_mx, portMAX_DELAY); }
static void unlock(void) { xSemaphoreGive(s_mx); }

// ---- events ----------------------------------------------------------------------------------
// Each SNTP sync also sets the battery-backed clock, which board_init() reads at the next boot.
static void on_time_sync(struct timeval *tv)
{
    if (tv && board_rtc_set(tv->tv_sec)) ESP_LOGI(TAG, "RTC set from SNTP");
}

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        const wifi_event_sta_disconnected_t *ev = data;
        s_connected = false;
        taskENTER_CRITICAL(&s_ip_mux);
        s_ip[0] = 0;
        taskEXIT_CRITICAL(&s_ip_mux);
        s_reason = ev ? ev->reason : 0;
        xEventGroupSetBits(s_ev, EV_DISCONNECTED);
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        ip_event_got_ip_t *ev = data;
        char ip[NET_IP_LEN] = "";
        snprintf(ip, sizeof(ip), IPSTR, IP2STR(&ev->ip_info.ip));
        taskENTER_CRITICAL(&s_ip_mux);
        memcpy(s_ip, ip, sizeof(s_ip));
        taskEXIT_CRITICAL(&s_ip_mux);
        s_connected = true;
        ESP_LOGI(TAG, "connected, ip %s", ip);
        // Ask for the time now that there is a network. Starting SNTP before
        // Wi-Fi is up leaves it in a long retry backoff after the first failure.
        if (esp_netif_sntp_start() != ESP_OK) ESP_LOGW(TAG, "sntp start failed");
        xEventGroupSetBits(s_ev, EV_GOT_IP);
    }
}

// ---- talking to the UI -----------------------------------------------------------------------
static bool ui_ready(void)
{
    lock();
    bool r = s_ui_ready;
    unlock();
    return r;
}

static void post_changed(void)
{
    if (!ui_ready()) return;
    display_lock();
    ui_wifi_changed();
    display_unlock();
}

// ---- one attempt -------------------------------------------------------------------------------
static int classify(int reason)
{
    switch (reason) {
    case WIFI_REASON_AUTH_EXPIRE:
    case WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT:
    case WIFI_REASON_802_1X_AUTH_FAILED:
    case WIFI_REASON_AUTH_FAIL:
    case WIFI_REASON_HANDSHAKE_TIMEOUT: return NET_JOIN_BAD_PASSWORD;
    case WIFI_REASON_NO_AP_FOUND:
    case WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY:
    case WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD:
    case WIFI_REASON_NO_AP_FOUND_IN_RSSI_THRESHOLD: return NET_JOIN_NOT_FOUND;
    default: return NET_JOIN_FAILED;
    }
}

static void drop_connection(void)
{
    xEventGroupClearBits(s_ev, EV_DISCONNECTED);
    if (esp_wifi_disconnect() == ESP_OK) {
        // Wait for the old link to go, so its event isn't taken for the next attempt's.
        xEventGroupWaitBits(s_ev, EV_DISCONNECTED, pdTRUE, pdFALSE, pdMS_TO_TICKS(2000));
    }
    xEventGroupClearBits(s_ev, EV_GOT_IP | EV_DISCONNECTED);
    s_connected = false;
}

// Connects to one network. `abortable`: a request from the set-up screen cuts it short.
static int try_connect(const char *ssid, const char *pass, uint8_t authmode, bool pmf_required, bool abortable)
{
    drop_connection();
    wifi_config_t cfg = {0};
    memcpy(cfg.sta.ssid, ssid, strnlen(ssid, sizeof(cfg.sta.ssid)));
    // A 64-character password is a raw PSK, which fills the field without a final 0.
    memcpy(cfg.sta.password, pass, strnlen(pass, sizeof(cfg.sta.password)));
    static const wifi_auth_mode_t min_auth[] = {WIFI_AUTH_OPEN, WIFI_AUTH_WEP, WIFI_AUTH_WPA2_PSK, WIFI_AUTH_WPA3_PSK};
    if (authmode > WIFI_MIN_WPA3) authmode = WIFI_MIN_WPA2;
    cfg.sta.threshold.authmode = min_auth[authmode];
    cfg.sta.pmf_cfg.capable = true;
    cfg.sta.pmf_cfg.required = pmf_required;
    cfg.sta.sae_pwe_h2e = WPA3_SAE_PWE_BOTH;
    esp_err_t configured = esp_wifi_set_config(WIFI_IF_STA, &cfg);
    hub_memzero(&cfg, sizeof(cfg));
    if (configured != ESP_OK) return NET_JOIN_FAILED;
    ESP_LOGI(TAG, "trying a network");  // no name: SSIDs can say where someone lives
    s_reason = 0;
    if (esp_wifi_connect() != ESP_OK) return NET_JOIN_FAILED;
    EventBits_t want = EV_GOT_IP | EV_DISCONNECTED | (abortable ? EV_REQUEST : 0);
    EventBits_t got = xEventGroupWaitBits(s_ev, want, pdFALSE, pdFALSE, pdMS_TO_TICKS(CONNECT_TIMEOUT_MS));
    if (got & EV_GOT_IP) {
        xEventGroupClearBits(s_ev, EV_GOT_IP);
        lock();
        strlcpy(s_cur, ssid, sizeof(s_cur));
        unlock();
        return NET_JOIN_OK;
    }
    int r = (got & EV_DISCONNECTED) ? classify(s_reason) : NET_JOIN_FAILED;
    ESP_LOGW(TAG, "couldn't connect (reason %d)", s_reason);
    drop_connection();
    return r;
}

// ---- scanning --------------------------------------------------------------------------------
static int ap_cmp(const void *a, const void *b)
{
    return ((const net_ap_t *)b)->rssi - ((const net_ap_t *)a)->rssi;
}

static uint8_t min_auth_from_ap(wifi_auth_mode_t mode)
{
    if (mode == WIFI_AUTH_OPEN || mode == WIFI_AUTH_OWE) return WIFI_MIN_OPEN;
    if (mode == WIFI_AUTH_WEP) return WIFI_MIN_WEP;
    if (mode == WIFI_AUTH_WPA3_PSK) return WIFI_MIN_WPA3;
    return WIFI_MIN_WPA2;
}

// Networks in range, one entry per name (its strongest access point), strongest first.
static int scan(net_ap_t *out, int max)
{
    wifi_scan_config_t sc = {.show_hidden = false};
    if (esp_wifi_scan_start(&sc, true) != ESP_OK) return 0;
    uint16_t n = 32;
    wifi_ap_record_t *rec = heap_caps_calloc(n, sizeof(*rec), MALLOC_CAP_SPIRAM);
    if (!rec) {
        esp_wifi_clear_ap_list();
        return 0;
    }
    if (esp_wifi_scan_get_ap_records(&n, rec) != ESP_OK) n = 0;
    int k = 0;
    lock();
    for (int i = 0; i < n; i++) {
        const char *ssid = (const char *)rec[i].ssid;
        if (!ssid[0]) continue;
        uint8_t min_auth = min_auth_from_ap(rec[i].authmode);
        bool secure = rec[i].authmode != WIFI_AUTH_OPEN && rec[i].authmode != WIFI_AUTH_OWE;
        int j = 0;
        while (j < k && strcmp(out[j].ssid, ssid) != 0) j++;
        if (j < k) {
            if (rec[i].rssi > out[j].rssi) out[j].rssi = rec[i].rssi;
            if (min_auth > out[j].authmode) out[j].authmode = min_auth;
            if (secure) out[j].secure = true;
            continue;
        }
        if (k == max) continue;
        net_ap_t *a = &out[k++];
        strlcpy(a->ssid, ssid, sizeof(a->ssid));
        a->rssi = rec[i].rssi;
        a->secure = secure;
        a->authmode = min_auth;
        a->saved = wifi_list_find(&s_list, ssid) >= 0 ||
                   (CONFIG_BUREAU_WIFI_SSID[0] && strcmp(ssid, CONFIG_BUREAU_WIFI_SSID) == 0);
    }
    unlock();
    free(rec);
    qsort(out, (size_t)k, sizeof(out[0]), ap_cmp);
    return k;
}

// ---- requests from the set-up screen ------------------------------------------------------------
static void serve_requests(void)
{
    net_ap_t *aps = s_aps;
    char ssid[NET_SSID_LEN], pass[WIFI_PASS_MAX + 1];
    for (;;) {
        uint8_t authmode = WIFI_MIN_OPEN;
        bool pmf_required = false;
        // Cleared before reading, so a request made meanwhile sets it again.
        xEventGroupClearBits(s_ev, EV_REQUEST);
        lock();
        bool do_scan = s_req.scan, do_join = s_req.join, use_saved = s_req.use_saved;
        s_req.scan = s_req.join = false;
        if (do_join) {
            memcpy(ssid, s_req.ssid, sizeof(ssid));
            memcpy(pass, s_req.pass, sizeof(pass));
            hub_memzero(s_req.pass, sizeof(s_req.pass));
            int i = wifi_list_find(&s_list, ssid);
            if (use_saved && i >= 0) strlcpy(pass, s_list.net[i].pass, sizeof(pass));
            else if (use_saved && strcmp(ssid, CONFIG_BUREAU_WIFI_SSID) == 0) {
                strlcpy(pass, CONFIG_BUREAU_WIFI_PASSWORD, sizeof(pass));
            }
            authmode = wifi_auth_for_join(pass, s_req.authmode, i >= 0,
                                          i >= 0 ? s_list.net[i].authmode : WIFI_MIN_OPEN,
                                          i >= 0 && s_list.net[i].pmf_required,
                                          use_saved, &pmf_required);
        }
        unlock();
        if (!do_scan && !do_join) return;

        if (do_scan) {
            int n = scan(aps, NET_SCAN_MAX);
            if (ui_ready()) {
                display_lock();
                ui_wifi_scan_done(aps, n);
                display_unlock();
            }
        }
        if (do_join) {
            int r = try_connect(ssid, pass, authmode, pmf_required, false);
            if (r == NET_JOIN_OK) {
                wifi_ap_record_t ap;
                if (pass[0] && esp_wifi_sta_get_ap_info(&ap) == ESP_OK && ap.authmode == WIFI_AUTH_WPA3_PSK) {
                    authmode = WIFI_MIN_WPA3;
                    pmf_required = true;
                }
                lock();
                if (wifi_list_put(&s_list, ssid, pass)) {
                    wifi_net_t *saved = &s_list.net[wifi_list_find(&s_list, ssid)];
                    saved->authmode = authmode;
                    saved->pmf_required = pmf_required;
                    wifi_list_mark_ok(&s_list, ssid);
                    if (!wifi_store_save(&s_list)) r = NET_JOIN_NOT_SAVED;
                } else {
                    r = NET_JOIN_NOT_SAVED;
                }
                unlock();
            }
            hub_memzero(pass, sizeof(pass));
            if (ui_ready()) {
                display_lock();
                ui_wifi_join_done(r, ssid);
                ui_wifi_changed();
                display_unlock();
            }
        }
    }
}

// ---- the task ------------------------------------------------------------------------------------
static void offer_setup(bool *offered)
{
    if (*offered || !ui_ready()) return;
    *offered = true;
    ESP_LOGI(TAG, "no working network: offering Wi-Fi set-up");
    display_lock();
    ui_wifi_offer_setup();
    display_unlock();
}

static void net_task(void *arg)
{
    net_ap_t *aps = s_aps;
    wifi_seen_t *seen = s_seen;
    char ssid[NET_SSID_LEN], pass[WIFI_PASS_MAX + 1];
    bool ever = false, offered = false;
    int backoff_s = 1;
    int64_t start_ms = esp_timer_get_time() / 1000;

    for (;;) {
        serve_requests();

        if (s_connected) {
            // Wait for the link to drop, or for the set-up screen.
            EventBits_t got = xEventGroupWaitBits(s_ev, EV_DISCONNECTED | EV_REQUEST, pdFALSE, pdFALSE, portMAX_DELAY);
            if (got & EV_DISCONNECTED) {
                xEventGroupClearBits(s_ev, EV_DISCONNECTED);
                ESP_LOGW(TAG, "wifi disconnected (reason %d)", s_reason);
                lock();
                s_cur[0] = 0;
                unlock();
                post_changed();
                backoff_s = 1;
            }
            continue;
        }

        lock();
        bool paused = s_setup_active;
        int n_saved = s_list.n;
        unlock();
        bool have_kconfig = CONFIG_BUREAU_WIFI_SSID[0] != 0;
        if (n_saved == 0 && !have_kconfig) {
            offer_setup(&offered);  // nothing to connect to
            xEventGroupWaitBits(s_ev, EV_REQUEST, pdFALSE, pdFALSE, pdMS_TO_TICKS(5000));
            continue;
        }
        if (paused) {
            xEventGroupWaitBits(s_ev, EV_REQUEST, pdFALSE, pdFALSE, pdMS_TO_TICKS(2000));
            continue;
        }

        // One round: every candidate once.
        int n_ap = scan(aps, NET_SCAN_MAX);
        for (int i = 0; i < n_ap; i++) {
            strlcpy(seen[i].ssid, aps[i].ssid, sizeof(seen[i].ssid));
            seen[i].rssi = aps[i].rssi;
        }
        int order[WIFI_STORE_MAX];
        lock();
        int n = wifi_list_order(&s_list, seen, n_ap, order);
        unlock();
        bool ok = false;
        for (int k = 0; k <= n && !ok; k++) {
            uint8_t authmode;
            bool pmf_required = false;
            bool from_kconfig = k == n;
            if (from_kconfig) {
                if (!have_kconfig) break;
                lock();
                bool dup = wifi_list_find(&s_list, CONFIG_BUREAU_WIFI_SSID) >= 0;
                unlock();
                if (dup) break;  // already tried with the saved password
                strlcpy(ssid, CONFIG_BUREAU_WIFI_SSID, sizeof(ssid));
                strlcpy(pass, CONFIG_BUREAU_WIFI_PASSWORD, sizeof(pass));
                authmode = wifi_default_auth(pass);
            } else {
                lock();
                if (order[k] >= s_list.n) {  // forgotten meanwhile
                    unlock();
                    continue;
                }
                strlcpy(ssid, s_list.net[order[k]].ssid, sizeof(ssid));
                strlcpy(pass, s_list.net[order[k]].pass, sizeof(pass));
                authmode = s_list.net[order[k]].authmode;
                pmf_required = s_list.net[order[k]].pmf_required;
                unlock();
            }
            bool has_pass = pass[0] != 0;
            ok = try_connect(ssid, pass, authmode, pmf_required, true) == NET_JOIN_OK;
            hub_memzero(pass, sizeof(pass));
            if (ok && !from_kconfig) {
                wifi_ap_record_t ap;
                uint8_t seen_auth = authmode;
                bool seen_pmf = pmf_required;
                if (has_pass && esp_wifi_sta_get_ap_info(&ap) == ESP_OK && ap.authmode == WIFI_AUTH_WPA3_PSK) {
                    seen_auth = WIFI_MIN_WPA3;
                    seen_pmf = true;
                }
                lock();
                bool dirty = wifi_list_mark_ok(&s_list, ssid);
                int idx = wifi_list_find(&s_list, ssid);
                if (idx >= 0 && (seen_auth > s_list.net[idx].authmode || (seen_pmf && !s_list.net[idx].pmf_required))) {
                    s_list.net[idx].authmode = seen_auth;
                    s_list.net[idx].pmf_required = seen_pmf;
                    dirty = true;
                }
                if (dirty) wifi_store_save(&s_list);
                unlock();
            }
            if (xEventGroupGetBits(s_ev) & EV_REQUEST) break;  // the set-up screen wants the radio
        }
        if (ok) {
            ever = true;
            backoff_s = 1;
            post_changed();
            continue;
        }
        if (!ever && esp_timer_get_time() / 1000 - start_ms >= SETUP_AFTER_MS) offer_setup(&offered);
        // Wait a growing pause (1 s, 2 s, 4 s ... 30 s), so a missing access point
        // doesn't keep the radio busy; a request from the screen ends it early.
        xEventGroupWaitBits(s_ev, EV_REQUEST, pdFALSE, pdFALSE, pdMS_TO_TICKS(backoff_s * 1000));
        if (backoff_s < MAX_BACKOFF_S) backoff_s = backoff_s * 2 > MAX_BACKOFF_S ? MAX_BACKOFF_S : backoff_s * 2;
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

void net_advertise_tls(int port)
{
    char p[8];
    snprintf(p, sizeof(p), "%d", port);
    if (mdns_service_txt_item_set("_bureau", "_tcp", "tls", p) != ESP_OK) ESP_LOGW(TAG, "mdns: tls=%s not set", p);
}

void net_start(void)
{
    setenv("TZ", CONFIG_BUREAU_TZ, 1);
    tzset();

    s_mx = xSemaphoreCreateMutex();
    s_ev = xEventGroupCreate();
    wifi_store_load(&s_list);
    ESP_LOGI(TAG, "%d saved network(s)", s_list.n);

    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());
    esp_netif_t *netif = esp_netif_create_default_wifi_sta();
    esp_netif_set_hostname(netif, CONFIG_BUREAU_HOSTNAME);

    wifi_init_config_t init = WIFI_INIT_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_wifi_init(&init));
    // Saved networks live in wifi_store, not in the Wi-Fi driver's own NVS copy.
    ESP_ERROR_CHECK(esp_wifi_set_storage(WIFI_STORAGE_RAM));
    ESP_ERROR_CHECK(esp_event_handler_register(WIFI_EVENT, WIFI_EVENT_STA_DISCONNECTED, on_event, NULL));
    ESP_ERROR_CHECK(esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, on_event, NULL));

    // Set up SNTP now but start it from the GOT_IP handler, once the network exists.
    esp_sntp_config_t sntp = ESP_NETIF_SNTP_DEFAULT_CONFIG_MULTIPLE(2, ESP_SNTP_SERVER_LIST("time.google.com", "pool.ntp.org"));
    sntp.start = false;
    sntp.sync_cb = on_time_sync;
    esp_netif_sntp_init(&sntp);

    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    ESP_ERROR_CHECK(esp_wifi_start());
    // Power save adds latency to every web socket frame; the hub is mains powered.
    esp_wifi_set_ps(WIFI_PS_NONE);

    mdns_start();
    s_aps = heap_caps_calloc(NET_SCAN_MAX, sizeof(*s_aps), MALLOC_CAP_SPIRAM);
    s_seen = heap_caps_calloc(NET_SCAN_MAX, sizeof(*s_seen), MALLOC_CAP_SPIRAM);
    if (!s_aps || !s_seen) ESP_LOGE(TAG, "out of memory");
    else xTaskCreate(net_task, "net", 4096, NULL, 4, NULL);
}

bool net_connected(void) { return s_connected; }

bool net_time_valid(void) { return time(NULL) > 1700000000; }

void net_ip_copy(char *out, size_t cap)
{
    char ip[NET_IP_LEN];
    taskENTER_CRITICAL(&s_ip_mux);
    memcpy(ip, s_ip, sizeof(ip));
    taskEXIT_CRITICAL(&s_ip_mux);
    if (cap) strlcpy(out, ip, cap);
}

const char *net_ip(void)
{
    static char ui_ip[NET_IP_LEN];
    net_ip_copy(ui_ip, sizeof(ui_ip));
    return ui_ip;
}

void net_ssid(char *out, int cap)
{
    if (cap <= 0) return;
    lock();
    strlcpy(out, s_connected ? s_cur : "", (size_t)cap);
    unlock();
}

int net_rssi(void)
{
    wifi_ap_record_t ap;
    return s_connected && esp_wifi_sta_get_ap_info(&ap) == ESP_OK ? ap.rssi : 0;
}

// ---- requests (UI task) -------------------------------------------------------------------------
void net_setup_active(bool active)
{
    lock();
    s_setup_active = active;
    unlock();
    xEventGroupSetBits(s_ev, EV_REQUEST);
}

void net_scan(void)
{
    lock();
    s_req.scan = true;
    unlock();
    xEventGroupSetBits(s_ev, EV_REQUEST);
}

void net_join(const char *ssid, const char *pass, uint8_t authmode)
{
    lock();
    s_req.join = true;
    s_req.use_saved = wifi_join_uses_saved(pass);
    s_req.authmode = authmode;
    strlcpy(s_req.ssid, ssid ? ssid : "", sizeof(s_req.ssid));
    memset(s_req.pass, 0, sizeof(s_req.pass));
    if (pass) strlcpy(s_req.pass, pass, sizeof(s_req.pass));
    unlock();
    xEventGroupSetBits(s_ev, EV_REQUEST);
}

int net_saved(char ssids[][NET_SSID_LEN], int max)
{
    int order[WIFI_STORE_MAX];
    lock();
    int n = wifi_list_order(&s_list, NULL, 0, order);  // most recent first
    if (n > max) n = max;
    for (int i = 0; i < n; i++) strlcpy(ssids[i], s_list.net[order[i]].ssid, NET_SSID_LEN);
    unlock();
    return n;
}

bool net_forget(const char *ssid)
{
    lock();
    wifi_list_t next = s_list;
    bool ok = wifi_list_forget(&next, ssid) && wifi_store_save(&next);
    if (ok) s_list = next;
    hub_memzero(&next, sizeof(next));
    unlock();
    return ok;
}

void net_ui_ready(void)
{
    lock();
    s_ui_ready = true;
    unlock();
}
