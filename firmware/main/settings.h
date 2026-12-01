// What the user chose on the Settings tab. Saved on the board, so it survives
// a restart and does not depend on the computer.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "sdkconfig.h"

// Append new settings at the end only: saved values are matched by position.
enum {
    SET_HOME_WEATHER,   // weather on the Home tab
    SET_HOME_LOAD,      // CPU / RAM / GPU tiles on the Home tab
    SET_HOME_MEDIA,     // now-playing strip on the Home tab
    SET_TAB_SYSTEM,
    SET_TAB_MUSIC,
    SET_TAB_SHORTCUTS,
    SET_ANIMATIONS,
    SET_CLOCK_24H,
    SET_FAHRENHEIT,
    SET_TAB_SHOPPING,
    SET_TAB_TRANSIT,
    SET_TRANSIT_METRO,  // metro lines on the Transit tab
    SET_TRANSIT_BUSES,  // next buses on the Transit tab
    SET_TAB_LIGHTS,
    SET_TAB_GITHUB,
    SET_TAB_AGENDA,
    SET_SLEEP_WITH_PC,  // screen off once the computer has been away 5 minutes
    SET_NIGHT_OFF,      // screen off during the night hours set in menuconfig
    SET_THEME_AURORA,   // theme: Aurora (colourful tiles); neither theme bit = Midnight
    SET_THEME_FROST,    // theme: Frost (light); wins over Aurora if both are set
    SET_AMBIENT,        // Standby: a full-screen clock after SETN_STANDBY_MIN idle minutes
    SET_AMBIENT_ANALOG, // Standby shows an analog clock face (off: digital)
    SET_TAB_CLAUDE,
    SET_DND,            // do not disturb, always (no pop-ups, muted attention dots)
    SET_DND_NIGHT,      // do not disturb during the night hours (SET_DND wins when both are set)
    SET_MORNING,        // Standby shows a morning summary from 6:00 to 10:00
    SET_SOUND,          // sounds from the speaker at all (boards with BOARD_CAP_SPEAKER)
    SET_SOUND_CLAUDE,   // a chime when a Claude Code session needs approval
    SET_SOUND_TOUCH,    // a short click on each tap
    SET_CLAUDE_ALERTS,  // a pop-up when a Claude Code session needs approval or has a question
    SET_TAB_WEATHER,    // the Weather app (forecast) in the dock and "All apps"
    SET_CONFIRM_UPDATES, // ask on the screen before a computer installs firmware (on by default)
    // Bits from 32 on are saved in a second word ("set_bits2"); older firmware ignores it.
    SET_DEBUG,          // GET /debug/screenshot and /debug/perf answer a paired computer (off by default)
    SET_COUNT
};

// Settings that are numbers (0-255), saved apart from the bits. Append only, like SET_*.
enum {
    SETN_BRIGHTNESS,        // backlight, percent (boards with BOARD_CAP_BACKLIGHT_LEVEL)
    SETN_NIGHT_BRIGHTNESS,  // backlight during the night hours when "Off at night" is not set
    SETN_VOLUME,            // speaker volume, percent
    SETN_IDLE_OFF_MIN,      // screen off after this many minutes without a touch; 0 = never
    SETN_STANDBY_MIN,       // Standby opens after this many minutes without a touch
    SETN_COUNT
};

typedef struct {
    bool on[SET_COUNT];
    uint8_t num[SETN_COUNT];
} settings_t;

// Each number's range and default.
typedef struct {
    uint8_t min, max, def;
} settings_num_range_t;

static const settings_num_range_t SETTINGS_NUM_RANGE[SETN_COUNT] = {
    [SETN_BRIGHTNESS] = {10, 100, 100},
    [SETN_NIGHT_BRIGHTNESS] = {10, 100, 20},
    [SETN_VOLUME] = {0, 100, 60},
    [SETN_IDLE_OFF_MIN] = {0, 240, 0},
    [SETN_STANDBY_MIN] = {1, 60, 2},
};

static inline uint8_t settings_num_clamp(int k, int v)
{
    if (k < 0 || k >= SETN_COUNT) return 0;
    const settings_num_range_t *r = &SETTINGS_NUM_RANGE[k];
    return (uint8_t)(v < r->min ? r->min : v > r->max ? r->max : v);
}

// Takes the numbers saved by any firmware: the first `n` bytes of `saved` (fewer than
// SETN_COUNT from an older firmware, more from a newer one); each is clamped to its range,
// and numbers not in `saved` keep what *s has.
static inline void settings_nums_apply(settings_t *s, const uint8_t *saved, size_t n)
{
    for (size_t i = 0; saved && i < n && i < SETN_COUNT; i++) s->num[i] = settings_num_clamp((int)i, saved[i]);
}

// Everything shown, in Celsius, screen always on, Midnight theme, do not disturb off, sounds on
// but no touch clicks, full brightness; the clock format and animations start from menuconfig.
static inline void settings_defaults(settings_t *s)
{
    for (int i = 0; i < SET_COUNT; i++) s->on[i] = true;
    s->on[SET_FAHRENHEIT] = false;
    s->on[SET_SLEEP_WITH_PC] = false;
    s->on[SET_NIGHT_OFF] = false;
    s->on[SET_THEME_AURORA] = false;  // Midnight
    s->on[SET_THEME_FROST] = false;
    s->on[SET_AMBIENT_ANALOG] = false;  // digital face
    s->on[SET_DND] = false;
    s->on[SET_DND_NIGHT] = false;
    s->on[SET_SOUND_TOUCH] = false;
    s->on[SET_DEBUG] = false;  // the debug pages show the screen: only when asked for
    for (int i = 0; i < SETN_COUNT; i++) s->num[i] = SETTINGS_NUM_RANGE[i].def;
#ifndef CONFIG_BUREAU_ANIMATIONS
    s->on[SET_ANIMATIONS] = false;
#endif
#ifndef CONFIG_BUREAU_24H
    s->on[SET_CLOCK_24H] = false;
#endif
}

// Defaults, then whatever was saved.
void settings_load(settings_t *s);
void settings_save(const settings_t *s);
