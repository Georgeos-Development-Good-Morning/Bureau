// Copied from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
//
// Waveshare ESP32-S3-Touch-LCD-7 (800x480): CH422G I/O expander for touch reset, LCD reset,
// backlight enable (on/off only: the LED driver's dimming input is a test pad) and the SD card
// select. microSD; no audio; no clock chip; the battery header has no voltage sense.
// Sources: docs/BOARD.md.
#include "board.h"
#include "board_caps.h"
#include "board_power.h"
#include "board_priv.h"
#include "esp_check.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static const char *TAG = "board_ch422g";

// The CH422G is driven by writing single bytes to fixed "addresses":
// 0x24 sets the mode register, 0x38 sets the EXIO0-7 output levels.
#define CH422G_MODE   0x24
#define CH422G_OUT    0x38
#define EXIO_TP_RST   (1u << 1)
#define EXIO_BL       (1u << 2)
#define EXIO_LCD_RST  (1u << 3)
#define EXIO_SD_CS    (1u << 4)
// Deliberately never set, as in Waveshare's own code for this board (docs/BOARD.md):
// USB_SEL high switches the USB-C port's D+/D- (the USB-Serial-JTAG console) over to the CAN
// transceiver. LCD_VDD_EN is the shutdown pin of the panel's AP3012 bias regulator. Both have
// 10k pull-downs. The first expander write (board_exp_touch_reset) sets the whole output byte,
// so both are driven low within milliseconds of boot even if earlier firmware left them high.
#define EXIO_USB_SEL     (1u << 5)
#define EXIO_LCD_VDD_EN  (1u << 6)

static i2c_master_dev_handle_t s_exp_mode, s_exp_out;
static SemaphoreHandle_t s_mx;
static uint8_t s_exio;

// Caller holds s_mx (or is board_init, before any other task can call in).
static esp_err_t exio_set(uint8_t value)
{
    esp_err_t err = i2c_master_transmit(s_exp_out, &value, 1, 100);
    if (err == ESP_OK) s_exio = value;
    return err;
}

static esp_err_t exio_update(uint8_t set, uint8_t clear)
{
    xSemaphoreTake(s_mx, portMAX_DELAY);
    esp_err_t err = exio_set((s_exio | set) & ~clear);
    xSemaphoreGive(s_mx);
    return err;
}

esp_err_t board_exp_init(void)
{
    s_mx = xSemaphoreCreateMutex();
    if (!s_mx) return ESP_ERR_NO_MEM;
    ESP_RETURN_ON_ERROR(board_i2c_add(CH422G_MODE, &s_exp_mode), TAG, "ch422g mode");
    ESP_RETURN_ON_ERROR(board_i2c_add(CH422G_OUT, &s_exp_out), TAG, "ch422g out");
    uint8_t mode = 0x01; // push-pull outputs on EXIO0-7
    return i2c_master_transmit(s_exp_mode, &mode, 1, 100);
}

esp_err_t board_exp_touch_reset(bool hold)
{
    // LCD_RST stays high (panel out of reset) throughout. EXPERIMENT (2026-11-27): LCD_VDD_EN
    // high, enabling the panel's AP3012 bias regulator as the schematic suggests, to see whether
    // the picture gets brighter / less washed out (docs/BOARD.md, open questions).
    const uint8_t on = EXIO_LCD_RST | EXIO_LCD_VDD_EN;
    return hold ? exio_update(on, EXIO_TP_RST) : exio_update(on | EXIO_TP_RST, 0);
}

esp_err_t board_exp_sd_select(void)
{
    return exio_update(EXIO_SD_CS, 0);
}

void board_backlight(bool on)
{
    if ((on ? exio_update(EXIO_BL, 0) : exio_update(0, EXIO_BL)) != ESP_OK) {
        ESP_LOGW(TAG, "backlight write failed");
    }
}

void board_backlight_level(int pct)
{
    board_backlight(pct > 0);
}

uint32_t board_caps(void)
{
    return BOARD_CAP_SD;  // no clock chip, audio, dimming or battery sense (schematic V1.2)
}

const char *board_name(void)
{
    return "ESP32-S3-Touch-LCD-7";
}

// No clock chip: the time comes from SNTP once Wi-Fi is up.
bool board_rtc_get(time_t *utc)
{
    (void)utc;
    return false;
}

bool board_rtc_set(time_t utc)
{
    (void)utc;
    return false;
}

// USB powered as far as the firmware knows: the board has a Li-ion header and charger, but
// nothing reports the cell's voltage to the ESP32. The UI shows a battery only when this says so.
bool board_power_get(int *pct, bool *charging)
{
    (void)pct;
    (void)charging;
    return false;
}

bool board_audio_play(const int16_t *pcm, size_t samples, int rate, int volume)
{
    (void)pcm;
    (void)samples;
    (void)rate;
    (void)volume;
    return false;
}

bool board_audio_busy(void) { return false; }
void board_audio_stop(void) {}

bool board_mic_level(int *peak)
{
    (void)peak;
    return false;
}
