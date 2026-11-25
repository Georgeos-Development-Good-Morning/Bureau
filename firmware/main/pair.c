// Pairing: see pair.h. The first half is pure C (host tests: PAIR_HOST_TEST).
#include "pair.h"

#include <string.h>

#include "hub_server.h"  // hub_token_equal()

// ---- the code state machine -----------------------------------------------------------------
static bool lock_over(const pair_sm_t *s, uint32_t now_ms)
{
    return !s->locked || (uint32_t)(now_ms - s->locked_ms) >= PAIR_LOCK_MS;
}

bool pair_sm_can_open(const pair_sm_t *s, uint32_t now_ms)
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

bool pair_sm_open(pair_sm_t *s, const char *code, uint32_t now_ms)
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
    memset(s->code, 0, sizeof(s->code));
}

pair_result_t pair_sm_try(pair_sm_t *s, const char *code, uint32_t now_ms)
{
    if (!lock_over(s, now_ms)) return PAIR_LOCKED;
    if (!s->active) return PAIR_CLOSED;
    if ((uint32_t)(now_ms - s->opened_ms) >= PAIR_VALID_MS) {
        pair_sm_close(s);
        return PAIR_CLOSED;
    }
    // Constant time; anything that isn't exactly six digits is simply wrong.
    bool ok = hub_token_equal(code ? code : "", s->code) && six_digits(code);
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

int pair_sm_code_left_s(const pair_sm_t *s, uint32_t now_ms)
{
    if (!s->active) return 0;
    uint32_t used = now_ms - s->opened_ms;
    return used >= PAIR_VALID_MS ? 0 : (int)((PAIR_VALID_MS - used + 999) / 1000);
}

int pair_sm_lock_left_s(const pair_sm_t *s, uint32_t now_ms)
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
        bool eq = hub_token_equal(token, i < l->n ? l->c[i].token : "");
        any |= eq;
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
    memset(&l->c[l->n], 0, sizeof(l->c[0]));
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

static const char *TAG = "pair";

// Guards everything below: the UI task opens / closes codes, the web server task tries them.
static SemaphoreHandle_t s_lock;
static pair_sm_t s_sm;
static pair_list_t s_list;
static bool s_just_paired;
static char s_paired_name[PAIR_NAME_LEN];

static uint32_t now_ms(void) { return (uint32_t)(esp_timer_get_time() / 1000); }

static void lock(void) { xSemaphoreTake(s_lock, portMAX_DELAY); }
static void unlock(void) { xSemaphoreGive(s_lock); }

// Written only when a computer is paired or forgotten: rare, so no coalescing is needed.
static void save_list(void)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, pairing not saved");
        return;
    }
    if (nvs_set_blob(h, "paired", &s_list, sizeof(s_list)) != ESP_OK || nvs_commit(h) != ESP_OK) {
        ESP_LOGW(TAG, "pairing not saved");
    }
    nvs_close(h);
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
    bool ok = pair_sm_open(&s_sm, code, now_ms());
    if (ok) {
        s_just_paired = false;
        memcpy(code_out, code, sizeof(code));
    }
    unlock();
    memset(code, 0, sizeof(code));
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
    uint32_t now = now_ms();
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

bool pair_forget(int i)
{
    lock();
    bool ok = pair_list_remove(&s_list, i);
    if (ok) save_list();
    unlock();
    return ok;
}

bool pair_no_credentials(void)
{
    bool kconfig_default = CONFIG_BUREAU_TOKEN[0] == 0 || strcmp(CONFIG_BUREAU_TOKEN, "change-me") == 0;
    lock();
    bool none = s_list.n == 0;
    unlock();
    return kconfig_default && none;
}

pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1])
{
    lock();
    pair_result_t r = pair_sm_try(&s_sm, code, now_ms());
    if (r == PAIR_OK) {
        uint8_t raw[PAIR_TOKEN_BYTES];
        esp_fill_random(raw, sizeof(raw));  // hardware RNG (Wi-Fi is on, so it is a true RNG)
        pair_token_hex(raw, token_out);
        memset(raw, 0, sizeof(raw));
        pair_list_add(&s_list, name, token_out);
        save_list();
        s_just_paired = true;
        strncpy(s_paired_name, name && name[0] ? name : "computer", PAIR_NAME_LEN - 1);
        s_paired_name[PAIR_NAME_LEN - 1] = 0;
    }
    unlock();
    // The token itself is never logged.
    if (r == PAIR_OK) ESP_LOGI(TAG, "paired a computer");
    else ESP_LOGW(TAG, "pairing refused (%s)", r == PAIR_WRONG ? "wrong code" : r == PAIR_LOCKED ? "locked" : "no code shown");
    return r;
}

bool pair_token_ok(const char *token)
{
    lock();
    bool ok = pair_list_match(&s_list, token);
    unlock();
    return ok;
}
#endif  // PAIR_HOST_TEST
