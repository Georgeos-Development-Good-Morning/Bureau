// What the user chose on the Settings tab. Saved on the board, so it survives
// a restart and does not depend on the computer.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "sdkconfig.h"

// ---- the switches --------------------------------------------------------------------------
// One row per switch: its key, the name and the line under it Settings shows (NULL name: the
// page's own name, ui_page_t.name; NULL hint: none), whether it starts on, the switch it only
// matters with (-1: none), and the Settings section that lists it. The enum, the defaults and
// Settings' texts and greying all come from this one list, so a new switch is one row here
// (and its place in ui_settings.c's section_build).
//
// APPEND ONLY: saved values are matched by position (bit i of the saved words is row i), so
// a row never moves or goes; test_settings.c pins the older positions.
//
// The numbers a hint shows come from menuconfig (the night hours).
#define SETTINGS_XSTR_(x) #x
#define SETTINGS_XSTR(x) SETTINGS_XSTR_(x)
#ifdef CONFIG_BUREAU_ANIMATIONS
#define SETTINGS_DEF_ANIM true
#else
#define SETTINGS_DEF_ANIM false
#endif
#ifdef CONFIG_BUREAU_24H
#define SETTINGS_DEF_24H true
#else
#define SETTINGS_DEF_24H false
#endif
#define SETTINGS_NIGHT_TEXT SETTINGS_XSTR(CONFIG_BUREAU_NIGHT_START) ":00 to " SETTINGS_XSTR(CONFIG_BUREAU_NIGHT_END) ":00"

// Settings sections (the rail in ui_settings.c lists them in this order).
enum { SETS_LOOK, SETS_HOME, SETS_APPS, SETS_DISPLAY, SETS_SOUND, SETS_COMPUTER };

