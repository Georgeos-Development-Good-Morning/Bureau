// The test's side of stub_rtos: locks that check they are taken in turn and never held while the
// task sleeps, a clock the test moves, and the one task (the saver's) run by the test itself.
// Included once by a test (test_saver.c, test_shop_store.c) after it defines CHECK.
#pragma once
#include <setjmp.h>
#include <stdbool.h>
#include <stdint.h>

#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

struct test_lock { int held; };
static struct test_lock s_locks[16];
static int s_n_locks;
static bool s_no_mutex;
SemaphoreHandle_t xSemaphoreCreateMutex(void) { return s_no_mutex ? NULL : &s_locks[s_n_locks++ % 16]; }
void vSemaphoreDelete(SemaphoreHandle_t s) { (void)s; }
BaseType_t xSemaphoreTake(SemaphoreHandle_t s, TickType_t wait) { (void)wait; CHECK(!s->held); s->held = 1; return pdTRUE; }
BaseType_t xSemaphoreGive(SemaphoreHandle_t s) { CHECK(s->held); s->held = 0; return pdTRUE; }

static int64_t s_ms = 1000, s_until;
static TaskFunction_t s_fn;
static bool s_no_task, s_notified;
static jmp_buf s_out;
int64_t esp_timer_get_time(void) { return s_ms * 1000; }
BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, int prio, TaskHandle_t *out)
{
    (void)name; (void)stack; (void)arg; (void)prio;
    if (s_no_task) return 0;
    s_fn = fn;
    *out = (TaskHandle_t)&s_fn;
    return pdPASS;
}
void xTaskNotifyGive(TaskHandle_t t) { (void)t; s_notified = true; }
static void pass(TickType_t ticks)
{
    for (int i = 0; i < 16; i++) CHECK(!s_locks[i].held);  // it never sleeps with a lock
    if (ticks == portMAX_DELAY || s_ms + ticks > s_until) {
        s_ms = s_until;
        longjmp(s_out, 1);
    }
    s_ms += ticks;
}
void vTaskDelay(TickType_t ticks) { pass(ticks); }
uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t wait)
{
    (void)clear;
    if (!s_notified && wait) pass(wait);
    uint32_t n = s_notified;
    s_notified = false;
    return n;
}
// Lets the task run for `ms` of the clock.
static void run(int ms)
{
    s_until = s_ms + ms;
    if (s_fn && !setjmp(s_out)) s_fn(NULL);
    s_ms = s_until;
}
