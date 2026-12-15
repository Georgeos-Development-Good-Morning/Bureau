// Pairing on the board: see pair.h. The rules are the pairing book's (pair_book.c).
#include "pair.h"

#include <string.h>

#include "esp_log.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "hub_proto.h"  // hub_memzero(), hub_token_is_default()
#include "nvs.h"
#include "nvs_blob.h"
#include "sdkconfig.h"
#include "tls_identity.h"

static const char *TAG = "pair";

// Guards the book: the UI task opens / closes codes, the web server task tries them.
static SemaphoreHandle_t s_lock;
static pair_book_t s_book;

static uint64_t now_ms(void) { return (uint64_t)(esp_timer_get_time() / 1000); }

static void lock(void) { xSemaphoreTake(s_lock, portMAX_DELAY); }
static void unlock(void) { xSemaphoreGive(s_lock); }

// Written only when a computer is paired or forgotten: rare, so no coalescing is needed.
static bool save_list(const pair_list_t *list)
{
    return nvs_blob_save("paired", list, sizeof(*list), "the paired computers");
}

// Runs only while a removal is unsaved: until it is, a restart would let that computer back in.
static esp_timer_handle_t s_retry_timer;

// After every change, with the lock held.
static void retry_soon(void)
{
    int32_t wait = pair_book_retry(&s_book, (uint32_t)now_ms());
    if (!s_retry_timer) return;  // no memory for it at start-up: pair_flush() still tries
    esp_timer_stop(s_retry_timer);
    if (wait >= 0) esp_timer_start_once(s_retry_timer, (uint64_t)wait * 1000 + 1000);
}

static void retry_cb(void *arg)
{
    (void)arg;
    lock();
    retry_soon();
    unlock();
}

uint32_t pair_cred_epoch(void) { return pair_book_epoch(&s_book); }

void pair_init(void)
{
    s_lock = xSemaphoreCreateMutex();
    static const esp_timer_create_args_t retry_args = {.callback = retry_cb, .name = "pair_retry"};
    if (esp_timer_create(&retry_args, &s_retry_timer) != ESP_OK) s_retry_timer = NULL;
    pair_list_t saved;
    nvs_handle_t h;
    bool read = false;
    if (nvs_open("bureau", NVS_READONLY, &h) == ESP_OK) {
        size_t len = sizeof(saved);
        read = nvs_get_blob(h, "paired", &saved, &len) == ESP_OK && len == sizeof(saved);
        nvs_close(h);
    }
    pair_book_init(&s_book, read ? &saved : NULL, save_list);
    hub_memzero(&saved, sizeof(saved));
    ESP_LOGI(TAG, "%d paired computer(s)", s_book.list.n);
}

bool pair_open(char code_out[PAIR_CODE_LEN + 1])
{
    char code[PAIR_CODE_LEN + 1];
    while (!pair_code_from_random(esp_random(), code)) {
    }
    lock();
    bool ok = tls_identity_pairing_ready() && pair_book_open(&s_book, code, now_ms());
    unlock();
    if (ok) memcpy(code_out, code, sizeof(code));
    hub_memzero(code, sizeof(code));
    return ok;
}

void pair_close(void)
{
    lock();
    pair_book_close(&s_book);
    unlock();
}

void pair_status(pair_status_t *st)
{
    lock();
    pair_book_status(&s_book, now_ms(), st);
    unlock();
}

int pair_names(char names[][PAIR_NAME_LEN], int max)
{
    lock();
    int n = pair_book_names(&s_book, names, max);
    unlock();
    return n;
}

bool pair_forget(const char *name)
{
    lock();
    bool ok = pair_book_forget(&s_book, name);
    retry_soon();
    unlock();
    return ok;
}

bool pair_forget_all(void)
{
    lock();
    bool ok = pair_book_forget_all(&s_book);
    retry_soon();
    unlock();
    return ok;
}

bool pair_flush(void)
{
    lock();
    bool ok = pair_book_flush(&s_book);
    unlock();
    return ok;
}

bool pair_no_credentials(void)
{
    lock();
    bool none = pair_book_empty(&s_book);
    unlock();
    return hub_token_is_default(CONFIG_BUREAU_TOKEN) && none;
}

pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1])
{
    uint8_t raw[PAIR_TOKEN_BYTES];
    esp_fill_random(raw, sizeof(raw));  // hardware RNG (Wi-Fi is on, so it is a true RNG)
    lock();
    pair_result_t r = tls_identity_pairing_ready()
                          ? pair_book_attempt(&s_book, code, name, raw, now_ms(), token_out) : PAIR_CLOSED;
    unlock();
    hub_memzero(raw, sizeof(raw));
    // The token itself is never logged.
    if (r == PAIR_OK) ESP_LOGI(TAG, "paired a computer");
    else ESP_LOGW(TAG, "pairing refused (%s)", r == PAIR_WRONG ? "wrong code" : r == PAIR_LOCKED ? "locked" :
                  r == PAIR_STORAGE ? "storage failed" : "no code shown");
    return r;
}

bool pair_token_ok(const char *token)
{
    lock();
    bool ok = pair_book_token_ok(&s_book, token);
    unlock();
    return ok;
}
