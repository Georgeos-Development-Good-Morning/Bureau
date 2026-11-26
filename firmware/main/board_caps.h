// Optional board hardware beyond the screen and touch: backlight level, real-time clock,
// audio and the hardware self-test. Each board implements these in its own board_*.c;
// a feature the board lacks reports so through board_caps() and its calls are no-ops,
// so the UI can hide controls instead of offering ones that do nothing.
//
// Boards: Waveshare ESP32-S3-Touch-LCD-4.3B (backlight on/off only, RTC, no audio)
//         Waveshare ESP32-S3-Touch-LCD-4.3C (adds audio; backlight PWM if the board has it)
//         Waveshare ESP32-S3-Touch-LCD-7    (as the 4.3B but no RTC)
// Selected at build time with CONFIG_BUREAU_BOARD_* (Kconfig.projbuild).
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <time.h>

enum {
    BOARD_CAP_BACKLIGHT_LEVEL = 1 << 0,  // board_backlight_level() dims; otherwise on/off only
    BOARD_CAP_RTC             = 1 << 1,  // a battery-backed clock chip
    BOARD_CAP_SPEAKER         = 1 << 2,  // audio out (a speaker may still not be plugged in)
    BOARD_CAP_MIC             = 1 << 3,  // microphones
    BOARD_CAP_BATTERY_LEVEL   = 1 << 4,  // board_power_get() can read a level
    BOARD_CAP_SD              = 1 << 5,  // microSD slot
};

// Which of the above this board has. Constant after board_init().
uint32_t board_caps(void);
// Human-readable board name for Settings > About, e.g. "ESP32-S3-Touch-LCD-4.3C".
const char *board_name(void);

// Backlight 0-100 (0 = off). Boards without BOARD_CAP_BACKLIGHT_LEVEL treat any value
// > 0 as fully on. Safe from any task.
void board_backlight_level(int pct);

// Real-time clock. Returns false when there is no RTC, the chip doesn't answer, or its
// time is invalid (lost power with no coin cell). Times are UTC.
bool board_rtc_get(time_t *utc);
bool board_rtc_set(time_t utc);

// Audio out: plays signed 16-bit mono PCM at `rate` Hz. Copies nothing: `pcm` must stay
// valid until board_audio_busy() is false (use static or PSRAM buffers). `volume` 0-100.
// Returns false without a speaker cap or when the codec failed to start.
bool board_audio_play(const int16_t *pcm, size_t samples, int rate, int volume);
bool board_audio_busy(void);
void board_audio_stop(void);

// Microphone level for the self-test: fills *peak with the peak amplitude (0-32767) of
// the last ~100 ms. Returns false without BOARD_CAP_MIC or if capture failed.
bool board_mic_level(int *peak);

// microSD presence for the self-test (true = a card mounted).
bool board_sd_present(void);
