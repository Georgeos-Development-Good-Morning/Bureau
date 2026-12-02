// Pairing: see pair.h. The first half is pure C (host tests: PAIR_HOST_TEST).
#include "pair.h"

#include <string.h>

#include "hub_proto.h"  // hub_token_equal()

// ---- the code state machine -----------------------------------------------------------------
static bool lock_over(const pair_sm_t *s, uint64_t now_ms)
{
    return !s->locked || (now_ms - s->locked_ms) >= PAIR_LOCK_MS;
}

bool pair_sm_can_open(const pair_sm_t *s, uint64_t now_ms)
{
    return lock_over(s, now_ms);
}

static bool six_digits(const char *code)
{
    if (!code) return false;
    for (int i = 0; i < PAIR_CODE_LEN; i++) {
        if (code[i] < '0' || code[i] > '9') return false;
    }
    return code[PAIR_CODE_LEN] == 0;
}

bool pair_sm_open(pair_sm_t *s, const char *code, uint64_t now_ms)
{
    if (!lock_over(s, now_ms) || !six_digits(code)) return false;
    memset(s, 0, sizeof(*s));
    memcpy(s->code, code, PAIR_CODE_LEN + 1);
    s->opened_ms = now_ms;
    s->active = true;
    return true;
}

void pair_sm_close(pair_sm_t *s)
{
    // Keep a lockout running: closing and reopening the screen must not reset it.
    s->active = false;
    hub_memzero(s->code, sizeof(s->code));
}

pair_result_t pair_sm_try(pair_sm_t *s, const char *code, uint64_t now_ms)
{
    if (!lock_over(s, now_ms)) return PAIR_LOCKED;
    if (!s->active) return PAIR_CLOSED;
    if ((now_ms - s->opened_ms) >= PAIR_VALID_MS) {
        pair_sm_close(s);
        return PAIR_CLOSED;
    }
    // Constant time; anything that isn't exactly six digits is simply wrong.
    bool ok = hub_token_equal(code, s->code);
    if (ok) {
        pair_sm_close(s);  // single use
        return PAIR_OK;
    }
    if (++s->fails >= PAIR_MAX_FAILS) {
        pair_sm_close(s);  // burned: guessing on needs a new code, after the lockout
        s->locked = true;
        s->locked_ms = now_ms;
        return PAIR_LOCKED;
    }
    return PAIR_WRONG;
}

int pair_sm_code_left_s(pair_sm_t *s, uint64_t now_ms)
{
    if (!s->active) return 0;
    uint64_t used = now_ms - s->opened_ms;
    if (used >= PAIR_VALID_MS) {
        pair_sm_close(s);
        return 0;
    }
    return (int)((PAIR_VALID_MS - used + 999) / 1000);
}

int pair_sm_lock_left_s(const pair_sm_t *s, uint64_t now_ms)
{
    if (lock_over(s, now_ms)) return 0;
    return (int)((PAIR_LOCK_MS - (now_ms - s->locked_ms) + 999) / 1000);
}

bool pair_code_from_random(uint32_t r, char out[PAIR_CODE_LEN + 1])
{
    if (r >= 4294000000u) return false;  // 4,294,000,000 = the largest multiple of 10^6 below 2^32
    r %= 1000000u;
    for (int i = PAIR_CODE_LEN - 1; i >= 0; i--) {
        out[i] = (char)('0' + r % 10);
        r /= 10;
    }
    out[PAIR_CODE_LEN] = 0;
    return true;
}

// ---- paired computers -----------------------------------------------------------------------
bool pair_list_match(const pair_list_t *l, const char *token)
{
    if (!l || !token) return false;
    bool any = false;
    for (int i = 0; i < PAIR_MAX_COMPANIONS; i++) {
        // Every slot is compared, used or not (an unused slot's token is "": never equal).
        any |= hub_token_equal(token, i < l->n ? l->c[i].token : "");
    }
    return any;
}

void pair_list_add(pair_list_t *l, const char *name, const char *token)
{
    if (!l || !token) return;
    if (!name || !name[0]) name = "computer";
    for (int i = 0; i < l->n; i++) {
        if (strncmp(l->c[i].name, name, PAIR_NAME_LEN) == 0) {
            pair_list_remove(l, i);
            break;
        }
    }
    if (l->n >= PAIR_MAX_COMPANIONS) pair_list_remove(l, 0);
    pair_companion_t *c = &l->c[l->n++];
    memset(c, 0, sizeof(*c));
    strncpy(c->name, name, PAIR_NAME_LEN - 1);
    strncpy(c->token, token, PAIR_TOKEN_HEX);
}

