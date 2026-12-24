// Pairing on the board: see pair.h. The rules are the pairing book's (pair_book.c).
#include "pair.h"

#include <string.h>

#include "esp_log.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_proto.h"  // hub_memzero(), hub_token_is_default()
#include "nvs.h"
#include "nvs_blob.h"
#include "saver.h"
#include "sdkconfig.h"
#include "tls_identity.h"

static const char *TAG = "pair";

// Guards the book: the UI task opens / closes codes, the web server task tries them.
static StaticSemaphore_t s_lock_storage;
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

// A removal the flash refused: until it is saved, a restart would let that computer back in. The
// saver (saver.h) writes it again, first after PAIR_RETRY_MS, then less and less often, and
// before a restart (only logged if it fails there: refusing the restart would not help, since a
// power cut undoes the removal too, and it could refuse the update that repairs the board).
#define PAIR_RETRY_MS 2000
static int s_saver = -1;

// The saver's write: with the lock held across it, as the book's own saves are.
static bool write_removal(void *ctx)
{
    (void)ctx;
    lock();
    bool ok = pair_book_flush(&s_book);
    unlock();
    return ok;
}

// After every removal, with the lock held. With no saver it is tried once more now; with no saver
// task it waits for the flush before a restart (a flush here would take the lock again).
static void retry_soon(void)
{
    if (!pair_book_unsaved(&s_book)) return;
    if (s_saver < 0) pair_book_flush(&s_book);
    else saver_edited(s_saver);
}

void pair_retry_direct(void)
{
    if (s_saver >= 0) return;
    lock();
    if (pair_book_unsaved(&s_book) && !pair_book_flush(&s_book)) {
        ESP_LOGE(TAG, "a removed computer is still in flash: the restart lets it back in");
    }
    unlock();
}

uint32_t pair_cred_epoch(void) { return pair_book_epoch(&s_book); }

void pair_init(void)
{
    s_lock = xSemaphoreCreateMutexStatic(&s_lock_storage);
    s_saver = saver_add("the paired computers", PAIR_RETRY_MS, false, false, write_removal, NULL);
    pair_list_t saved;
    nvs_handle_t h;
    bool read = false;
    if (tls_identity_pairing_ready() && nvs_open("bureau", NVS_READONLY, &h) == ESP_OK) {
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
