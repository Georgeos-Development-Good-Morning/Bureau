// The shopping list in flash (NVS): what shopping.h asks of the platform (shop_store_*).
//
// Saving is put off a few seconds and skipped when nothing changed, so a burst of edits wears
// the flash once (pending_save.h, which also says when a failed write is tried again).
#include <string.h>

#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "nvs.h"
#include "pending_save.h"
#include "shopping.h"

static const char *TAG = "shopping";

// What flash holds now, so that saving the same list again is skipped.
static char s_saved[SHOP_STORE_MAX];
static size_t s_saved_len = (size_t)-1;  // unknown

size_t shop_store_load(char *buf, size_t cap)
{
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

static bool write_nvs(const char *buf, size_t len)
{
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, list not saved");
        return false;
    }
    bool ok = nvs_set_blob(h, "shopping", buf, len) == ESP_OK && nvs_commit(h) == ESP_OK;
    if (!ok) ESP_LOGW(TAG, "list not saved");
    nvs_close(h);
    return ok;
}

#define SAVE_DELAY_MS 3000  // edits closer together than this are saved once

// Two locks, always taken in this order: s_write_lock (one NVS write at a time, and s_saved),
// then s_save_lock (the pending copy only, so an edit never waits for a flash write). Neither
// exists until there is a task to share with.
static SemaphoreHandle_t s_write_lock;
static SemaphoreHandle_t s_save_lock;  // guards s_pending, s_pending_len and s_save
static TaskHandle_t s_save_task;
static char s_pending[SHOP_STORE_MAX];  // the list as last edited
static size_t s_pending_len;
static pending_save_t s_save = PENDING_SAVE_INIT(SAVE_DELAY_MS, false);
static char s_writing[SHOP_STORE_MAX];  // the list being written; s_write_lock

static void take(SemaphoreHandle_t lock) { if (lock) xSemaphoreTake(lock, portMAX_DELAY); }
static void give(SemaphoreHandle_t lock) { if (lock) xSemaphoreGive(lock); }
static uint32_t now_ms(void) { return (uint32_t)(esp_timer_get_time() / 1000); }

static bool save_if_changed(const char *buf, size_t len)
{
    if (len == s_saved_len && memcmp(buf, s_saved, len) == 0) return true;
    if (!write_nvs(buf, len)) {
        s_saved_len = (size_t)-1;  // the old list or this one: flash may have kept either
        return false;
    }
    memcpy(s_saved, buf, len);
    s_saved_len = len;
    return true;
}

// The list as last edited, copied out under s_save_lock and written outside it. s_write_lock is
// held throughout, so a flush before a restart can't race the task's write.
static bool save_pending(void)
{
    take(s_write_lock);
    take(s_save_lock);
    bool dirty = pending_save_begin(&s_save);
    size_t len = s_pending_len;
    if (dirty) memcpy(s_writing, s_pending, len);
    give(s_save_lock);
    bool ok = true;
    if (dirty) {
        ok = save_if_changed(s_writing, len);
        take(s_save_lock);
        pending_save_done(&s_save, now_ms(), ok);
        give(s_save_lock);
    }
    give(s_write_lock);
    return ok;
}

static void save_task(void *arg)
{
    while (true) {
        take(s_save_lock);
        int32_t due = pending_save_due_ms(&s_save, now_ms());
        give(s_save_lock);
        // Until it is due, or an edit (which can bring it forward). + 1: never short of a tick.
        if (due != 0) ulTaskNotifyTake(pdTRUE, due < 0 ? portMAX_DELAY : pdMS_TO_TICKS(due) + 1);
        else save_pending();
    }
}

bool shop_store_flush(void) { return save_pending(); }

// False when there is no memory for it now; not asked again for a while.
static bool start_task(void)
{
    static int64_t next_attempt_us;
    int64_t now = esp_timer_get_time();
    if (now < next_attempt_us) return false;
    s_save_lock = xSemaphoreCreateMutex();
    s_write_lock = xSemaphoreCreateMutex();
    if (s_save_lock && s_write_lock && xTaskCreate(save_task, "shop_save", 3072, NULL, 2, &s_save_task) == pdPASS) return true;
    if (s_save_lock) vSemaphoreDelete(s_save_lock);
    if (s_write_lock) vSemaphoreDelete(s_write_lock);
    s_save_lock = NULL;
    s_write_lock = NULL;
    s_save_task = NULL;
    next_attempt_us = now + SAVE_DELAY_MS * 1000LL;
    return false;
}

// Called by shopping.c with display_lock() held, as shop_store_flush() is: that also serialises
// the set-up here, and the writes made without a task.
void shop_store_save(const char *buf, size_t len)
{
    if (len > sizeof(s_pending)) return;  // can't happen: shopping.c never makes more
    bool task = s_save_task || start_task();
    take(s_save_lock);
    memcpy(s_pending, buf, len);
    s_pending_len = len;
    pending_save_edited(&s_save, now_ms());
    give(s_save_lock);
    if (task) xTaskNotifyGive(s_save_task);
    else save_pending();  // nobody to do it later
}