bool pair_list_remove(pair_list_t *l, int i)
{
    if (!l || i < 0 || i >= l->n) return false;
    memmove(&l->c[i], &l->c[i + 1], (size_t)(l->n - i - 1) * sizeof(l->c[0]));
    l->n--;
    hub_memzero(&l->c[l->n], sizeof(l->c[0]));
    return true;
}

void pair_token_hex(const uint8_t raw[PAIR_TOKEN_BYTES], char out[PAIR_TOKEN_HEX + 1])
{
    static const char HEX[] = "0123456789abcdef";
    for (int i = 0; i < PAIR_TOKEN_BYTES; i++) {
        out[2 * i] = HEX[raw[i] >> 4];
        out[2 * i + 1] = HEX[raw[i] & 15];
    }
    out[PAIR_TOKEN_HEX] = 0;
}

bool pair_list_valid(const pair_list_t *l)
{
    if (!l || l->n < 0 || l->n > PAIR_MAX_COMPANIONS) return false;
    for (int i = 0; i < l->n; i++) {
        const pair_companion_t *c = &l->c[i];
        if (memchr(c->name, 0, sizeof(c->name)) == NULL) return false;
        if (c->token[PAIR_TOKEN_HEX] != 0) return false;
        for (int k = 0; k < PAIR_TOKEN_HEX; k++) {
            char h = c->token[k];
            if (!((h >= '0' && h <= '9') || (h >= 'a' && h <= 'f'))) return false;
        }
    }
    return true;
}

#ifndef PAIR_HOST_TEST
// ---- on the board -----------------------------------------------------------------------------
#include "esp_log.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "nvs.h"
#include "sdkconfig.h"
#include "tls_identity.h"

static const char *TAG = "pair";

// Guards everything below: the UI task opens / closes codes, the web server task tries them.
static SemaphoreHandle_t s_lock;
static pair_sm_t s_sm;
static pair_list_t s_list;
static bool s_revoked[PAIR_MAX_COMPANIONS];  // immediately denied in RAM while an NVS removal is still unsaved
static uint32_t s_cred_epoch;
static bool s_just_paired;
static char s_paired_name[PAIR_NAME_LEN];

static uint64_t now_ms(void) { return (uint64_t)(esp_timer_get_time() / 1000); }

static void lock(void) { xSemaphoreTake(s_lock, portMAX_DELAY); }
static void unlock(void) { xSemaphoreGive(s_lock); }

static void active_list(pair_list_t *out)
{
    memset(out, 0, sizeof(*out));
    for (int i = 0; i < s_list.n; i++) {
        if (!s_revoked[i]) out->c[out->n++] = s_list.c[i];
    }
}

// Written only when a computer is paired or forgotten: rare, so no coalescing is needed.
static bool save_list(const pair_list_t *list)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, pairing not saved");
        return false;
    }
    bool ok = nvs_set_blob(h, "paired", list, sizeof(*list)) == ESP_OK && nvs_commit(h) == ESP_OK;
    if (!ok) ESP_LOGW(TAG, "paired computers not saved");
    nvs_close(h);
    return ok;
}

uint32_t pair_cred_epoch(void)
{
    return __atomic_load_n(&s_cred_epoch, __ATOMIC_ACQUIRE);
}

static void credentials_changed(void)
{
    __atomic_add_fetch(&s_cred_epoch, 1, __ATOMIC_RELEASE);
}

void pair_init(void)
{
    s_lock = xSemaphoreCreateMutex();
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return;  // nothing saved yet
    size_t len = sizeof(s_list);
    if (nvs_get_blob(h, "paired", &s_list, &len) != ESP_OK || len != sizeof(s_list) || !pair_list_valid(&s_list)) {
        memset(&s_list, 0, sizeof(s_list));
    }
    nvs_close(h);
    ESP_LOGI(TAG, "%d paired computer(s)", s_list.n);
}

bool pair_open(char code_out[PAIR_CODE_LEN + 1])
{
    char code[PAIR_CODE_LEN + 1];
    while (!pair_code_from_random(esp_random(), code)) {
    }
    lock();
    bool ok = tls_identity_pairing_ready() && pair_sm_open(&s_sm, code, now_ms());
    if (ok) {
        s_just_paired = false;
        memcpy(code_out, code, sizeof(code));
    }
    unlock();
    hub_memzero(code, sizeof(code));
    return ok;
}

