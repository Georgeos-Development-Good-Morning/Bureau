// The shopping list in flash (main/shop_store.c), over a flash, a clock and a scheduler held here:
// a burst of edits is one write, a write that fails is tried again by itself, what flash holds
// is not taken for granted after that, and the flush before a restart. Run by build.sh.
#include <setjmp.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "nvs.h"
#include "shopping.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the flash ----------------------------------------------------------------------------------
static char s_flash[SHOP_STORE_MAX];
static size_t s_flash_len;
static int s_writes;
static enum { FLASH_OK, FLASH_CLOSED, FLASH_COMMIT_FAILS } s_mode;
static void (*s_during_write)(void);

esp_err_t nvs_open(const char *ns, int mode, nvs_handle_t *h)
{
    *h = 1;
    return s_mode == FLASH_CLOSED && mode == NVS_READWRITE ? ESP_FAIL : ESP_OK;
}
esp_err_t nvs_get_blob(nvs_handle_t h, const char *key, void *out, size_t *len)
{
    if (!s_flash_len || s_flash_len > *len) return ESP_FAIL;
    memcpy(out, s_flash, s_flash_len);
    *len = s_flash_len;
    return ESP_OK;
}
esp_err_t nvs_set_blob(nvs_handle_t h, const char *key, const void *data, size_t len)
{
    s_writes++;
    if (s_during_write) {
        void (*f)(void) = s_during_write;
        s_during_write = NULL;
        f();
    }
    memcpy(s_flash, data, len);  // written, whatever the commit says next
    s_flash_len = len;
    return ESP_OK;
}
esp_err_t nvs_commit(nvs_handle_t h) { return s_mode == FLASH_COMMIT_FAILS ? ESP_FAIL : ESP_OK; }
void nvs_close(nvs_handle_t h) { (void)h; }

static bool flash_is(const char *s) { return s_flash_len == strlen(s) && memcmp(s_flash, s, s_flash_len) == 0; }

// ---- the locks: taken in order, given back, never twice ------------------------------------------
struct test_lock { int held; };
static struct test_lock s_locks[8];
static int s_n_locks;
SemaphoreHandle_t xSemaphoreCreateMutex(void) { return &s_locks[s_n_locks++ % 8]; }
void vSemaphoreDelete(SemaphoreHandle_t s) { (void)s; }
BaseType_t xSemaphoreTake(SemaphoreHandle_t s, TickType_t wait) { CHECK(!s->held); s->held = 1; return pdTRUE; }
BaseType_t xSemaphoreGive(SemaphoreHandle_t s) { CHECK(s->held); s->held = 0; return pdTRUE; }

// ---- the clock and the one task ------------------------------------------------------------------
static int64_t s_ms = 1000, s_until;
static TaskFunction_t s_fn;
static bool s_no_task, s_notified;
static jmp_buf s_out;
int64_t esp_timer_get_time(void) { return s_ms * 1000; }
BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, int prio, TaskHandle_t *out)
{
    if (s_no_task) return 0;
    s_fn = fn;
    *out = (TaskHandle_t)&s_fn;
    return pdPASS;
}
void xTaskNotifyGive(TaskHandle_t t) { s_notified = true; }
static void pass(TickType_t ticks)
{
    for (int i = 0; i < 8; i++) CHECK(!s_locks[i].held);  // it never sleeps with a lock
    if (ticks == portMAX_DELAY || s_ms + ticks > s_until) {
        s_ms = s_until;
        longjmp(s_out, 1);
    }
    s_ms += ticks;
}
void vTaskDelay(TickType_t ticks) { pass(ticks); }
uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t wait)
{
    if (!s_notified && wait) pass(wait);
    uint32_t n = s_notified;
    s_notified = false;
    return n;
}
// Lets the save task run for `ms`.
static void run(int ms)
{
    s_until = s_ms + ms;
    if (s_fn && !setjmp(s_out)) s_fn(NULL);
    s_ms = s_until;
}

