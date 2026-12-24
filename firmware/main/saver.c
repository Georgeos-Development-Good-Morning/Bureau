// The saver: see saver.h. When each write is due is pending_save.c's rule; this is its driver.
#include "saver.h"

#include <stddef.h>

#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "pending_save.h"

static const char *TAG = "saver";

typedef struct {
    const char *what;
    pending_save_t p;  // s_lock
    bool refuses;
    saver_write_fn write;
    void *ctx;
} entry_t;

static entry_t s_e[SAVER_MAX];
static int s_n;                     // only grows, at start-up; s_lock
static SemaphoreHandle_t s_write;   // one write at a time (taken first)
static SemaphoreHandle_t s_lock;    // every entry's `p` (taken last, for a moment)
static TaskHandle_t s_task;

static uint32_t now_ms(void) { return (uint32_t)(esp_timer_get_time() / 1000); }
static void take(SemaphoreHandle_t m) { xSemaphoreTake(m, portMAX_DELAY); }
static void give(SemaphoreHandle_t m) { xSemaphoreGive(m); }

static int32_t due_ms(int id)
{
    take(s_lock);
    int32_t due = pending_save_due_ms(&s_e[id].p, now_ms());
    give(s_lock);
    return due;
}

// With s_write held: writes entry `id` if it has a write pending. An edit made during the write
// is still to come (pending_save_done), whatever the result.
static bool write_one(int id)
{
    entry_t *e = &s_e[id];
    take(s_lock);
    bool dirty = pending_save_begin(&e->p);
    give(s_lock);
    if (!dirty) return true;
    bool ok = e->write(e->ctx);
    take(s_lock);
    pending_save_done(&e->p, now_ms(), ok);
    give(s_lock);
    if (!ok) ESP_LOGW(TAG, "%s not written; tried again by itself", e->what);
    return ok;
}

static int count(void)
{
    take(s_lock);
    int n = s_n;
    give(s_lock);
    return n;
}

static void saver_task(void *arg)
{
    (void)arg;
    for (;;) {
        int n = count();
        int32_t next = -1;  // ms until the soonest is due, -1 none
        for (int i = 0; i < n; i++) {
            int32_t due = due_ms(i);
            if (due >= 0 && (next < 0 || due < next)) next = due;
        }
        if (next != 0) {
            // Until one is due, or an edit (which may bring one forward). + 1: never short of a tick.
            ulTaskNotifyTake(pdTRUE, next < 0 ? portMAX_DELAY : pdMS_TO_TICKS(next) + 1);
            continue;
        }
        take(s_write);
        for (int i = 0; i < n; i++) {
            if (due_ms(i) == 0) write_one(i);
        }
        give(s_write);
#ifdef ESP_PLATFORM
        static bool s_told;  // how much of SAVER_STACK a write leaves, once, to measure it on the board
        if (!s_told) {
            s_told = true;
            ESP_LOGI(TAG, "stack: %u of %u bytes never used", (unsigned)uxTaskGetStackHighWaterMark(NULL),
                     (unsigned)SAVER_STACK);
        }
#endif
    }
}

// False when there is no memory for the task now; not asked again for a while. Under s_lock, so
// two callers never make two tasks (the new task waits for it before reading the table).
static bool start_task(void)
{
    static int64_t next_attempt_us;
    int64_t now = esp_timer_get_time();
    take(s_lock);
    bool ok = s_task != NULL;
    if (!ok && now >= next_attempt_us) {
        // xTaskCreate takes the stack from internal RAM: flash writes can't run on a PSRAM stack.
        ok = xTaskCreate(saver_task, "saver", SAVER_STACK, NULL, 2, &s_task) == pdPASS;
        if (!ok) {
            s_task = NULL;
            next_attempt_us = now + 5000 * 1000LL;
            ESP_LOGE(TAG, "no memory for the saver task: its owners write themselves");
        }
    }
    give(s_lock);
    return ok;
}

int saver_add(const char *what, uint32_t delay_ms, bool from_last, bool refuses, saver_write_fn write, void *ctx)
{
    if (!s_lock) s_lock = xSemaphoreCreateMutex();
    if (!s_write) s_write = xSemaphoreCreateMutex();
    if (!s_lock || !s_write || s_n >= SAVER_MAX || !write) return -1;
    take(s_lock);  // the task may already be reading the table
    int id = s_n;
    s_e[id] = (entry_t){.what = what, .p = PENDING_SAVE_INIT(delay_ms, from_last), .refuses = refuses,
                        .write = write, .ctx = ctx};
    s_n++;
    give(s_lock);
    start_task();  // at start-up, while there is memory for it
    return id;
}

bool saver_edited(int id)
{
    if (id < 0 || !s_lock || id >= count()) return false;
    take(s_lock);
    pending_save_edited(&s_e[id].p, now_ms());
    give(s_lock);
    if (!start_task()) return false;
    xTaskNotifyGive(s_task);
    return true;
}

bool saver_flush(int id)
{
    if (id < 0 || !s_lock || id >= count()) return false;
    take(s_write);
    bool ok = write_one(id);
    give(s_write);
    if (!ok && start_task()) xTaskNotifyGive(s_task);  // the retry may be due before the task's wait ends
    return ok;
}

const char *saver_flush_all(void)
{
    const char *first = NULL;
    // The last added first: the settings (added by ui_init) are named before the shopping list.
    for (int i = (s_lock ? count() : 0) - 1; i >= 0; i--) {
        if (saver_flush(i)) continue;
        if (s_e[i].refuses && !first) first = s_e[i].what;
        else if (!s_e[i].refuses) ESP_LOGW(TAG, "%s could not be written before the restart", s_e[i].what);
    }
    return first;
}
