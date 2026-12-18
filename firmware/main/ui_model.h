// The model: everything the board was told, and the rules for what the computer sends.
//
// No LVGL in here, so the host tests can drive it (firmware/tests/test_model.c): a message
// goes in through the same ui_set_*() the web server calls, and the test reads g_ui.
//
//   ui_taps.c    the tap ledger: what was asked of a light and has not come back (no LVGL either).
//   ui_actions.c the action ledger: every other action sent and not answered yet (no LVGL either).
//   ui_model.c   stores what the computer says (ui_set_* for its messages), keeps a seek or
//                volume change pending until the computer agrees, and forgets the computer's
//                data when it goes away. One row per kind of data (UI_PC_*) says which event
//                tells the pages and how that data is cleared.
//   ui.c         shows it: implements ui_model_now() and ui_model_stored() below, and owns
//                what is not the computer's (settings, weather, album art pixels, power).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "settings.h"
#include "ui_types.h"

#define UI_TITLE_LEN 96  // a track's title or artist; the companion's board_slots::MEDIA_TEXT is 95
#define UI_LYRIC_LEN 160  // one lyric line (the parser keeps up to HUB_LYRIC_TEXT_LEN bytes)
#define UI_CHART_POINTS 60  // samples kept for the System charts and Home's sparkline

// Who holds Standby off (g_ui.hold_ambient): System's performance mode, set-up, the self-test.
enum { UI_HOLD_PERF = 1, UI_HOLD_SETUP = 2, UI_HOLD_SELFTEST = 4 };

// Shuffle or repeat: what is shown (what was asked for while `pending`), and what the player last
// said. -1: the player doesn't offer it.
typedef struct {
    int8_t shown, reported;
    bool pending;
    uint32_t tick;  // when it was asked for
} ui_media_mode_t;

typedef struct {
    settings_t set;
    uint32_t caps;
    bool online;       // the companion is connected (refreshed every second)
    bool ever_online;  // since boot: decides between "start the app" and "reconnecting"

    ui_stats_t stats;
    bool have_stats;  // false until the first stats message, and again once the PC goes away
    // The last UI_CHART_POINTS samples of CPU, RAM, GPU load (0-100, 255 = none), oldest first.
    uint8_t hist[3][UI_CHART_POINTS];
    // Network down / up (kb/s) for the same samples, oldest first; < 0 = none.
    float net_hist[2][UI_CHART_POINTS];
    bool stats_ever;      // at least one stats message since boot (g_ui.stats keeps the last one)
    uint32_t stats_tick;  // tick of the last stats message: "last seen 4 min ago"

    struct {
        bool has_track, playing;
        char title[UI_TITLE_LEN], artist[UI_TITLE_LEN];
        int pos_s, dur_s;
        bool has_accent;
        uint32_t accent;
        bool can_seek, can_volume;
        int volume;           // 0-100, -1 = unknown
        // A seek / volume change asked for here and not yet seen in a `media` message: the
        // board shows what was asked for (marked pending) until the companion agrees or
        // UI_SEEK_PENDING_MS / UI_VOL_PENDING_MS pass, then takes the companion's word.
        bool seek_pending, vol_pending;
        int vol_target;
        uint32_t seek_tick, vol_tick;
        // What the companion last said, to fall back on if a request never shows up.
        int reported_pos, reported_vol;
        uint32_t reported_tick;
        ui_media_mode_t shuffle, repeat;  // 0 / 1, UI_REPEAT_*; -1 not offered
    } media;
    // Synced lyrics of the current track. `active`: a non-empty line has come for this track, so
    // the Music page makes room for them; it stays set through instrumental gaps.
    struct {
        bool active;
        char line[UI_LYRIC_LEN], next[UI_LYRIC_LEN];
    } lyrics;
    // The last `action_result` (UI_EV_RESULT), as the companion sent it. Pages don't match it:
    // they read what it settled in the action ledger (ui_actions_answer) or the tap ledger.
    ui_action_result_t result;

    ui_weather_t weather;
    ui_shortcut_t shortcuts[UI_MAX_SHORTCUTS];
    int n_shortcuts;
    ui_countdown_t countdowns[UI_MAX_COUNTDOWNS];
    int n_countdowns;
    ui_site_t sites[UI_MAX_SITES];
    int n_sites;
    ui_github_t github;
    uint32_t github_tick;  // tick when g_ui.github arrived: its ages advance from there
    ui_light_t lights[UI_MAX_LIGHTS];
    int n_lights;
    ui_light_entry_t light_entries[UI_MAX_LIGHT_ENTRIES];
    int n_light_entries;
    bool has_light_entries;  // the last `lights` had `all`, even an empty one: show Edit
    // Taps on a light that the companion has not confirmed yet are in the tap ledger (ui_taps.h).
    ui_transit_t transit;
    uint32_t transit_tick;  // tick when g_ui.transit arrived (never 0); 0: none since the computer connected
    ui_claude_t claude;
    uint32_t claude_tick;  // tick when g_ui.claude arrived: ages advance from there
    ui_internet_t internet;
    uint32_t internet_tick;  // tick when g_ui.internet arrived (never 0); 0: none since the computer connected
    uint8_t mic;             // UI_MIC_*
    // The computer's monitor is off. Kept while the computer is away: one that went to sleep after
    // turning its monitor off must not light the board by disconnecting.
    bool pc_display_off;
    struct {
        bool present;   // the board has a battery (board_power_get); false on the 7 inch
        int pct;        // 0-100
        bool charging;
    } power;
    // Something full-screen is up: no Standby (nor screen-off) on idle. One UI_HOLD_* bit per
    // owner, each setting and clearing only its own (set-up can close over the self-test).
    uint8_t hold_ambient;
    // Do not disturb and focus sessions are the screen state's (ui_screen.h), held by ui.c.
} ui_model_t;

