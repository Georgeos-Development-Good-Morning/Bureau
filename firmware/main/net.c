// Adapted from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// The radio. One task ("net") drives Wi-Fi: it makes the attempts wifi_plan.c chooses, waits
// for the connection to drop, and serves the set-up screen's scan / join requests in between.
// The event handler only records what happened and wakes the task.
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
#include "wifi_plan.h"
#include "wifi_store.h"

static const char *TAG = "net";

#define CONNECT_TIMEOUT_MS 15000  // association + DHCP

// EV_REQUEST: the set-up screen wants the radio now, so it cuts an attempt short. EV_SCREEN: it
// opened or closed, which only ends a wait between rounds.
// EV_SAVE: a write of the saved list failed outside this task (net_forget, net_flush), so the retry
// is due sooner than the wait this task is in; it only wakes the waits, never cuts an attempt.
enum { EV_GOT_IP = 1 << 0, EV_DISCONNECTED = 1 << 1, EV_REQUEST = 1 << 2, EV_SCREEN = 1 << 3, EV_SAVE = 1 << 4 };

static volatile bool s_connected;
static char s_ip[NET_IP_LEN];
static portMUX_TYPE s_ip_mux = portMUX_INITIALIZER_UNLOCKED;
static volatile int s_reason;
static EventGroupHandle_t s_ev;

// Guards everything below. Never held while calling into the UI.
static SemaphoreHandle_t s_mx;
static wifi_list_t s_list;
// The saved list is a Pending save (wifi_store.h): written when it changes, and a write that
// fails is tried again by the net task. Guarded by the lock with s_list.
static wifi_save_t s_save = WIFI_SAVE_INIT;
static char s_cur[NET_SSID_LEN];
static bool s_ui_ready;
static wifi_plan_t s_plan;
// Scan results and the network being tried: PSRAM, allocated when the task starts
// (internal RAM is the scarce kind). Only the net task touches them.
static net_ap_t *s_aps;
static wifi_seen_t *s_seen;
static struct {
    bool scan, join;
    uint8_t authmode;
    char ssid[NET_SSID_LEN];
    char pass[WIFI_PASS_MAX + 1];
} s_req;

static void lock(void) { xSemaphoreTake(s_mx, portMAX_DELAY); }
static void unlock(void) { xSemaphoreGive(s_mx); }
static uint32_t now_ms(void) { return (uint32_t)(esp_timer_get_time() / 1000); }

// The list changed: written now. False: the write failed and is still pending (the net task tries
// again). With the lock held; the flash write holds it, as the saves always have, and nothing in
// here calls the UI.
static bool save_list_locked(void)
{
    wifi_save_edited(&s_save, now_ms());
    return wifi_save_flush(&s_save, &s_list, now_ms(), wifi_store_save);
}

// A write that failed earlier is due: tried again. Called from the net task between its waits.
static void retry_save(void)
{
    lock();
    if (wifi_save_due_ms(&s_save, now_ms()) == 0) wifi_save_flush(&s_save, &s_list, now_ms(), wifi_store_save);
    unlock();
}

// A wait of `ms` (or forever) that does not outlast the next retry of the write.
static uint32_t wait_capped(uint32_t ms)
{
    lock();
    uint32_t r = wifi_save_wait_ms(&s_save, now_ms(), ms);
    unlock();
    return r;
}

