// Saved Wi-Fi networks. See wifi_store.h.
#include "wifi_store.h"

#include <string.h>

// v2 uses the two alignment bytes before last_ok in the v1 blob.
_Static_assert(offsetof(wifi_net_t, last_ok) == 100 && sizeof(wifi_net_t) == 104, "saved network layout");
_Static_assert(offsetof(wifi_list_t, net) == 8 && sizeof(wifi_list_t) == 528, "Wi-Fi blob layout");

bool wifi_ssid_valid(const char *ssid)
{
    if (!ssid) return false;
    size_t n = strnlen(ssid, WIFI_SSID_MAX + 1);
    if (n == 0 || n > WIFI_SSID_MAX) return false;
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)ssid[i];
        if (c < 0x20 || c == 0x7f) return false;
    }
    return true;
}

static bool is_hex(char c)
{
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
}

bool wifi_pass_valid(const char *pass)
{
    if (!pass) return false;
    size_t n = strnlen(pass, WIFI_PASS_MAX + 1);
    if (n > WIFI_PASS_MAX) return false;
    if (n == WIFI_PASS_MAX) {
        for (size_t i = 0; i < n; i++) {
            if (!is_hex(pass[i])) return false;
        }
        return true;
    }
    if (n != 0 && n != 5 && n != 13 && n < 8) return false;
    for (size_t i = 0; i < n; i++) {
        if (pass[i] < 0x20 || pass[i] > 0x7e) return false;
    }
    return true;
}

uint8_t wifi_default_auth(const char *pass)
{
    if (!pass || !pass[0]) return WIFI_MIN_OPEN;
    return strlen(pass) == 5 ? WIFI_MIN_WEP : WIFI_MIN_WPA2;
}

uint8_t wifi_auth_for_join(const char *pass, uint8_t scanned_auth, bool has_saved,
                           uint8_t saved_auth, bool saved_pmf, bool use_saved, bool *pmf_required)
{
    if (scanned_auth > WIFI_MIN_WPA3) scanned_auth = WIFI_MIN_WPA2;
    if (saved_auth > WIFI_MIN_WPA3) saved_auth = WIFI_MIN_WPA2;
    size_t len = pass ? strlen(pass) : 0;
    if (len == 0) {
        if (pmf_required) *pmf_required = false;
        return WIFI_MIN_OPEN;
    }
    bool pmf = false;
    uint8_t auth = wifi_default_auth(pass);
    if (use_saved && has_saved) {
        auth = saved_auth;
        pmf = saved_pmf;
        if (scanned_auth > auth) {
            auth = scanned_auth;
            if (auth == WIFI_MIN_WPA3) pmf = true;
        }
    } else if (scanned_auth == WIFI_MIN_WEP && (len == 5 || len == 13)) {
        // Explicit WEP selection from a scan allows ambiguous 13-byte WEP keys.
        auth = WIFI_MIN_WEP;
        pmf = false;
    } else {
        if (scanned_auth > auth) auth = scanned_auth;
        if (has_saved && saved_auth > auth) {
            auth = saved_auth;
            pmf = saved_pmf;
        }
        if (auth == WIFI_MIN_WPA3) pmf = true;
    }
    if (pmf_required) *pmf_required = pmf;
    return auth;
}

bool wifi_join_uses_saved(const char *pass)
{
    return !pass || !pass[0];
}

int wifi_list_find(const wifi_list_t *l, const char *ssid)
{
    if (!l || !ssid) return -1;
    for (int i = 0; i < l->n; i++) {
        if (strncmp(l->net[i].ssid, ssid, sizeof(l->net[i].ssid)) == 0) return i;
    }
    return -1;
}

bool wifi_list_put(wifi_list_t *l, const char *ssid, const char *pass)
{
    if (!l || !wifi_ssid_valid(ssid) || !wifi_pass_valid(pass)) return false;
    int i = wifi_list_find(l, ssid);
    if (i < 0) {
        if (l->n < WIFI_STORE_MAX) {
            i = l->n++;
        } else {
            i = 0;  // the least recently connected makes room
            for (int k = 1; k < l->n; k++) {
                if (l->net[k].last_ok < l->net[i].last_ok) i = k;
            }
        }
        memset(&l->net[i], 0, sizeof(l->net[i]));
        strncpy(l->net[i].ssid, ssid, WIFI_SSID_MAX);
    }
    memset(l->net[i].pass, 0, sizeof(l->net[i].pass));
    strncpy(l->net[i].pass, pass, WIFI_PASS_MAX);
    l->net[i].authmode = wifi_default_auth(pass);
    l->net[i].pmf_required = false;
    l->version = WIFI_STORE_VERSION;
    return true;
}

bool wifi_list_forget(wifi_list_t *l, const char *ssid)
{
    int i = wifi_list_find(l, ssid);
    if (i < 0) return false;
    memmove(&l->net[i], &l->net[i + 1], (size_t)(l->n - i - 1) * sizeof(l->net[0]));
    l->n--;
    memset(&l->net[l->n], 0, sizeof(l->net[0]));  // no password left behind in the blob
    return true;
}