void pair_close(void)
{
    lock();
    pair_sm_close(&s_sm);
    unlock();
}

void pair_status(pair_status_t *st)
{
    uint64_t now = now_ms();
    lock();
    st->code_left_s = pair_sm_code_left_s(&s_sm, now);
    st->active = s_sm.active && st->code_left_s > 0;
    st->lock_left_s = pair_sm_lock_left_s(&s_sm, now);
    st->locked = st->lock_left_s > 0;
    st->just_paired = s_just_paired;
    memcpy(st->paired_name, s_paired_name, sizeof(s_paired_name));
    unlock();
}

int pair_names(char names[][PAIR_NAME_LEN], int max)
{
    lock();
    int n = s_list.n < max ? s_list.n : max;
    for (int i = 0; i < n; i++) memcpy(names[i], s_list.c[i].name, PAIR_NAME_LEN);
    unlock();
    return n;
}

bool pair_forget(const char *name)
{
    lock();
    int i = 0;
    while (i < s_list.n && strcmp(s_list.c[i].name, name) != 0) i++;
    if (i >= s_list.n) {
        unlock();
        return false;
    }
    if (!s_revoked[i]) {
        s_revoked[i] = true;
        credentials_changed();
    }
    pair_list_t next;
    active_list(&next);
    bool ok = save_list(&next);
    if (ok) {
        s_list = next;
        memset(s_revoked, 0, sizeof(s_revoked));
    }
    hub_memzero(&next, sizeof(next));
    unlock();
    return ok;
}

bool pair_forget_all(void)
{
    lock();
    pair_sm_close(&s_sm);
    s_just_paired = false;
    bool had_active = false;
    for (int i = 0; i < s_list.n; i++) {
        if (!s_revoked[i]) {
            s_revoked[i] = true;
            had_active = true;
        }
    }
    if (had_active) credentials_changed();
    pair_list_t empty = {0};
    bool ok = save_list(&empty);
    if (ok) {
        hub_memzero(&s_list, sizeof(s_list));
        memset(s_revoked, 0, sizeof(s_revoked));
    }
    unlock();
    return ok;
}

bool pair_no_credentials(void)
{
    bool kconfig_default = CONFIG_BUREAU_TOKEN[0] == 0 || strcmp(CONFIG_BUREAU_TOKEN, "change-me") == 0;
    lock();
    bool none = true;
    for (int i = 0; i < s_list.n; i++) {
        if (!s_revoked[i]) none = false;
    }
    unlock();
    return kconfig_default && none;
}

pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1])
{
    lock();
    pair_result_t r = tls_identity_pairing_ready() ? pair_sm_try(&s_sm, code, now_ms()) : PAIR_CLOSED;
    if (r == PAIR_OK) {
        uint8_t raw[PAIR_TOKEN_BYTES];
        esp_fill_random(raw, sizeof(raw));  // hardware RNG (Wi-Fi is on, so it is a true RNG)
        pair_token_hex(raw, token_out);
        hub_memzero(raw, sizeof(raw));
        pair_list_t next;
        active_list(&next);
        pair_list_add(&next, name, token_out);
        if (save_list(&next)) {
            s_list = next;
            memset(s_revoked, 0, sizeof(s_revoked));
            credentials_changed();
            s_just_paired = true;
            memcpy(s_paired_name, s_list.c[s_list.n - 1].name, sizeof(s_paired_name));
        } else {
            hub_memzero(token_out, PAIR_TOKEN_HEX + 1);
            r = PAIR_STORAGE;
        }
        hub_memzero(&next, sizeof(next));
    }
    unlock();
    // The token itself is never logged.
    if (r == PAIR_OK) ESP_LOGI(TAG, "paired a computer");
    else ESP_LOGW(TAG, "pairing refused (%s)", r == PAIR_WRONG ? "wrong code" : r == PAIR_LOCKED ? "locked" :
                  r == PAIR_STORAGE ? "storage failed" : "no code shown");
    return r;
}

bool pair_token_ok(const char *token)
{
    lock();
    bool ok = false;
    for (int i = 0; i < PAIR_MAX_COMPANIONS; i++) {
        const char *want = (i < s_list.n && !s_revoked[i]) ? s_list.c[i].token : "";
        ok |= hub_token_equal(token, want);
    }
    unlock();
    return ok;
}
#endif  // PAIR_HOST_TEST