// ---- events ----------------------------------------------------------------------------------
// Each SNTP sync also sets the clock chip of a board that has one (board_caps.h); this one doesn't.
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
static int try_connect(const wifi_try_t *t, bool abortable)
{
    drop_connection();
    wifi_config_t cfg = {0};
    memcpy(cfg.sta.ssid, t->ssid, strnlen(t->ssid, sizeof(cfg.sta.ssid)));
    // A 64-character password is a raw PSK, which fills the field without a final 0.
    memcpy(cfg.sta.password, t->pass, strnlen(t->pass, sizeof(cfg.sta.password)));
    static const wifi_auth_mode_t min_auth[] = {WIFI_AUTH_OPEN, WIFI_AUTH_WEP, WIFI_AUTH_WPA2_PSK, WIFI_AUTH_WPA3_PSK};
    cfg.sta.threshold.authmode = min_auth[t->authmode > WIFI_MIN_WPA3 ? WIFI_MIN_WPA2 : t->authmode];
    cfg.sta.pmf_cfg.capable = true;
    cfg.sta.pmf_cfg.required = t->pmf_required;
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
        strlcpy(s_cur, t->ssid, sizeof(s_cur));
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

// The attempt connected: remembers what it taught, saved when the list changed. Returns
// NET_JOIN_OK, or NET_JOIN_NOT_SAVED.
static int keep(const wifi_try_t *t)
{
    wifi_ap_record_t ap;
    bool wpa3 = esp_wifi_sta_get_ap_info(&ap) == ESP_OK && ap.authmode == WIFI_AUTH_WPA3_PSK;
    lock();
    wifi_keep_t k = wifi_plan_connected(&s_plan, &s_list, t, wpa3);
    bool ok = k == WIFI_KEEP_AS_IS || (k == WIFI_KEEP_SAVE && save_list_locked());
    unlock();
    return ok ? NET_JOIN_OK : NET_JOIN_NOT_SAVED;
}

// ---- requests from the set-up screen ------------------------------------------------------------
// `t`: the task's one attempt, lent so that its stack holds a single copy of a password.
static void serve_requests(wifi_try_t *t)
{
    for (;;) {
        // Cleared before reading, so a request made meanwhile sets it again.
        xEventGroupClearBits(s_ev, EV_REQUEST);
        lock();
        bool do_scan = s_req.scan, do_join = s_req.join;
        s_req.scan = s_req.join = false;
        if (do_join) {
            wifi_plan_join(&s_plan, &s_list, s_req.ssid, s_req.pass, s_req.authmode, t);
            hub_memzero(s_req.pass, sizeof(s_req.pass));
        }
        unlock();
        if (!do_scan && !do_join) return;

        if (do_scan) {
            int n = scan(s_aps, NET_SCAN_MAX);
            if (ui_ready()) {
                display_lock();
                ui_wifi_scan_done(s_aps, n);
                display_unlock();
            }
        }
        if (do_join) {
            int r = try_connect(t, false);
            if (r == NET_JOIN_OK) r = keep(t);
            hub_memzero(t->pass, sizeof(t->pass));
            if (ui_ready()) {
                display_lock();
                ui_wifi_join_done(r, t->ssid);
                ui_wifi_changed();
                display_unlock();
            }
        }
    }
}

// ---- the task ------------------------------------------------------------------------------------
static void offer_setup(void)
{
    if (!ui_ready()) return;
    lock();
    bool due = wifi_plan_offer_due(&s_plan, &s_list, now_ms());
    unlock();
    if (!due) return;
    display_lock();
    bool shown = ui_wifi_offer_setup();
    display_unlock();
    if (!shown) return;  // asked again after the next round
    ESP_LOGI(TAG, "no working network: offering Wi-Fi set-up");
    lock();
    wifi_plan_offered(&s_plan);
    unlock();
}

// A round connected. The plan is asked under the display lock, so that a touch can't come between
// its answer and the screen closing.
static void round_connected(void)
{
    if (!ui_ready()) return;
    display_lock();
    lock();
    bool over = wifi_plan_setup_done(&s_plan);
    unlock();
    if (over) ui_wifi_offer_over();
    ui_wifi_changed();
    display_unlock();
}

// How long the rounds still wait for the person using the set-up screen.
static uint32_t hold_ms(void)
{
    lock();
    uint32_t ms = wifi_plan_hold_ms(&s_plan, now_ms());
    unlock();
    return ms;
}

// Waits `ms` for the set-up screen (EV_REQUEST, EV_SCREEN). A retry of the list's write falling due,
// or a failed write elsewhere (EV_SAVE), wakes it only to retry: the wait goes on to its end.
static void wait_between_rounds(uint32_t ms)
{
    const uint32_t end = now_ms() + ms;
    for (;;) {
        xEventGroupClearBits(s_ev, EV_SAVE);
        retry_save();
        int32_t left = (int32_t)(end - now_ms());
        if (left <= 0) break;
        // + 1: never short of a tick.
        EventBits_t got = xEventGroupWaitBits(s_ev, EV_REQUEST | EV_SCREEN | EV_SAVE, pdFALSE, pdFALSE,
                                              pdMS_TO_TICKS(wait_capped((uint32_t)left)) + 1);
        if (got & (EV_REQUEST | EV_SCREEN)) break;
    }
    xEventGroupClearBits(s_ev, EV_SCREEN);
}

// One round: every candidate once. True: connected.
static bool try_round(wifi_try_t *t)
{
    int n_ap = scan(s_aps, NET_SCAN_MAX);
    for (int i = 0; i < n_ap; i++) {
        strlcpy(s_seen[i].ssid, s_aps[i].ssid, sizeof(s_seen[i].ssid));
        s_seen[i].rssi = s_aps[i].rssi;
    }
    lock();
    wifi_plan_round(&s_plan, &s_list, s_seen, n_ap);
    unlock();
    for (;;) {
        // The set-up screen wants the radio, or someone started using it meanwhile.
        if ((xEventGroupGetBits(s_ev) & EV_REQUEST) || hold_ms() > 0) return false;
        lock();
        bool more = wifi_plan_next(&s_plan, &s_list, t);
        unlock();
        if (!more) return false;
        bool ok = try_connect(t, true) == NET_JOIN_OK;
        if (ok) keep(t);
        hub_memzero(t->pass, sizeof(t->pass));
        if (ok) return true;
    }
}

static void net_task(void *arg)
{
    wifi_try_t t;
    for (;;) {
        serve_requests(&t);
        xEventGroupClearBits(s_ev, EV_SAVE);
        retry_save();

        if (s_connected) {
            // Wait for the link to drop, or for the set-up screen; or for a failed write of the
            // list to be due again.
            uint32_t retry_in = wait_capped(UINT32_MAX);
            EventBits_t got = xEventGroupWaitBits(s_ev, EV_DISCONNECTED | EV_REQUEST | EV_SAVE, pdFALSE, pdFALSE,
                                                  retry_in == UINT32_MAX ? portMAX_DELAY : pdMS_TO_TICKS(retry_in) + 1);
            if (got & EV_DISCONNECTED) {
                xEventGroupClearBits(s_ev, EV_DISCONNECTED | EV_SCREEN);
                ESP_LOGW(TAG, "wifi disconnected (reason %d)", s_reason);
                lock();
                s_cur[0] = 0;
                wifi_plan_lost(&s_plan);
                unlock();
                post_changed();
            }
            continue;
        }

        lock();
        bool any = wifi_plan_any(&s_plan, &s_list);
        unlock();
        if (!any) {
            offer_setup();  // nothing to connect to
            wait_between_rounds(5000);
            continue;
        }
        uint32_t hold = hold_ms();
        if (hold > 0) {
            wait_between_rounds(hold);  // a touch meanwhile makes it longer: asked again
            continue;
        }

        if (try_round(&t)) {
            round_connected();
            continue;
        }
        offer_setup();
        lock();
        uint32_t wait = wifi_plan_wait_ms(&s_plan);
        unlock();
        wait_between_rounds(wait);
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
    wifi_plan_init(&s_plan, CONFIG_BUREAU_WIFI_SSID, CONFIG_BUREAU_WIFI_PASSWORD,
                   CONFIG_BUREAU_WIFI_SETUP_AFTER_S * 1000u, now_ms());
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
void net_setup_opened(bool by_itself)
{
    lock();
    wifi_plan_setup_opened(&s_plan, by_itself, now_ms());
    unlock();
    xEventGroupSetBits(s_ev, EV_SCREEN);
}

void net_setup_touched(void)
{
    lock();
    wifi_plan_setup_touched(&s_plan, now_ms());
    unlock();
}

void net_setup_closed(void)
{
    lock();
    wifi_plan_setup_closed(&s_plan);
    unlock();
    xEventGroupSetBits(s_ev, EV_SCREEN);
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
    // Forgotten in the list at once; if the flash refuses it is written again by itself, and a
    // restart in between brings the network back (the caller says the change was not saved).
    bool ok = wifi_list_forget(&s_list, ssid) && save_list_locked();
    unlock();
    if (!ok) xEventGroupSetBits(s_ev, EV_SAVE);  // the retry is due soon: wake the net task
    return ok;
}

void net_flush(void)
{
    lock();
    bool ok = wifi_save_flush(&s_save, &s_list, now_ms(), wifi_store_save);
    unlock();
    if (ok) return;
    ESP_LOGW(TAG, "the saved Wi-Fi networks could not be written before the restart");
    xEventGroupSetBits(s_ev, EV_SAVE);  // no restart after all (another save failed): keep trying
}

void net_ui_ready(void)
{
    lock();
    s_ui_ready = true;
    unlock();
}
