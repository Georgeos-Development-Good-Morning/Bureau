// Copied from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// Shared by the Waveshare ESP32-S3-Touch-LCD-4.3B, -4.3C and -7 (800x480), which have the same
// RGB panel wiring and timing, GT911 touch and microSD wiring (docs/BOARD_4.3C.md,
// docs/BOARD_7.md). The 4.3B and 4.3C also share a PCF85063A clock; the 7 inch has none.
// What differs (I/O expander chip, backlight, audio, battery, clock) lives in board_43b.c
// (CH422G: 4.3B and 7 inch) / board_43c.c and is reported by board_caps().
#include "board.h"

#include <stdlib.h>
#include <sys/time.h>
#include "board_caps.h"
#include "board_logic.h"
#include "board_priv.h"
#include "driver/gpio.h"
#include "driver/i2c_master.h"
#include "driver/sdmmc_host.h"
#include "esp_check.h"
#include "esp_lcd_panel_ops.h"
#include "esp_lcd_panel_rgb.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sdmmc_cmd.h"

static const char *TAG = "board";

#define PIN_I2C_SDA   8
#define PIN_I2C_SCL   9
#define PIN_TOUCH_INT 4

// microSD, 1-bit SD bus: CLK/CMD/D0 here, D3 (card select) on the I/O expander.
#define PIN_SD_CLK 12
#define PIN_SD_CMD 11
#define PIN_SD_D0  13

#define GT911_ADDR    0x5D
#define GT911_ADDR_ALT 0x14
#define GT911_STATUS  0x814E
#define GT911_POINT1  0x814F

static i2c_master_bus_handle_t s_bus;
static i2c_master_dev_handle_t s_touch, s_rtc;
static esp_lcd_panel_handle_t s_panel;
static bool s_touch_down;
static uint16_t s_tx, s_ty;

i2c_master_bus_handle_t board_i2c_bus(void)
{
    return s_bus;
}

esp_err_t board_i2c_add(uint8_t addr, i2c_master_dev_handle_t *out)
{
    i2c_device_config_t cfg = {
        .dev_addr_length = I2C_ADDR_BIT_LEN_7,
        .device_address = addr,
        .scl_speed_hz = 400000,
    };
    return i2c_master_bus_add_device(s_bus, &cfg, out);
}

static esp_err_t io_init(void)
{
    i2c_master_bus_config_t bus = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = PIN_I2C_SDA,
        .scl_io_num = PIN_I2C_SCL,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .flags.enable_internal_pullup = true,
    };
    ESP_RETURN_ON_ERROR(i2c_new_master_bus(&bus, &s_bus), TAG, "i2c bus");
    ESP_RETURN_ON_ERROR(board_exp_init(), TAG, "io expander");

    // GT911 latches its I2C address from INT during reset: INT low -> 0x5D.
    gpio_config_t intcfg = {.pin_bit_mask = 1ULL << PIN_TOUCH_INT, .mode = GPIO_MODE_OUTPUT};
    ESP_RETURN_ON_ERROR(gpio_config(&intcfg), TAG, "touch int");
    gpio_set_level(PIN_TOUCH_INT, 0);
    ESP_RETURN_ON_ERROR(board_exp_touch_reset(true), TAG, "reset low");
    vTaskDelay(pdMS_TO_TICKS(20));
    ESP_RETURN_ON_ERROR(board_exp_touch_reset(false), TAG, "reset high");
    vTaskDelay(pdMS_TO_TICKS(100));
    gpio_reset_pin(PIN_TOUCH_INT);
    gpio_set_direction(PIN_TOUCH_INT, GPIO_MODE_INPUT);
    vTaskDelay(pdMS_TO_TICKS(50));

    // If the address strap did not take, the GT911 answers at 0x14 instead.
    uint8_t addr = GT911_ADDR;
    if (i2c_master_probe(s_bus, GT911_ADDR, 50) != ESP_OK &&
        i2c_master_probe(s_bus, GT911_ADDR_ALT, 50) == ESP_OK) {
        addr = GT911_ADDR_ALT;
    }
    ESP_LOGI(TAG, "GT911 at 0x%02x", addr);
    return board_i2c_add(addr, &s_touch);
}