static void save(const char *s) { shop_store_save(s, strlen(s)); }

// ---- tests ---------------------------------------------------------------------------------------
static void test_without_a_task(void)
{
    // No memory for the task yet: each edit is written at once.
    s_no_task = true;
    save("0Milk\n");
    CHECK(s_writes == 1 && flash_is("0Milk\n") && shop_store_flush());
    save("0Milk\n");
    CHECK(s_writes == 1);  // nothing changed
    s_mode = FLASH_CLOSED;
    save("0Milk\n0Eggs\n");
    CHECK(!shop_store_flush());  // a restart is told
    s_mode = FLASH_OK;
    save("0Milk\n0Eggs\n");
    CHECK(shop_store_flush() && flash_is("0Milk\n0Eggs\n"));
    s_no_task = false;
    s_ms += 60000;  // by then there is room for one
}

static void test_coalesced(void)
{
    s_writes = 0;
    for (int i = 0; i < 5; i++) {
        char t[32];
        snprintf(t, sizeof(t), "0Item %d\n", i);
        save(t);
    }
    CHECK(s_writes == 0);
    run(10000);
    CHECK(s_writes == 1 && flash_is("0Item 4\n"));
    run(600000);
    CHECK(s_writes == 1);
    // Ticked and unticked again: what flash holds is not written again.
    save("1Item 4\n");
    save("0Item 4\n");
    run(10000);
    CHECK(s_writes == 1);
}

static void test_flush(void)
{
    s_writes = 0;
    save("0Bread\n");
    CHECK(shop_store_flush() && s_writes == 1 && flash_is("0Bread\n"));
    run(10000);
    CHECK(s_writes == 1);
    save("0Bread\n0Rice\n");
    s_mode = FLASH_CLOSED;
    CHECK(!shop_store_flush());
    s_mode = FLASH_OK;
    CHECK(shop_store_flush() && flash_is("0Bread\n0Rice\n"));
}

// A write that fails is tried again without waiting for another edit.
static void test_failed_save_is_retried(void)
{
    run(10000);
    s_mode = FLASH_CLOSED;
    save("0Tea\n");
    run(10000);
    CHECK(!flash_is("0Tea\n"));
    s_mode = FLASH_OK;
    run(120000);
    CHECK(flash_is("0Tea\n"));
}

// After a commit that failed, flash may hold either list: going back to the old one is a write.
static void test_failed_commit_is_not_trusted(void)
{
    save("0Old\n");
    run(120000);
    CHECK(flash_is("0Old\n"));
    s_mode = FLASH_COMMIT_FAILS;
    save("0New\n");
    CHECK(!shop_store_flush() && flash_is("0New\n"));
    s_mode = FLASH_OK;
    save("0Old\n");
    CHECK(shop_store_flush() && flash_is("0Old\n"));
}

static void edit_now(void) { save("0Newer\n"); }
static void test_edit_during_a_write(void)
{
    save("0First\n");
    s_during_write = edit_now;
    run(120000);
    CHECK(flash_is("0Newer\n"));
    // The same, with the write it came during failing: the newer list is the one tried again.
    save("0First\n");
    s_during_write = edit_now;
    s_mode = FLASH_COMMIT_FAILS;
    CHECK(!shop_store_flush());
    s_mode = FLASH_OK;
    run(120000);
    CHECK(flash_is("0Newer\n"));
}

int main(int argc, char **argv)
{
    char buf[SHOP_STORE_MAX];
    CHECK(shop_store_load(buf, sizeof(buf)) == 0);
    test_without_a_task();
    test_coalesced();
    test_flush();
    if (argc < 2) test_failed_save_is_retried();
    test_failed_commit_is_not_trusted();
    test_edit_during_a_write();
    CHECK(shop_store_load(buf, sizeof(buf)) == 7 && memcmp(buf, "0Newer\n", 7) == 0);
    printf("test_shop_store: %d checks passed\n", checks);
    return 0;
}
