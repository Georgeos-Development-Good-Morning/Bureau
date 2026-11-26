// Audio on the Waveshare ESP32-S3-Touch-LCD-4.3C: ES8311 codec -> NS4150B amplifier -> MX1.25
// speaker header, and an ES7210 ADC for the two microphones, on one I2S port (duplex, mono,
// 16-bit) driven through Espressif's esp_codec_dev. Pins, addresses and sources:
// docs/BOARD_4.3C.md (from Waveshare's ESP32-S3-Touch-LCD-4.3C schematic V1.1 and its BSP).
//
// Nothing starts until the first sound or microphone request: then one small task brings the
// codecs up and from there plays queued sounds and, while the self-test polls, reads the
// microphones. Callers never wait on I2C or I2S. The amplifier is on only while playing.
#include "board_caps.h"
#include "driver/i2s_std.h"
#include "es7210_adc.h"
#include "es8311_codec.h"
#include "esp_codec_dev.h"
#include "esp_codec_dev_defaults.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "board_priv.h"

static const char *TAG = "audio";

esp_err_t board_43c_amp(bool on);  // board_43c.c

#define I2S_PORT     I2S_NUM_1
#define PIN_I2S_MCLK 6
#define PIN_I2S_BCLK 44
#define PIN_I2S_WS   16
#define PIN_I2S_DOUT 15  // to the ES8311
#define PIN_I2S_DIN  43  // from the ES7210
#define ES8311_ADDR8 ES8311_CODEC_DEFAULT_ADDR  // 0x30 = 7-bit 0x18 (CE pulled low)
#define ES7210_ADDR8 ES7210_CODEC_DEFAULT_ADDR  // 0x80 = 7-bit 0x40 (AD0 = AD1 = low)

#define DEFAULT_RATE  16000
#define MIC_GAIN_DB   24.0f
#define MIC_BLOCK_MS  100
#define MIC_IDLE_MS   2000  // stop reading once board_mic_level() has not been called this long
#define CHUNK         512   // samples per write: how quickly a stop takes effect

typedef struct {
    const int16_t *pcm;
    size_t n;
    int rate, volume;
    uint32_t gen;
} play_req_t;

enum { ST_OFF, ST_STARTING, ST_READY, ST_FAILED };

static volatile int s_state = ST_OFF;
static QueueHandle_t s_q;
static SemaphoreHandle_t s_mx;
static volatile bool s_busy;
static volatile uint32_t s_gen;      // bumped by board_audio_stop(); older requests stop
static volatile int64_t s_mic_poll;  // last board_mic_level() call, µs
static volatile int s_peak;
static esp_codec_dev_handle_t s_spk, s_mic;
static int s_rate;

static bool codecs_open(int rate)
{
    if (rate == s_rate) return true;
    if (s_rate) {
        esp_codec_dev_close(s_spk);
        esp_codec_dev_close(s_mic);
        s_rate = 0;
    }
    esp_codec_dev_sample_info_t fs = {.sample_rate = rate, .channel = 1, .bits_per_sample = 16};
    if (esp_codec_dev_open(s_spk, &fs) != ESP_CODEC_DEV_OK) return false;
    if (esp_codec_dev_open(s_mic, &fs) != ESP_CODEC_DEV_OK) {
        esp_codec_dev_close(s_spk);
        return false;
    }
    esp_codec_dev_set_in_gain(s_mic, MIC_GAIN_DB);
    s_rate = rate;
    return true;
}

