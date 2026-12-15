// Simplified from Desk Hub's display.c (https://github.com/zacharyinserra/deskhub),
// MIT License, Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// LVGL glue: draw buffer, flush to the RGB panel, GT911 touch, and the LVGL task.
// Also here: when the screen shows a secret (no screenshot, no touch position kept)
// and the timing behind /debug/perf. Screen sleep and brightness are ui_screen.c's.
#include "display.h"

#include "board.h"
#include "esp_heap_caps.h"
#include <string.h>

#include "esp_lcd_panel_ops.h"
#include "esp_lcd_panel_rgb.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "lvgl.h"
#include "ui.h"

static const char *TAG = "display";

#define DRAW_LINES 24

static SemaphoreHandle_t s_lock;

static uint32_t tick_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

// Frame timing and touch counters for GET /debug/perf (perf.h). Written by the LVGL task with
// the display lock held, read under it by display_perf_snapshot().
static perf_t s_perf;
static bool s_sensitive;
static bool s_sensitive_redraw;
static bool s_skip_touch_until_up;
static int64_t s_refr_start_us;
static TaskHandle_t s_lvgl_task;

static void flush_cb(lv_display_t *disp, const lv_area_t *a, uint8_t *px)
{
    int64_t t0 = esp_timer_get_time();
    // The RGB driver copies into its PSRAM frame buffer; this returns when done.
    esp_lcd_panel_draw_bitmap(board_panel(), a->x1, a->y1, a->x2 + 1, a->y2 + 1, px);
    int64_t t1 = esp_timer_get_time();
    perf_note_flush(&s_perf, (uint32_t)(t1 / 1000), (uint32_t)(t1 - t0),
                    (uint32_t)((a->x2 - a->x1 + 1) * (a->y2 - a->y1 + 1) * 2));
    // The exit path invalidates the whole screen. Until its final stripe is
    // copied, the panel buffer can still contain the old password or code.
    if (s_sensitive_redraw && lv_display_flush_is_last(disp)) {
        s_sensitive = s_sensitive_redraw = false;
    }
    lv_display_flush_ready(disp);
}

static void refr_cb(lv_event_t *e)
{
    int64_t now = esp_timer_get_time();
    if (lv_event_get_code(e) == LV_EVENT_REFR_START) {
        s_refr_start_us = now;
    } else if (s_refr_start_us) {
        perf_note_frame(&s_perf, (uint32_t)(now / 1000), (uint32_t)(now - s_refr_start_us));
        s_refr_start_us = 0;
    }
}

static void touch_cb(lv_indev_t *indev, lv_indev_data_t *data)
{
    uint16_t x = 0, y = 0;
    bool down = board_touch_read(&x, &y);
    data->point.x = x;
    data->point.y = y;
    data->state = down ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
    if (s_sensitive || s_skip_touch_until_up) s_skip_touch_until_up = down;
    else perf_note_touch(&s_perf, tick_ms(), down, x, y);
}

void display_set_sensitive(bool on)
{
    display_lock();
    if (on && (!s_sensitive || s_sensitive_redraw)) {
        s_sensitive = true;
        s_sensitive_redraw = false;
        perf_clear_touch(&s_perf);
        s_skip_touch_until_up = true;
    } else if (!on && s_sensitive && !s_sensitive_redraw) {
        s_sensitive_redraw = true;
        perf_clear_touch(&s_perf);
        s_skip_touch_until_up = true;
        lv_obj_invalidate(lv_screen_active());
    }
    display_unlock();
}

bool display_is_sensitive(void)
{
    display_lock();
    bool sensitive = s_sensitive;
    display_unlock();
    return sensitive;
}

void display_perf_snapshot(perf_snapshot_t *out)
{
    display_lock();
    perf_snapshot(&s_perf, tick_ms(), out);
    display_unlock();
}

int display_lvgl_stack_free(void)
{
    return s_lvgl_task ? (int)uxTaskGetStackHighWaterMark(s_lvgl_task) : -1;
}

