// What the user chose on the Settings tab. Saved on the board, so it survives
// a restart and does not depend on the computer.
#pragma once

#include <stdbool.h>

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
    SET_AMBIENT,        // Standby: a full-screen clock after two idle minutes
    SET_AMBIENT_ANALOG, // Standby shows an analog clock face (off: digital)
    SET_TAB_CLAUDE,
    SET_DND,            // do not disturb, always (no pop-ups, muted attention dots)
    SET_DND_NIGHT,      // do not disturb during the night hours (SET_DND wins when both are set)
    SET_MORNING,        // Standby shows a morning summary from 6:00 to 10:00
    SET_COUNT
};

typedef struct {
    bool on[SET_COUNT];
} settings_t;

// Everything shown, in Celsius, screen always on, Midnight theme, do not disturb off; the clock format and animations start from menuconfig.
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
