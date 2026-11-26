// Waveshare ESP32-S3-Touch-LCD-4.3C: the I/O expander is a CH32V003 microcontroller running
// Waveshare firmware at I2C 0x24 (register protocol, not the 4.3B's CH422G). Besides EXIO0-7 it
// has a PWM output that dims the backlight and an ADC that reads the battery through a 20k/10k
// divider. Audio (ES8311 + ES7210) is in board_audio_43c.c.
// Pins, bits and sources: docs/BOARD_4.3C.md.
#include "board.h"
#include "board_caps.h"
#include "board_logic.h"
#include "board_power.h"
#include "board_priv.h"
#include "esp_check.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "sdkconfig.h"

static const char *TAG = "board_43c";

#define EXP_ADDR     0x24
#define EXP_REG_DIR  0x02  // 1 = output
#define EXP_REG_OUT  0x03
#define EXP_REG_PWM  0x05  // backlight dimming, 0 = brightest (see board_bl_duty())
#define EXP_REG_ADC  0x06  // 16-bit little endian, 10-bit value: battery through 20k/10k

#define EXIO_DI0     (1u << 0)  // isolated digital input 0
#define EXIO_TP_RST  (1u << 1)
#define EXIO_DISP    (1u << 2)  // panel DISP + backlight driver enable
#define EXIO_PA      (1u << 3)  // NS4150B speaker amplifier enable
#define EXIO_SD_CS   (1u << 4)  // microSD CD/D3
#define EXIO_DI1     (1u << 5)  // isolated digital input 1
// EXIO6/EXIO7 drive the isolated outputs DO0/DO1: left low (off).
#define EXP_DIR_OUTPUTS ((uint8_t)~(EXIO_DI0 | EXIO_DI1))

static i2c_master_dev_handle_t s_exp;
static SemaphoreHandle_t s_mx;
static uint8_t s_out;
static int s_level = 100;  // the level the backlight returns to when switched on

static esp_err_t exp_write(uint8_t reg, uint8_t val)
{
    uint8_t b[2] = {reg, val};
    return i2c_master_transmit(s_exp, b, sizeof(b), 100);
}

static esp_err_t out_update(uint8_t set, uint8_t clear)
{
    xSemaphoreTake(s_mx, portMAX_DELAY);
    uint8_t v = (s_out | set) & ~clear;
    esp_err_t err = exp_write(EXP_REG_OUT, v);
    if (err == ESP_OK) s_out = v;
    xSemaphoreGive(s_mx);
    return err;
}

esp_err_t board_exp_init(void)
{
    s_mx = xSemaphoreCreateMutex();
    if (!s_mx) return ESP_ERR_NO_MEM;
    ESP_RETURN_ON_ERROR(board_i2c_add(EXP_ADDR, &s_exp), TAG, "expander");
    // The CH32V003 boots alongside the ESP32 (shared reset); give it a few tries.
    esp_err_t err = ESP_FAIL;
    for (int i = 0; i < 5 && err != ESP_OK; i++) {
        err = exp_write(EXP_REG_OUT, 0);
        if (err != ESP_OK) vTaskDelay(pdMS_TO_TICKS(20));
    }
    ESP_RETURN_ON_ERROR(err, TAG, "expander not answering");
    s_out = 0;
    ESP_RETURN_ON_ERROR(exp_write(EXP_REG_PWM, board_bl_duty(100)), TAG, "pwm");
    return exp_write(EXP_REG_DIR, EXP_DIR_OUTPUTS);
}

esp_err_t board_exp_touch_reset(bool hold)
{
    return hold ? out_update(0, EXIO_TP_RST) : out_update(EXIO_TP_RST, 0);
}

esp_err_t board_exp_sd_select(void)
{
    return out_update(EXIO_SD_CS, 0);
}

// Speaker amplifier, for board_audio_43c.c.
esp_err_t board_43c_amp(bool on)
{
    return on ? out_update(EXIO_PA, 0) : out_update(0, EXIO_PA);
}

static void backlight_apply(bool on, int pct)
{
    esp_err_t err = ESP_OK;
    xSemaphoreTake(s_mx, portMAX_DELAY);
    if (on) err = exp_write(EXP_REG_PWM, board_bl_duty(pct));
    uint8_t v = on ? (s_out | EXIO_DISP) : (s_out & ~EXIO_DISP);
    if (err == ESP_OK && v != s_out) {
        err = exp_write(EXP_REG_OUT, v);
        if (err == ESP_OK) s_out = v;
    }
    xSemaphoreGive(s_mx);
    if (err != ESP_OK) ESP_LOGW(TAG, "backlight write failed");
}

void board_backlight(bool on)
{
    backlight_apply(on, s_level);
}

void board_backlight_level(int pct)
{
    if (pct <= 0) {
        backlight_apply(false, s_level);
        return;
    }
    if (pct > 100) pct = 100;
    s_level = pct;
    backlight_apply(true, pct);
}

uint32_t board_caps(void)
{
    uint32_t caps = BOARD_CAP_BACKLIGHT_LEVEL | BOARD_CAP_RTC | BOARD_CAP_SPEAKER | BOARD_CAP_MIC | BOARD_CAP_SD;
#ifdef CONFIG_BUREAU_BATTERY
    caps |= BOARD_CAP_BATTERY_LEVEL;
#endif
    return caps;
}

const char *board_name(void)
{
    return "ESP32-S3-Touch-LCD-4.3C";
}

// Battery level from the expander's ADC. Only reported when CONFIG_BUREAU_BATTERY says a cell
// is fitted: with the battery switch off or no cell, the sense point sits at the charger's
// output and would read as a full battery. The CHRG/DONE signals only drive LEDs, so the
// charging state cannot be read: *charging is always false.
bool board_power_get(int *pct, bool *charging)
{
#ifdef CONFIG_BUREAU_BATTERY
    static int64_t s_at;
    static int s_mv = -1;
    int64_t now = esp_timer_get_time();
    if (s_mv < 0 || now - s_at >= 5000000) {  // the UI asks every second; the cell is slow
        uint8_t reg = EXP_REG_ADC, b[2];
        xSemaphoreTake(s_mx, portMAX_DELAY);
        esp_err_t err = i2c_master_transmit_receive(s_exp, &reg, 1, b, sizeof(b), 100);
        xSemaphoreGive(s_mx);
        if (err == ESP_OK) {
            int mv = board_batt_mv_from_raw(b[0] | (b[1] << 8));
            s_mv = s_mv < 0 ? mv : (s_mv * 3 + mv) / 4;  // smooth load steps (screen, Wi-Fi)
            s_at = now;
        }
        if (s_mv < 0) return false;
    }
    *pct = board_batt_pct(s_mv);
    *charging = false;
    return true;
#else
    (void)pct;
    (void)charging;
    return false;
#endif
}