bool display_read_rows(int y0, int rows, uint8_t *dst)
{
    void *fb = NULL;
    if (y0 < 0 || rows < 1 || y0 + rows > BOARD_HEIGHT) return false;
    if (esp_lcd_rgb_panel_get_frame_buffer(board_panel(), 1, &fb) != ESP_OK || !fb) return false;
    // Under the lock, so the rows of one chunk come from between two LVGL refreshes.
    display_lock();
    bool ok = !s_sensitive;
    if (ok) memcpy(dst, (const uint8_t *)fb + (size_t)y0 * BOARD_WIDTH * 2, (size_t)rows * BOARD_WIDTH * 2);
    display_unlock();
    return ok;
}

static uint32_t s_beat_s;  // one aligned word, written by the LVGL task, read by ota.c's

// An LVGL timer and not the task's loop: a hang in any timer, event or drawing stops it.
static void beat_cb(lv_timer_t *t)
{
    (void)t;
    __atomic_store_n(&s_beat_s, (uint32_t)(esp_timer_get_time() / 1000000), __ATOMIC_RELAXED);
}

uint32_t display_ui_beat_s(void) { return __atomic_load_n(&s_beat_s, __ATOMIC_RELAXED); }

static void lvgl_task(void *arg)
{
    while (true) {
        display_lock();
        int64_t t0 = esp_timer_get_time();
        uint32_t wait = lv_timer_handler();
        perf_note_handler(&s_perf, (uint32_t)(esp_timer_get_time() - t0));
        display_unlock();
        if (wait < 5) wait = 5;
        if (wait > 30) wait = 30;
        vTaskDelay(pdMS_TO_TICKS(wait));
    }
}

// Called by the UI to turn the screen off (sleep) and back on.
void ui_platform_backlight(bool on)
{
    board_backlight(on);
}

void ui_platform_restart(void) { esp_restart(); }

void display_lock(void)
{
    xSemaphoreTakeRecursive(s_lock, portMAX_DELAY);
}

void display_unlock(void)
{
    xSemaphoreGiveRecursive(s_lock);
}

esp_err_t display_start(void)
{
    s_lock = xSemaphoreCreateRecursiveMutex();

    lv_init();
    lv_tick_set_cb(tick_ms);

    lv_display_t *disp = lv_display_create(BOARD_WIDTH, BOARD_HEIGHT);
    lv_display_set_color_format(disp, LV_COLOR_FORMAT_RGB565);
    size_t buf_bytes = BOARD_WIDTH * DRAW_LINES * 2;
    // Rendering into internal RAM is much faster than into PSRAM.
    void *buf = heap_caps_malloc(buf_bytes, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (!buf) {
        ESP_LOGW(TAG, "draw buffer falls back to PSRAM");
        buf = heap_caps_malloc(buf_bytes, MALLOC_CAP_SPIRAM);
    }
    if (!buf) {
        return ESP_ERR_NO_MEM;
    }
    lv_display_set_buffers(disp, buf, NULL, buf_bytes, LV_DISPLAY_RENDER_MODE_PARTIAL);
    lv_display_set_flush_cb(disp, flush_cb);

    lv_indev_t *indev = lv_indev_create();
    lv_indev_set_type(indev, LV_INDEV_TYPE_POINTER);
    lv_indev_set_read_cb(indev, touch_cb);

    if (!lv_timer_create(beat_cb, 1000, NULL)) return ESP_ERR_NO_MEM;
    perf_init(&s_perf);
    lv_display_add_event_cb(disp, refr_cb, LV_EVENT_REFR_START, NULL);
    lv_display_add_event_cb(disp, refr_cb, LV_EVENT_REFR_READY, NULL);

    BaseType_t ok = xTaskCreatePinnedToCore(lvgl_task, "lvgl", 16 * 1024, NULL, 4, &s_lvgl_task, 1);
    return ok == pdPASS ? ESP_OK : ESP_ERR_NO_MEM;
}