//   X(key,               name,                       hint,                                          on,   parent,           section)
#define SETTINGS_LIST(X) \
    X(SET_HOME_WEATHER,   "Weather",                  NULL,                                          true,  -1,               SETS_HOME) \
    X(SET_HOME_LOAD,      "Computer load",            "CPU, memory and graphics rings",              true,  -1,               SETS_HOME) \
    X(SET_HOME_MEDIA,     "Now playing",              NULL,                                          true,  -1,               SETS_HOME) \
    X(SET_TAB_SYSTEM,     NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TAB_MUSIC,      NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TAB_SHORTCUTS,  NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_ANIMATIONS,     "Animations",               "Page transitions and live motion",            SETTINGS_DEF_ANIM, -1,   SETS_LOOK) \
    X(SET_CLOCK_24H,      "24-hour clock",            NULL,                                          SETTINGS_DEF_24H, -1,    SETS_DISPLAY) \
    X(SET_FAHRENHEIT,     "Fahrenheit",               "°F and mph instead of °C and km/h",           false, -1,               SETS_DISPLAY) \
    X(SET_TAB_SHOPPING,   NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TAB_TRANSIT,    NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TRANSIT_METRO,  "Metro lines",              NULL,                                          true,  SET_TAB_TRANSIT,  SETS_APPS) \
    X(SET_TRANSIT_BUSES,  "Next buses",               NULL,                                          true,  SET_TAB_TRANSIT,  SETS_APPS) \
    X(SET_TAB_LIGHTS,     NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TAB_GITHUB,     NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_TAB_AGENDA,     NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_SLEEP_WITH_PC,  "Sleep with the computer",  "Off with its monitor, or 5 min after it goes", false, -1,               SETS_DISPLAY) \
    X(SET_NIGHT_OFF,      "Off at night",             "Screen off from " SETTINGS_NIGHT_TEXT,        false, -1,               SETS_DISPLAY) \
    X(SET_THEME_AURORA,   NULL,                       NULL,                                          false, -1,               SETS_LOOK) /* Aurora (colourful tiles); neither theme bit = Midnight */ \
    X(SET_THEME_FROST,    NULL,                       NULL,                                          false, -1,               SETS_LOOK) /* Frost (light); wins over Aurora if both are set */ \
    X(SET_AMBIENT,        "Standby when idle",        "A full-screen clock when nobody touches it",  true,  -1,               SETS_DISPLAY) /* after SETN_STANDBY_MIN idle minutes */ \
    X(SET_AMBIENT_ANALOG, "Analog clock face",        NULL,                                          false, -1,               SETS_DISPLAY) /* off: digital */ \
    X(SET_TAB_CLAUDE,     NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_DND,            NULL,                       NULL,                                          false, -1,               SETS_DISPLAY) /* do not disturb, always */ \
    X(SET_DND_NIGHT,      NULL,                       NULL,                                          false, -1,               SETS_DISPLAY) /* during the night hours (SET_DND wins) */ \
    X(SET_MORNING,        "Morning summary",          "Weather, agenda, bus and list on Standby",     true,  -1,               SETS_DISPLAY) /* Standby's morning summary */ \
    X(SET_SOUND,          "Sounds",                   "Chimes from the board's speaker",             true,  -1,               SETS_SOUND) /* boards with BOARD_CAP_SPEAKER */ \
    X(SET_SOUND_CLAUDE,   "Agent chime",              "When a session waits for your answer",        true,  SET_SOUND,        SETS_SOUND) \
    X(SET_SOUND_TOUCH,    "Touch clicks",             "A short click on each tap",                   false, SET_SOUND,        SETS_SOUND) \
    X(SET_CLAUDE_ALERTS,  "Alerts",                   "A pop-up when a session needs you",           true,  SET_TAB_CLAUDE,   SETS_APPS) \
    X(SET_TAB_WEATHER,    NULL,                       NULL,                                          true,  -1,               SETS_APPS) \
    X(SET_CONFIRM_UPDATES, "Confirm updates here",    "Ask here before a computer installs firmware", true, -1,               SETS_COMPUTER) /* on by default */ \
    /* Bits from 32 on are saved in a second word ("set_bits2"); older firmware ignores it. */ \
    X(SET_DEBUG,          "Debug pages",              "Lets a paired computer fetch screenshots",    false, -1,               SETS_COMPUTER) /* GET /debug/screenshot and /debug/perf; off by default */ \
    X(SET_AZERTY,         NULL,                       NULL,                                          false, -1,               SETS_DISPLAY) /* the on-screen keyboards; switched by their own key (ui_setup.c) */ \
    X(SET_CLAUDE_FULL,    "Full-screen alerts",       "Covers the page until you answer or dismiss it", true, SET_CLAUDE_ALERTS, SETS_APPS) /* off: a short line at the top */

enum {
#define SETTINGS_ENUM_ROW(key, name, hint, on, parent, sec) key,
    SETTINGS_LIST(SETTINGS_ENUM_ROW)
#undef SETTINGS_ENUM_ROW
    SET_COUNT
};

typedef struct {
    const char *name;  // NULL: the page's name
    const char *hint;  // NULL: no line under the name
    bool on;           // the default
    int16_t parent;    // the SET_* it only matters with, or -1
    uint8_t section;   // SETS_*
} settings_info_t;

static const settings_info_t SETTINGS_INFO[SET_COUNT] = {
#define SETTINGS_INFO_ROW(key, name, hint, on, parent, sec) [key] = {name, hint, on, parent, sec},
    SETTINGS_LIST(SETTINGS_INFO_ROW)
#undef SETTINGS_INFO_ROW
};

// Settings that are numbers (0-255), saved apart from the bits. Append only, like SET_*.
enum {
    SETN_BRIGHTNESS,        // backlight, percent (boards with BOARD_CAP_BACKLIGHT_LEVEL)
    SETN_NIGHT_BRIGHTNESS,  // backlight during the night hours when "Off at night" is not set
    SETN_VOLUME,            // speaker volume, percent
    SETN_IDLE_OFF_MIN,      // screen off after this many minutes without a touch; 0 = never
    SETN_STANDBY_MIN,       // Standby opens after this many minutes without a touch
    SETN_MORNING_START,     // Standby's morning summary: from this hour...
    SETN_MORNING_END,       // ...until this one (their ranges don't overlap: never empty)
    SETN_COUNT
};