bool wifi_list_mark_ok(wifi_list_t *l, const char *ssid)
{
    int i = wifi_list_find(l, ssid);
    if (i < 0) return false;
    if (l->net[i].last_ok != 0 && l->net[i].last_ok == l->seq) return false;  // already the most recent
    l->net[i].last_ok = ++l->seq;
    return true;
}

bool wifi_list_valid(const wifi_list_t *l)
{
    if (!l || l->version != WIFI_STORE_VERSION || l->n > WIFI_STORE_MAX) return false;
    for (int i = 0; i < l->n; i++) {
        const wifi_net_t *w = &l->net[i];
        if (memchr(w->ssid, 0, sizeof(w->ssid)) == NULL || memchr(w->pass, 0, sizeof(w->pass)) == NULL) return false;
        if (!wifi_ssid_valid(w->ssid) || !wifi_pass_valid(w->pass) || w->last_ok > l->seq) return false;
        if (w->authmode > WIFI_MIN_WPA3 || w->pmf_required > 1) return false;
        if ((w->authmode == WIFI_MIN_OPEN) != (w->pass[0] == 0)) return false;
        if (w->authmode == WIFI_MIN_WPA3 && !w->pmf_required) return false;
    }
    return true;
}

bool wifi_list_upgrade(wifi_list_t *l)
{
    if (!l) return false;
    if (l->version == 1 && l->n <= WIFI_STORE_MAX) {
        for (int i = 0; i < l->n; i++) {
            wifi_net_t *w = &l->net[i];
            if (!wifi_pass_valid(w->pass)) return false;
            w->authmode = wifi_default_auth(w->pass);
            w->pmf_required = false;
        }
        l->version = WIFI_STORE_VERSION;
    }
    return wifi_list_valid(l);
}

int wifi_list_order(const wifi_list_t *l, const wifi_seen_t *seen, int n_seen, int *order)
{
    if (!l || !order) return 0;
    int rssi[WIFI_STORE_MAX];
    bool vis[WIFI_STORE_MAX];
    int n = l->n > WIFI_STORE_MAX ? WIFI_STORE_MAX : l->n;
    for (int i = 0; i < n; i++) {
        vis[i] = false;
        rssi[i] = -1000;
        for (int k = 0; seen && k < n_seen; k++) {
            if (strncmp(seen[k].ssid, l->net[i].ssid, sizeof(seen[k].ssid)) == 0 && (!vis[i] || seen[k].rssi > rssi[i])) {
                vis[i] = true;  // the strongest access point with that name
                rssi[i] = seen[k].rssi;
            }
        }
        order[i] = i;
    }
    // Insertion sort: five items at most.
    for (int a = 1; a < n; a++) {
        int x = order[a], b = a - 1;
        while (b >= 0) {
            int y = order[b];
            bool before = vis[x] != vis[y]                             ? vis[x]
                          : l->net[x].last_ok != l->net[y].last_ok     ? l->net[x].last_ok > l->net[y].last_ok
                                                                       : rssi[x] > rssi[y];
            if (!before) break;
            order[b + 1] = y;
            b--;
        }
        order[b + 1] = x;
    }
    return n;
}

void wifi_save_edited(wifi_save_t *s, uint32_t now_ms) { pending_save_edited(&s->p, now_ms); }

int32_t wifi_save_due_ms(const wifi_save_t *s, uint32_t now_ms) { return pending_save_due_ms(&s->p, now_ms); }

uint32_t wifi_save_wait_ms(const wifi_save_t *s, uint32_t now_ms, uint32_t ms)
{
    int32_t due = pending_save_due_ms(&s->p, now_ms);
    return due >= 0 && (uint32_t)due < ms ? (uint32_t)due : ms;
}

bool wifi_save_flush(wifi_save_t *s, const wifi_list_t *l, uint32_t now_ms, wifi_write_fn write)
{
    if (!pending_save_begin(&s->p)) return true;
    bool ok = write(l);
    pending_save_done(&s->p, now_ms, ok);
    return ok;
}

#ifndef WIFI_STORE_HOST_TEST
// ---- NVS --------------------------------------------------------------------------------------
#include "esp_log.h"
#include "nvs.h"
#include "nvs_blob.h"

static const char *TAG = "wifi_store";

void wifi_store_load(wifi_list_t *l)
{
    memset(l, 0, sizeof(*l));
    l->version = WIFI_STORE_VERSION;
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return;
    size_t len = sizeof(*l);
    esp_err_t err = nvs_get_blob(h, "wifi_nets", l, &len);
    nvs_close(h);
    if (err != ESP_OK || len != sizeof(*l) || !wifi_list_upgrade(l)) {
        if (err == ESP_OK) ESP_LOGW(TAG, "saved networks unreadable, ignored");
        memset(l, 0, sizeof(*l));
        l->version = WIFI_STORE_VERSION;
    }
}

// Only called when the list really changed (added, forgotten, or a different
// network connected), so flash sees a handful of writes, not one per boot.
bool wifi_store_save(const wifi_list_t *l)
{
    return nvs_blob_save("wifi_nets", l, sizeof(*l), "the Wi-Fi networks");
}
#endif
