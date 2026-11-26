// Simulator stand-in for the board's optional hardware (board_caps.h), scripted with
// environment variables:
//
//   BUREAU_CAPS=43b|43c|7|all which board (default 43b: RTC only, backlight on/off;
//                            43c: backlight level, RTC, speaker, microphones, battery, microSD;
//                            7: microSD only, no clock chip, backlight on/off;
//                            all: the same as 43c today)
//   BUREAU_MIC=1200          the microphone's peak level (0-32767; default 900)
//   BUREAU_RTC=off           the clock chip doesn't answer; BUREAU_RTC=+3 runs 3 s ahead
//   BUREAU_SD=0              no card in the slot
//   BUREAU_WAV=out.wav       each sound played is also written there (16-bit mono WAV)
//   BUREAU_BATTERY           read by board_power_get in sim.c (as before)
//
// The backlight level is printed and kept: sim.c dims the image by it (sim_backlight_pct).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "board_caps.h"

static const char *env(const char *k, const char *def)
{
    const char *v = getenv(k);
    return v && *v ? v : def;
}

uint32_t board_caps(void)
{
    const char *c = env("BUREAU_CAPS", "43b");
    if (!strcmp(c, "43c") || !strcmp(c, "all")) {
        return BOARD_CAP_BACKLIGHT_LEVEL | BOARD_CAP_RTC | BOARD_CAP_SPEAKER | BOARD_CAP_MIC |
               BOARD_CAP_BATTERY_LEVEL | BOARD_CAP_SD;
    }
    if (!strcmp(c, "7")) return BOARD_CAP_SD;
    return BOARD_CAP_RTC;
}

const char *board_name(void)
{
    if (!strcmp(env("BUREAU_CAPS", "43b"), "7")) return "ESP32-S3-Touch-LCD-7";
    return board_caps() & BOARD_CAP_SPEAKER ? "ESP32-S3-Touch-LCD-4.3C" : "ESP32-S3-Touch-LCD-4.3B";
}

static int s_level = 100;
int sim_backlight_pct(void) { return board_caps() & BOARD_CAP_BACKLIGHT_LEVEL ? s_level : 100; }

void board_backlight_level(int pct)
{
    if (pct < 0) pct = 0;
    if (pct > 100) pct = 100;
    if (!(board_caps() & BOARD_CAP_BACKLIGHT_LEVEL)) pct = pct ? 100 : 0;
    s_level = pct;
    printf("backlight level %d\n", pct);
}

bool board_rtc_get(time_t *utc)
{
    if (!(board_caps() & BOARD_CAP_RTC) || !strcmp(env("BUREAU_RTC", ""), "off")) return false;
    *utc = time(NULL) + atoi(env("BUREAU_RTC", "0"));
    return true;
}

bool board_rtc_set(time_t utc)
{
    if (!(board_caps() & BOARD_CAP_RTC) || !strcmp(env("BUREAU_RTC", ""), "off")) return false;
    printf("rtc set %lld\n", (long long)utc);
    return true;
}

static void put16(FILE *f, unsigned v) { fputc(v & 255, f), fputc((v >> 8) & 255, f); }
static void put32(FILE *f, unsigned long v) { put16(f, v & 0xFFFF), put16(f, (v >> 16) & 0xFFFF); }

bool board_audio_play(const int16_t *pcm, size_t samples, int rate, int volume)
{
    if (!(board_caps() & BOARD_CAP_SPEAKER) || !pcm) return false;
    printf("audio: %zu samples @%d vol %d\n", samples, rate, volume);
    const char *path = getenv("BUREAU_WAV");
    if (path && *path) {
        FILE *f = fopen(path, "wb");
        if (f) {
            fwrite("RIFF", 1, 4, f), put32(f, 36 + samples * 2), fwrite("WAVEfmt ", 1, 8, f);
            put32(f, 16), put16(f, 1), put16(f, 1), put32(f, (unsigned long)rate), put32(f, (unsigned long)rate * 2);
            put16(f, 2), put16(f, 16), fwrite("data", 1, 4, f), put32(f, samples * 2);
            for (size_t i = 0; i < samples; i++) put16(f, (uint16_t)(pcm[i] * volume / 100));
            fclose(f);
        }
    }
    return true;
}

bool board_audio_busy(void) { return false; }
void board_audio_stop(void) {}

bool board_mic_level(int *peak)
{
    if (!(board_caps() & BOARD_CAP_MIC)) return false;
    *peak = atoi(env("BUREAU_MIC", "900"));
    return true;
}

bool board_sd_present(void) { return (board_caps() & BOARD_CAP_SD) && strcmp(env("BUREAU_SD", "1"), "0") != 0; }