typedef struct {
    bool on[SET_COUNT];
    uint8_t num[SETN_COUNT];
    // Not a choice but kept with them: the moon button's "just this night" (ui_screen_dnd_hold),
    // so a restart doesn't end it. 0: none.
    int64_t dnd_hold;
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
    [SETN_MORNING_START] = {0, 8, 6},
    [SETN_MORNING_END] = {9, 18, 10},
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

// The defaults in SETTINGS_INFO: everything shown, in Celsius, screen always on, Midnight theme,
// do not disturb off, sounds on but no touch clicks, full brightness; the clock format and
// animations start from menuconfig.
static inline void settings_defaults(settings_t *s)
{
    for (int i = 0; i < SET_COUNT; i++) s->on[i] = SETTINGS_INFO[i].on;
    for (int i = 0; i < SETN_COUNT; i++) s->num[i] = SETTINGS_NUM_RANGE[i].def;
    s->dnd_hold = 0;
}

// ---- how the switches are saved (pure: settings.c only moves the words to and from NVS) -----
// Switch i is bit i of a 64-bit value kept as two words, "set_bits" (0-31) and "set_bits2"
// (32-63), and `set_count` says how many switches the saving firmware had, so switches added
// later keep their default. A firmware with 32 switches or fewer never reads set_bits2, and
// reads its own bits from set_bits: a rollback loses nothing.
_Static_assert(SET_COUNT <= 64, "settings are saved as the bits of two uint32_t");

static inline uint64_t settings_pack(const settings_t *s)
{
    uint64_t bits = 0;
    for (int i = 0; i < SET_COUNT; i++) bits |= (uint64_t)s->on[i] << i;
    return bits;
}

// What was found in storage: each word and `set_count` as read, with whether it was there.
typedef struct {
    bool have_lo, have_count, have_hi;
    uint32_t lo, hi;
    uint8_t count;
} settings_saved_t;

// How many switches the saved words speak for: 0 when nothing usable was saved, `count`
// otherwise, but no more than 32 when the second word is missing (written by a firmware that
// lost it, or never written). Fills *bits with the two words.
static inline int settings_migrate(const settings_saved_t *sv, uint64_t *bits)
{
    *bits = 0;
    if (!sv->have_lo || !sv->have_count) return 0;
    int count = sv->count;
    if (count > 32 && !sv->have_hi) count = 32;
    *bits = (uint64_t)(sv->have_hi ? sv->hi : 0) << 32 | sv->lo;
    return count;
}

// Switches 0..count-1 take their saved bit; the rest (added by a later firmware than the one
// that saved) keep what *s has. A count above SET_COUNT (saved by a newer firmware) is cut.
static inline void settings_unpack(settings_t *s, uint64_t bits, int count)
{
    for (int i = 0; i < SET_COUNT && i < count; i++) s->on[i] = (bits >> i) & 1;
}

// A switch's state, from any task: an atomic read of one byte the UI task writes (a stale value
// for a moment is harmless to every reader).
bool settings_on(int key);

// Defaults, then whatever was saved. Also adds the settings to the saver (saver.h).
void settings_load(settings_t *s);
// The settings changed: copies `s` now (on the UI task, display lock held) and the saver writes
// that copy SETTINGS_SAVE_DELAY_MS after the last change, only the keys that changed. A run of
// toggles is one write; a power cut in that window loses only those last taps.
#define SETTINGS_SAVE_DELAY_MS 2000
void settings_save_soon(const settings_t *s);
// With the display lock held, retry a failed write made without a saver.
bool settings_retry_direct(void);