static esp_err_t panel_init(void)
{
    esp_lcd_rgb_panel_config_t cfg = {
        .clk_src = LCD_CLK_SRC_DEFAULT,
        .timings = {
            .pclk_hz = 16 * 1000 * 1000,
            .h_res = BOARD_WIDTH,
            .v_res = BOARD_HEIGHT,
            .hsync_pulse_width = 4,
            .hsync_back_porch = 8,
            .hsync_front_porch = 8,
            .vsync_pulse_width = 4,
            .vsync_back_porch = 8,
            .vsync_front_porch = 8,
            .flags.pclk_active_neg = 1,
        },
        .data_width = 16,
        .bits_per_pixel = 16,
        .num_fbs = 1,
        // Bounce buffers keep the panel fed from internal RAM while Wi-Fi
        // and flash access compete for PSRAM bandwidth.
        .bounce_buffer_size_px = BOARD_WIDTH * 10,
        .dma_burst_size = 64,
        .hsync_gpio_num = 46,
        .vsync_gpio_num = 3,
        .de_gpio_num = 5,
        .pclk_gpio_num = 7,
        .disp_gpio_num = -1,
        // B0-B4, G0-G5, R0-R4
        .data_gpio_nums = {14, 38, 18, 17, 10, 39, 0, 45, 48, 47, 21, 1, 2, 42, 41, 40},
        .flags.fb_in_psram = 1,
    };
    ESP_RETURN_ON_ERROR(esp_lcd_new_rgb_panel(&cfg, &s_panel), TAG, "rgb panel");
    ESP_RETURN_ON_ERROR(esp_lcd_panel_reset(s_panel), TAG, "panel reset");
    return esp_lcd_panel_init(s_panel);
}

// Set the system clock from the RTC before Wi-Fi and SNTP start, so the clock is right at
// once (and with no network at all). net.c writes the RTC back after each SNTP sync.
static void rtc_to_system_clock(void)
{
    if (!(board_caps() & BOARD_CAP_RTC)) {
        ESP_LOGI(TAG, "no clock chip; waiting for SNTP");
        return;
    }
    if (board_i2c_add(PCF85063_ADDR, &s_rtc) != ESP_OK) {
        s_rtc = NULL;
        return;
    }
    time_t t;
    if (board_rtc_get(&t)) {
        struct timeval tv = {.tv_sec = t};
        settimeofday(&tv, NULL);
        ESP_LOGI(TAG, "clock set from RTC");
    } else {
        ESP_LOGI(TAG, "RTC time not valid; waiting for SNTP");
    }
}

esp_err_t board_init(void)
{
    ESP_RETURN_ON_ERROR(io_init(), TAG, "io");
    ESP_RETURN_ON_ERROR(panel_init(), TAG, "panel");
    board_backlight(true);
    rtc_to_system_clock();
    ESP_LOGI(TAG, "%s ready", board_name());
    return ESP_OK;
}

esp_lcd_panel_handle_t board_panel(void)
{
    return s_panel;
}

static esp_err_t gt911_read(uint16_t reg, uint8_t *buf, size_t len)
{
    uint8_t r[2] = {reg >> 8, reg & 0xff};
    return i2c_master_transmit_receive(s_touch, r, 2, buf, len, 50);
}

bool board_touch_read(uint16_t *x, uint16_t *y)
{
    uint8_t status;
    *x = s_tx;
    *y = s_ty;
    if (gt911_read(GT911_STATUS, &status, 1) != ESP_OK) {
        return false;
    }
    if (status & 0x80) {
        // Fresh data. Low nibble is the number of touch points.
        s_touch_down = (status & 0x0f) > 0;
        if (s_touch_down) {
            uint8_t p[8];
            if (gt911_read(GT911_POINT1, p, sizeof(p)) == ESP_OK) {
                s_tx = p[1] | (p[2] << 8);
                s_ty = p[3] | (p[4] << 8);
                if (s_tx >= BOARD_WIDTH) s_tx = BOARD_WIDTH - 1;
                if (s_ty >= BOARD_HEIGHT) s_ty = BOARD_HEIGHT - 1;
            }
        }
        uint8_t clear[3] = {GT911_STATUS >> 8, GT911_STATUS & 0xff, 0};
        i2c_master_transmit(s_touch, clear, sizeof(clear), 50);
    }
    *x = s_tx;
    *y = s_ty;
    return s_touch_down;
}