extern ui_model_t g_ui;


// ---- events sent to every page ------------------------------------------------------------
enum {
    UI_EV_STATS,      // g_ui.stats / hist changed
    UI_EV_MEDIA,      // g_ui.media changed (track, play state, position)
    UI_EV_ART,        // the album art changed (g_art)
    UI_EV_ACCENT,     // the music accent colour moved (ui_music_accent()); may come every frame of a fade
    UI_EV_WEATHER,
    UI_EV_SHORTCUTS,
    UI_EV_AGENDA,     // countdowns or sites
    UI_EV_GITHUB,
    UI_EV_LIGHTS,
    UI_EV_TRANSIT,
    UI_EV_CLAUDE,     // g_ui.claude changed
    UI_EV_RESULT,     // the companion answered an action (ui_actions_answer(), ui_taps_refusals())
    UI_EV_SHOPPING,
    UI_EV_LAYOUT,     // capabilities or settings changed: show / hide parts
    UI_EV_TICK,       // once a second (clock, media position)
    UI_EV_ONLINE,     // g_ui.online flipped
    UI_EV_POWER,      // g_ui.power changed (only on boards with a battery)
    UI_EV_SHOW,       // this page was just opened (only sent to that page)
    UI_EV_HIDE,       // this page was just left (only sent to that page)
    UI_EV_DESTROY,    // about to delete every object: stop timers, forget pointers
    UI_EV_DND,        // do not disturb started or ended (ui_dnd_active())
    UI_EV_FOCUS,      // a focus session started, ended or was stopped (ui_focus_active())
    UI_EV_INTERNET,   // g_ui.internet changed
    UI_EV_DISPLAY,    // g_ui.pc_display_off changed (ui.c's screen timer acts on it)
};

// ---- what the computer sends ----------------------------------------------------------------
// One per ui_set_*() below. The order is the order the pages hear about it when the computer
// goes away (ui_model_forget_pc).
enum {
    UI_PC_STATS,
    UI_PC_MEDIA,
    UI_PC_LYRICS,      // shares UI_EV_MEDIA with the track it belongs to
    UI_PC_SHORTCUTS,   // kept while the computer is away
    UI_PC_RESULT,      // kept: the last answer to an action
    UI_PC_TRANSIT,
    UI_PC_GITHUB,
    UI_PC_CLAUDE,
    UI_PC_LIGHTS,
    UI_PC_COUNTDOWNS,
    UI_PC_SITES,
    UI_PC_MIC,         // shares UI_EV_SHORTCUTS with the keys it marks
    UI_PC_INTERNET,
    UI_PC_DISPLAY,     // kept: see g_ui.pc_display_off
    UI_PC_COUNT
};

// The UI_EV_* that tells the pages this kind of data changed.
int ui_pc_event(int kind);
// The computer went away: clears what it sent, so nothing stale is shown. Returns a bit per
// UI_PC_* it cleared; the caller tells the pages (ui_pc_event). Shortcuts and the last action
// result are kept, and so are whether its monitor is on and the last stats (have_stats goes false: "last seen 4 min ago").
uint32_t ui_model_forget_pc(void);
// The countdown to show as "up next": the fewest days left; one whose days are unknown
// (days < 0) only when no other is known. NULL when there are none.
const ui_countdown_t *ui_countdown_next(void);

// How full the disk is, 0-100; -1 when its size or what is used is unknown.
float ui_disk_pct(const ui_stats_t *s);

// Music: a seek / volume change asked for on the board. Clamps the value and marks it pending;
// false when the player can't do it (nothing changes, nothing should be sent).
#define UI_SEEK_PENDING_MS 4000
#define UI_VOL_PENDING_MS  3000
bool ui_model_seek(int *seconds);
bool ui_model_volume(int *pct);
// Shuffle: the other way. Repeat: off, all, one, off... Returns what to ask the player for
// (0 / 1, UI_REPEAT_*), shown at once and marked pending; -1 when it doesn't offer it.
#define UI_MODE_PENDING_MS 3000
int ui_model_shuffle(void);
int ui_model_repeat(void);
const char *ui_repeat_word(int repeat);  // "off", "all", "one", as in `repeat:<word>`
// Once a second (`second` false when called outside the 1 s timer: no second is added). Advances
// the position of a playing track, and drops a seek, volume, shuffle or repeat change the computer
// never confirmed. True when it dropped one (the pages need UI_EV_MEDIA). Keeps the messages' ages from
// coming round with the clock (ui_age.h).
bool ui_model_tick(bool second);

// ---- the seam to whoever shows the model ---------------------------------------------------
// Implemented by ui.c on the board and in the simulator, and by the host tests.
uint32_t ui_model_now(void);       // a millisecond tick that wraps (lv_tick_get)
void ui_model_stored(int kind);    // a ui_set_*() for UI_PC_<kind> finished: tell the pages
