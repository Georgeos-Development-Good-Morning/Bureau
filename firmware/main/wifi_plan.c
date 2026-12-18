// What to try next on Wi-Fi: see wifi_plan.h.
#include "wifi_plan.h"

#include <string.h>

void wifi_plan_init(wifi_plan_t *p, const char *menu_ssid, const char *menu_pass, uint32_t setup_after_ms,
                    uint32_t now_ms)
{
    *p = (wifi_plan_t){.menu_ssid = menu_ssid ? menu_ssid : "",
                       .menu_pass = menu_pass ? menu_pass : "",
                       .setup_after_ms = setup_after_ms,
                       .start_ms = now_ms,
                       .backoff_s = 1};
}

// Both fields in full, so nothing of the last attempt's password stays.
static void fill(wifi_try_t *t, const char *ssid, const char *pass, wifi_from_t from)
{
    memset(t, 0, sizeof(*t));
    memcpy(t->ssid, ssid, strnlen(ssid, WIFI_SSID_MAX));
    memcpy(t->pass, pass, strnlen(pass, WIFI_PASS_MAX));
    t->from = from;
}

bool wifi_plan_any(const wifi_plan_t *p, const wifi_list_t *l)
{
    return l->n > 0 || p->menu_ssid[0];
}

void wifi_plan_round(wifi_plan_t *p, const wifi_list_t *l, const wifi_seen_t *seen, int n_seen)
{
    int order[WIFI_STORE_MAX];
    p->n = (uint8_t)wifi_list_order(l, seen, n_seen, order);
    for (int i = 0; i < p->n; i++) memcpy(p->order[i], l->net[order[i]].ssid, sizeof(p->order[i]));
    p->next = 0;
}

bool wifi_plan_next(wifi_plan_t *p, const wifi_list_t *l, wifi_try_t *out)
{
    while (p->next < p->n) {
        int i = wifi_list_find(l, p->order[p->next++]);
        if (i < 0) continue;  // forgotten meanwhile
        fill(out, l->net[i].ssid, l->net[i].pass, WIFI_FROM_SAVED);
        out->authmode = l->net[i].authmode;
        out->pmf_required = l->net[i].pmf_required;
        return true;
    }
    if (p->next > p->n) return false;
    p->next++;
    // Last the menuconfig network, unless it was already tried with the saved password.
    if (!p->menu_ssid[0] || wifi_list_find(l, p->menu_ssid) >= 0) return false;
    fill(out, p->menu_ssid, p->menu_pass, WIFI_FROM_MENUCONFIG);
    out->authmode = wifi_default_auth(out->pass);
    return true;
}

uint32_t wifi_plan_wait_ms(wifi_plan_t *p)
{
    uint32_t wait = p->backoff_s * 1000u;
    p->backoff_s = p->backoff_s * 2 > WIFI_BACKOFF_MAX_S ? WIFI_BACKOFF_MAX_S : (uint8_t)(p->backoff_s * 2);
    return wait;
}

void wifi_plan_join(const wifi_plan_t *p, const wifi_list_t *l, const char *ssid, const char *typed,
                    uint8_t scanned_auth, wifi_try_t *out)
{
    bool use_saved = wifi_join_uses_saved(typed);
    int i = wifi_list_find(l, ssid);
    const wifi_net_t *saved = i >= 0 ? &l->net[i] : NULL;
    const char *pass = !use_saved                                          ? typed
                       : saved                                             ? saved->pass
                       : p->menu_ssid[0] && strcmp(ssid, p->menu_ssid) == 0 ? p->menu_pass
                                                                           : "";
    fill(out, ssid, pass, WIFI_FROM_SETUP);
    out->authmode = wifi_auth_for_join(out->pass, scanned_auth, saved, saved ? saved->authmode : WIFI_MIN_OPEN,
                                       saved && saved->pmf_required, use_saved, &out->pmf_required);
}

bool wifi_plan_offer_due(const wifi_plan_t *p, const wifi_list_t *l, uint32_t now_ms)
{
    if (p->offered) return false;
    return !wifi_plan_any(p, l) || (!p->ever && now_ms - p->start_ms >= p->setup_after_ms);
}

void wifi_plan_offered(wifi_plan_t *p) { p->offered = true; }

void wifi_plan_setup_opened(wifi_plan_t *p, bool by_itself, uint32_t now_ms)
{
    p->setup_open = true;
    p->setup_offered = by_itself;
    p->setup_held = false;
    if (!by_itself) wifi_plan_setup_touched(p, now_ms);
}

void wifi_plan_setup_touched(wifi_plan_t *p, uint32_t now_ms)
{
    p->setup_held = true;
    p->touched_ms = now_ms;
}

void wifi_plan_setup_closed(wifi_plan_t *p) { p->setup_open = p->setup_offered = p->setup_held = false; }

uint32_t wifi_plan_hold_ms(wifi_plan_t *p, uint32_t now_ms)
{
    if (!p->setup_held) return 0;
    uint32_t since = now_ms - p->touched_ms;
    if (since < WIFI_SETUP_HOLD_MS) return WIFI_SETUP_HOLD_MS - since;
    p->setup_held = false;  // over for good, also once the clock has come round again
    return 0;
}

bool wifi_plan_setup_done(const wifi_plan_t *p) { return p->setup_offered && !p->setup_held; }

wifi_keep_t wifi_plan_connected(wifi_plan_t *p, wifi_list_t *l, const wifi_try_t *t, bool wpa3)
{
    p->backoff_s = 1;
    uint8_t auth = t->authmode;
    bool pmf = t->pmf_required;
    if (t->pass[0] && wpa3) {
        auth = WIFI_MIN_WPA3;
        pmf = true;
    }
    bool joined = t->from == WIFI_FROM_SETUP;
    if (joined && !wifi_list_put(l, t->ssid, t->pass)) return WIFI_KEEP_REFUSED;
    p->ever = true;  // not for a refused one: no later round can try it, so set-up may be needed
    if (t->from == WIFI_FROM_MENUCONFIG) return WIFI_KEEP_AS_IS;  // it is in the firmware already
    bool changed = wifi_list_mark_ok(l, t->ssid) || joined;
    int i = wifi_list_find(l, t->ssid);
    if (i < 0) return WIFI_KEEP_AS_IS;  // forgotten while it connected
    wifi_net_t *net = &l->net[i];
    if (auth > net->authmode || (pmf && !net->pmf_required) || joined) {
        net->authmode = auth;
        net->pmf_required = pmf;
        changed = true;
    }
    return changed ? WIFI_KEEP_SAVE : WIFI_KEEP_AS_IS;
}

void wifi_plan_lost(wifi_plan_t *p) { p->backoff_s = 1; }