// ---- PCF85063A real-time clock ----------------------------------------------------------------
bool board_rtc_get(time_t *utc)
{
    if (!s_rtc || !(board_caps() & BOARD_CAP_RTC)) return false;
    uint8_t reg = PCF85063_REG_CTRL1, r[11];  // Control_1 .. Years
    if (i2c_master_transmit_receive(s_rtc, &reg, 1, r, sizeof(r), 100) != ESP_OK) return false;
    return pcf85063_decode(r[0], &r[PCF85063_REG_SECONDS], utc);
}

bool board_rtc_set(time_t utc)
{
    if (!s_rtc || !(board_caps() & BOARD_CAP_RTC)) return false;
    uint8_t buf[8] = {PCF85063_REG_SECONDS};
    if (!pcf85063_encode(utc, &buf[1])) return false;
    uint8_t reg = PCF85063_REG_CTRL1, ctrl1;
    if (i2c_master_transmit_receive(s_rtc, &reg, 1, &ctrl1, 1, 100) != ESP_OK) return false;
    if (ctrl1 & (PCF85063_CTRL1_STOP | PCF85063_CTRL1_12H)) {
        // Run the clock in 24-hour mode; leave the other bits (e.g. CAP_SEL) as they are.
        uint8_t w[2] = {PCF85063_REG_CTRL1, ctrl1 & ~(PCF85063_CTRL1_STOP | PCF85063_CTRL1_12H)};
        if (i2c_master_transmit(s_rtc, w, sizeof(w), 100) != ESP_OK) return false;
    }
    // One burst write; writing the seconds register also clears the oscillator-stop flag.
    return i2c_master_transmit(s_rtc, buf, sizeof(buf), 100) == ESP_OK;
}

// ---- microSD presence ---------------------------------------------------------------------------
// There is no card-detect line (the slot's CD pin is grounded on both boards), so the only way
// to know is to talk to the card. That can take a second without a card, so it runs in a
// short-lived task and board_sd_present() returns the last answer (false until the first).
static volatile bool s_sd_present, s_sd_probing;
static int64_t s_sd_probed_us;

static void sd_probe_task(void *arg)
{
    bool found = false;
    sdmmc_card_t *card = calloc(1, sizeof(*card));
    if (card && board_exp_sd_select() == ESP_OK && sdmmc_host_init() == ESP_OK) {
        sdmmc_slot_config_t slot = {
            .clk = PIN_SD_CLK, .cmd = PIN_SD_CMD, .d0 = PIN_SD_D0,
            .d1 = GPIO_NUM_NC, .d2 = GPIO_NUM_NC, .d3 = GPIO_NUM_NC,
            .d4 = GPIO_NUM_NC, .d5 = GPIO_NUM_NC, .d6 = GPIO_NUM_NC, .d7 = GPIO_NUM_NC,
            .cd = SDMMC_SLOT_NO_CD, .wp = SDMMC_SLOT_NO_WP, .width = 1,
        };
        sdmmc_host_t host = SDMMC_HOST_DEFAULT();
        host.slot = SDMMC_HOST_SLOT_1;
        host.flags = SDMMC_HOST_FLAG_1BIT | SDMMC_HOST_FLAG_DEINIT_ARG;
        if (sdmmc_host_init_slot(SDMMC_HOST_SLOT_1, &slot) == ESP_OK) {
            found = sdmmc_card_init(&host, card) == ESP_OK;
        }
        sdmmc_host_deinit();
    }
    free(card);
    s_sd_present = found;
    s_sd_probed_us = esp_timer_get_time();
    s_sd_probing = false;
    vTaskDelete(NULL);
}

bool board_sd_present(void)
{
    if (!(board_caps() & BOARD_CAP_SD)) return false;
    int64_t now = esp_timer_get_time();
    if (!s_sd_probing && (s_sd_probed_us == 0 || now - s_sd_probed_us > 3000000)) {
        s_sd_probing = true;
        s_sd_probed_us = now;
        if (xTaskCreate(sd_probe_task, "sd_probe", 3072, NULL, 2, NULL) != pdPASS) s_sd_probing = false;
    }
    return s_sd_present;
}
