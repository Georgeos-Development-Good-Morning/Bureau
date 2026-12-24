// The shopping list in flash (NVS): what shopping.h asks of the platform (shop_store_*).
//
// Saving is put off a few seconds and skipped when nothing changed, so a burst of edits wears
// the flash once; the saver (saver.h) writes it and tries a failed write again.
#include <string.h>

#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "nvs.h"
#include "nvs_blob.h"
#include "saver.h"
#include "shopping.h"

// What flash holds now, so that saving the same list again is skipped.
static char s_saved[SHOP_STORE_MAX];
static size_t s_saved_len = (size_t)-1;  // unknown

#define SAVE_DELAY_MS 3000  // edits closer together than this are saved once

// The list as last edited, copied in by shop_store_save (display lock held) and out by the
// saver's write; s_pending_lock guards it, and never waits for a flash write.
static SemaphoreHandle_t s_pending_lock;
static char s_pending[SHOP_STORE_MAX];
static size_t s_pending_len;
static int s_saver = -1;
static bool s_direct_ok = true;  // with no saver: whether the last list written made it
static char s_writing[SHOP_STORE_MAX];  // the list being written: only the saver's write lock's holder

static bool save_if_changed(const char *buf, size_t len)
{
    if (len == s_saved_len && memcmp(buf, s_saved, len) == 0) return true;
    if (!nvs_blob_save("shopping", buf, len, "the shopping list")) {
        s_saved_len = (size_t)-1;  // the old list or this one: flash may have kept either
        return false;
    }
    memcpy(s_saved, buf, len);
    s_saved_len = len;
    return true;
}

// The saver's write (saver.h, its write lock held): the list as last edited, copied out under
// s_pending_lock and written outside it.
static bool write_list(void *ctx)
{
    (void)ctx;
    xSemaphoreTake(s_pending_lock, portMAX_DELAY);
    size_t len = s_pending_len;
    memcpy(s_writing, s_pending, len);
    xSemaphoreGive(s_pending_lock);
    return save_if_changed(s_writing, len);
}

// Called by shopping.c with display_lock() held, as shop_store_flush() is.
void shop_store_save(const char *buf, size_t len)
{
    if (len > sizeof(s_pending)) return;  // can't happen: shopping.c never makes more
    if (s_saver < 0) {  // before shop_store_load(), or no room for it: written now
        memcpy(s_pending, buf, len);
        s_pending_len = len;
        s_direct_ok = save_if_changed(s_pending, s_pending_len);
        return;
    }
    xSemaphoreTake(s_pending_lock, portMAX_DELAY);
    memcpy(s_pending, buf, len);
    s_pending_len = len;
    xSemaphoreGive(s_pending_lock);
    if (!saver_edited(s_saver)) saver_flush(s_saver);  // no saver task: written now
}

bool shop_store_retry_direct(void)
{
    if (!s_direct_ok) s_direct_ok = save_if_changed(s_pending, s_pending_len);
    return s_direct_ok;
}

bool shop_store_flush(void) { return s_saver < 0 ? shop_store_retry_direct() : saver_flush(s_saver); }

size_t shop_store_load(char *buf, size_t cap)
{
    if (s_saver < 0) {
        s_pending_lock = xSemaphoreCreateMutex();
        if (s_pending_lock) s_saver = saver_add("the shopping list", SAVE_DELAY_MS, false, true, write_list, NULL);
    }
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return 0;  // nothing saved yet
    size_t len = cap;
    if (nvs_get_blob(h, "shopping", buf, &len) != ESP_OK) len = 0;
    nvs_close(h);
    if (len && len <= sizeof(s_saved)) {
        memcpy(s_saved, buf, len);
        s_saved_len = len;
    }
    return len;
}