static bool codecs_start(void)
{
    i2s_chan_handle_t tx = NULL, rx = NULL;
    i2s_chan_config_t chan = I2S_CHANNEL_DEFAULT_CONFIG(I2S_PORT, I2S_ROLE_MASTER);
    chan.auto_clear = true;  // silence, not the last buffer, when playback runs dry
    if (i2s_new_channel(&chan, &tx, &rx) != ESP_OK) return false;
    i2s_std_config_t std = {
        .clk_cfg = I2S_STD_CLK_DEFAULT_CONFIG(DEFAULT_RATE),
        .slot_cfg = I2S_STD_PHILIPS_SLOT_DEFAULT_CONFIG(I2S_DATA_BIT_WIDTH_16BIT, I2S_SLOT_MODE_MONO),
        .gpio_cfg = {
            .mclk = PIN_I2S_MCLK, .bclk = PIN_I2S_BCLK, .ws = PIN_I2S_WS,
            .dout = PIN_I2S_DOUT, .din = PIN_I2S_DIN,
        },
    };
    if (i2s_channel_init_std_mode(tx, &std) != ESP_OK || i2s_channel_init_std_mode(rx, &std) != ESP_OK ||
        i2s_channel_enable(tx) != ESP_OK || i2s_channel_enable(rx) != ESP_OK) {
        goto fail;
    }

    audio_codec_i2s_cfg_t i2s_cfg = {.port = I2S_PORT, .rx_handle = rx, .tx_handle = tx};
    const audio_codec_data_if_t *data_if = audio_codec_new_i2s_data(&i2s_cfg);
    audio_codec_i2c_cfg_t spk_i2c = {.port = I2C_NUM_0, .addr = ES8311_ADDR8, .bus_handle = board_i2c_bus()};
    audio_codec_i2c_cfg_t mic_i2c = {.port = I2C_NUM_0, .addr = ES7210_ADDR8, .bus_handle = board_i2c_bus()};
    const audio_codec_ctrl_if_t *spk_ctrl = audio_codec_new_i2c_ctrl(&spk_i2c);
    const audio_codec_ctrl_if_t *mic_ctrl = audio_codec_new_i2c_ctrl(&mic_i2c);
    const audio_codec_gpio_if_t *gpio_if = audio_codec_new_gpio();
    if (!data_if || !spk_ctrl || !mic_ctrl || !gpio_if) goto fail;

    es8311_codec_cfg_t es8311 = {
        .ctrl_if = spk_ctrl,
        .gpio_if = gpio_if,
        .codec_mode = ESP_CODEC_DEV_WORK_MODE_DAC,
        .pa_pin = -1,  // the amplifier enable is on the I/O expander: board_43c_amp()
        .use_mclk = true,
        // The NS4150B runs from 3.3 V here (schematic), as does the codec.
        .hw_gain = {.pa_voltage = 3.3f, .codec_dac_voltage = 3.3f},
    };
    es7210_codec_cfg_t es7210 = {.ctrl_if = mic_ctrl, .mic_selected = ES7210_SEL_MIC1 | ES7210_SEL_MIC2};
    const audio_codec_if_t *spk_if = es8311_codec_new(&es8311);
    const audio_codec_if_t *mic_if = es7210_codec_new(&es7210);
    if (!spk_if || !mic_if) goto fail;
    esp_codec_dev_cfg_t spk_cfg = {.dev_type = ESP_CODEC_DEV_TYPE_OUT, .codec_if = spk_if, .data_if = data_if};
    esp_codec_dev_cfg_t mic_cfg = {.dev_type = ESP_CODEC_DEV_TYPE_IN, .codec_if = mic_if, .data_if = data_if};
    s_spk = esp_codec_dev_new(&spk_cfg);
    s_mic = esp_codec_dev_new(&mic_cfg);
    if (!s_spk || !s_mic || !codecs_open(DEFAULT_RATE)) goto fail;
    ESP_LOGI(TAG, "codecs ready");
    return true;

fail:
    // Left allocated on purpose: a failed start is not retried, and the handles are small.
    ESP_LOGW(TAG, "codec start failed: no speaker or microphone");
    return false;
}

static void play(const play_req_t *r)
{
    if (!codecs_open(r->rate)) {
        ESP_LOGW(TAG, "can't play at %d Hz", r->rate);
        return;
    }
    esp_codec_dev_set_out_vol(s_spk, r->volume);
    board_43c_amp(true);
    for (size_t i = 0; i < r->n && r->gen == s_gen; i += CHUNK) {
        size_t n = r->n - i < CHUNK ? r->n - i : CHUNK;
        esp_codec_dev_write(s_spk, (void *)(r->pcm + i), (int)(n * sizeof(int16_t)));
    }
    // Let the DMA buffers (6 x 240 frames) drain before the amplifier goes off; auto_clear
    // keeps the line at zero meanwhile, so there is no click.
    vTaskDelay(pdMS_TO_TICKS(6 * 240 * 1000 / r->rate + 20));
    board_43c_amp(false);
}

