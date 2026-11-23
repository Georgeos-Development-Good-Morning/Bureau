// Simplified from Desk Hub's display.c (https://github.com/zacharyinserra/deskhub),
// MIT License, Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// LVGL glue: draw buffer, flush to the RGB panel, GT911 touch, and the LVGL task.
// Desk Hub's screen-sleep, night mode, remote taps and perf counters were left
// out to keep this small; add them back when needed.
#include "display.h"

#include "board.h"
#include "esp_heap_caps.h"
#include "esp_lcd_panel_ops.h"
#include "esp_log.h"
#include "esp_timer.h"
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

static void flush_cb(lv_display_t *disp, const lv_area_t *a, uint8_t *px)
{
    // The RGB driver copies into its PSRAM frame buffer; this returns when done.
    esp_lcd_panel_draw_bitmap(board_panel(), a->x1, a->y1, a->x2 + 1, a->y2 + 1, px);
    lv_display_flush_ready(disp);
}

static void touch_cb(lv_indev_t *indev, lv_indev_data_t *data)
{
    uint16_t x = 0, y = 0;
    bool down = board_touch_read(&x, &y);
    data->point.x = x;
    data->point.y = y;
    data->state = down ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
}

static void lvgl_task(void *arg)
{
    while (true) {
        display_lock();
        uint32_t wait = lv_timer_handler();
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

    BaseType_t ok = xTaskCreatePinnedToCore(lvgl_task, "lvgl", 16 * 1024, NULL, 4, NULL, 1);
    return ok == pdPASS ? ESP_OK : ESP_ERR_NO_MEM;
}