static void mic_block(int16_t *buf, size_t n)
{
    if (!codecs_open(s_rate ? s_rate : DEFAULT_RATE)) return;
    if (esp_codec_dev_read(s_mic, buf, (int)(n * sizeof(int16_t))) != ESP_CODEC_DEV_OK) return;
    int peak = 0;
    for (size_t i = 0; i < n; i++) {
        int v = buf[i] < 0 ? -(int)buf[i] : buf[i];
        if (v > peak) peak = v;
    }
    s_peak = peak > 32767 ? 32767 : peak;
}

static void audio_task(void *arg)
{
    bool ok = codecs_start();
    s_state = ok ? ST_READY : ST_FAILED;
    int16_t *mic_buf = NULL;
    size_t mic_n = 0;
    play_req_t r;
    while (ok) {
        bool mic = (esp_timer_get_time() - s_mic_poll) < (int64_t)MIC_IDLE_MS * 1000;
        if (xQueueReceive(s_q, &r, mic ? 0 : pdMS_TO_TICKS(500)) == pdTRUE) {
            play(&r);
        } else if (mic) {
            size_t n = (size_t)(s_rate ? s_rate : DEFAULT_RATE) * MIC_BLOCK_MS / 1000;
            if (n > mic_n) {
                heap_caps_free(mic_buf);
                mic_buf = heap_caps_malloc(n * sizeof(int16_t), MALLOC_CAP_SPIRAM);
                mic_n = mic_buf ? n : 0;
            }
            if (mic_buf) mic_block(mic_buf, n);
        }
        xSemaphoreTake(s_mx, portMAX_DELAY);
        if (uxQueueMessagesWaiting(s_q) == 0) s_busy = false;
        xSemaphoreGive(s_mx);
    }
    s_busy = false;
    // Without codecs there is nothing to do; the queue stays and requests are refused.
    vTaskDelete(NULL);
}

// Starts the audio task on first use. False once the codecs have failed to start.
static bool ensure_started(void)
{
    if (!(board_caps() & BOARD_CAP_SPEAKER)) return false;
    int st = s_state;
    if (st == ST_STARTING || st == ST_READY) return true;
    if (st == ST_FAILED) return false;
    static portMUX_TYPE lock = portMUX_INITIALIZER_UNLOCKED;
    static bool claimed;
    bool mine = false;
    taskENTER_CRITICAL(&lock);
    if (!claimed) claimed = mine = true;
    taskEXIT_CRITICAL(&lock);
    if (!mine) return false;  // another task is starting it right now; ask again later
    static StaticQueue_t q_buf;
    static uint8_t q_store[sizeof(play_req_t)];
    static StaticSemaphore_t mx_buf;
    s_q = xQueueCreateStatic(1, sizeof(play_req_t), q_store, &q_buf);
    s_mx = xSemaphoreCreateMutexStatic(&mx_buf);
    s_state = ST_STARTING;  // only now are s_q and s_mx usable by other callers
    // Below the LVGL task (4) so sound never costs a frame; core 0, away from LVGL.
    if (xTaskCreatePinnedToCore(audio_task, "audio", 4096, NULL, 3, NULL, 0) != pdPASS) {
        s_state = ST_FAILED;
        return false;
    }
    return true;
}

bool board_audio_play(const int16_t *pcm, size_t samples, int rate, int volume)
{
    if (!pcm || samples == 0 || rate < 8000 || rate > 48000 || !ensure_started()) return false;
    play_req_t r = {
        .pcm = pcm, .n = samples, .rate = rate,
        .volume = volume < 0 ? 0 : volume > 100 ? 100 : volume, .gen = s_gen,
    };
    xSemaphoreTake(s_mx, portMAX_DELAY);
    s_busy = true;
    xQueueOverwrite(s_q, &r);  // a newer sound replaces one still waiting
    xSemaphoreGive(s_mx);
    return true;
}

bool board_audio_busy(void)
{
    return s_busy;
}

void board_audio_stop(void)
{
    if (s_state != ST_STARTING && s_state != ST_READY) return;
    s_gen++;  // the playing request sees this between chunks
    if (s_q) xQueueReset(s_q);
}

bool board_mic_level(int *peak)
{
    if (!(board_caps() & BOARD_CAP_MIC) || !ensure_started()) return false;
    s_mic_poll = esp_timer_get_time();
    *peak = s_peak;
    return s_state != ST_FAILED;
}
