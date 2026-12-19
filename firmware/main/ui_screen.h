// The screen state: when the board is quiet (do not disturb, a focus session), when it is
// asleep (dark), when Standby opens, and how bright it is lit.
//
// Pure: no LVGL, no clock, no settings or session globals. The caller (ui.c) reads the
// model's millisecond clock, the settings, the computer and what is on screen, passes them in,
// and applies what comes back (LVGL objects, the render pause, the backlight, Standby,
// sounds). What has to be remembered between calls is in ui_screen_t, which the caller holds.
// Built by firmware/tests (test_screen.c).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define UI_SCREEN_SLEEP_AFTER_MS (5 * 60 * 1000)  // "Sleep with PC": this long after the computer went away
#define UI_SCREEN_WAKE_HOLD_MS   (60 * 1000)      // a touch (or a Claude alert) keeps the screen on this long
#define UI_SCREEN_TOUCH_SLACK_MS 100              // two readings of one touch's time may differ by this
#define UI_FOCUS_MAX_MIN         180              // a focus session is 1 to this many minutes

// Do not disturb, as Settings sets it (SET_DND, SET_DND_NIGHT).
enum { UI_DND_OFF, UI_DND_ON, UI_DND_NIGHT };

typedef struct {
    bool asleep;             // the screen is dark (the next touch only wakes it)
    uint32_t offline_since;  // when the computer was last seen
    uint32_t touched_at;     // when the last touch was
    bool pc_dark;            // the screen followed the computer's monitor off (its coming on wakes it)
    bool idle_long;          // ...and that was over UI_AGE_MAX_MS ago (the idle time may have come round)
    bool dnd;                // do not disturb is in effect now
    int8_t dnd_override;     // night schedule only: -1 none, 0 / 1 forced off / on until the night starts or ends
    bool night_was;          // the night hours, as last seen (their start or end drops the override)
    bool focus_on;           // a focus session is running: do not disturb until it ends
    uint32_t focus_end;      // when it ends
} ui_screen_t;

// Awake, no override, no focus session, quiet off.
void ui_screen_init(ui_screen_t *s);
// The sleep clock starts: the computer counts as seen now, so "Sleep with PC" waits its full time.
void ui_screen_start(ui_screen_t *s, uint32_t now);

// ---- do not disturb -------------------------------------------------------------------------
// Whether it should be on now (a focus session is quiet whatever the mode). Changes nothing.
bool ui_screen_dnd_compute(const ui_screen_t *s, int mode, bool night);
// Every second and after a change: the night hours starting or ending drop the override, then
// s->dnd follows the rules. True when it flipped (the pages are told).
bool ui_screen_dnd_update(ui_screen_t *s, int mode, bool night);
// Home's moon button. Under the night schedule it flips this night only (the override) and
// returns UI_DND_NIGHT. Otherwise it returns the mode to switch to: Off when quiet
// now, else On.
int ui_screen_dnd_toggle(ui_screen_t *s, int mode);
// Settings picked a mode: the override of the night schedule goes.
void ui_screen_dnd_mode_set(ui_screen_t *s);

// The override as one number to save, so it outlives a restart: which way, and `until` (when the
// night next starts or ends, in seconds since 1970). 0: no override, or no known end.
int64_t ui_screen_dnd_hold(const ui_screen_t *s, int64_t until);
// Puts a saved one back, once the clock is set, unless its time has passed.
void ui_screen_dnd_restore(ui_screen_t *s, int64_t hold, int64_t now, bool night);

// ---- focus sessions -------------------------------------------------------------------------
// Starts one of `minutes` (clamped to 1-UI_FOCUS_MAX_MIN) from now.
void ui_screen_focus_start(ui_screen_t *s, uint32_t now, int minutes);
// Ends it (stopped, or finished). Call ui_screen_dnd_update after.
void ui_screen_focus_end(ui_screen_t *s);
// Seconds left, rounded up; 0 once it is due; -1 when none runs. The clock may wrap.
int ui_screen_focus_left_s(const ui_screen_t *s, uint32_t now);
// Every second: a running session reached its end (the caller ends it, then celebrates).
bool ui_screen_focus_due(const ui_screen_t *s, uint32_t now);
// A session that ran to its end gets a toast, confetti and the chime, but not over Standby
// (the night face above all), where it just ends quietly.
bool ui_screen_focus_celebrates(bool standby_shown);

// ---- sleep and Standby, four times a second ---------------------------------------------------
typedef struct {
    uint32_t now;           // the model's millisecond clock
    bool online;            // the computer is signed in
    uint32_t idle_ms;       // since the last touch (or a wake request)
    bool night;             // the night hours
    // Settings.
    bool sleep_with_pc;     // SET_SLEEP_WITH_PC
    bool pc_display_off;    // the computer said its monitor is off (it can tell: CAP_DISPLAY)
    bool off_at_night;      // SET_NIGHT_OFF
    bool standby_on;        // SET_AMBIENT
    uint32_t idle_off_min;  // SETN_IDLE_OFF_MIN; 0 never
    uint32_t standby_min;   // SETN_STANDBY_MIN
    // What is up.
    bool held;              // something full-screen holds Standby and idle-off away (ui_layers_holds_standby)
    bool updating;          // the firmware update screen is shown
    bool asking;            // the "Allow?" question keeps the screen lit (oc_dialog_keeps_screen_lit)
    bool standby_shown;     // Standby is open
} ui_screen_in_t;

typedef struct {
    bool asleep;        // the screen should be dark
    bool changed;       // it just fell asleep or woke (asleep differs from the last call)
    bool open_standby;  // open Standby now
    bool wake;          // the computer's monitor came on: the caller counts it as a touch (idle from now)
} ui_screen_decision_t;

// Decides and remembers whether the screen is asleep: dark with the computer gone a while or its
// monitor off (both "Sleep with the computer"; the monitor coming back on wakes it),
// at night with "Off at night", or idle past "Screen off"; but awake for a minute after a
// touch, during an update and while the "Allow?" question is up. Standby opens after its idle
// minutes unless the screen is going dark anyway or something full-screen is up.
ui_screen_decision_t ui_screen_sleep(ui_screen_t *s, const ui_screen_in_t *in);

// ---- backlight and alerts ---------------------------------------------------------------------
// The level the screen should be lit at (dimming boards): 0 asleep, a brightness slider being
// dragged (`preview` >= 0), else the day or night brightness.
int ui_screen_backlight(const ui_screen_t *s, int preview, bool night, int day_pct, int night_pct);
// May an alert (a Claude question) light a dark screen? Not under do not disturb, and not in
// the hours the user asked for it to be off.
bool ui_screen_alert_wakes(const ui_screen_t *s, bool off_at_night, bool night);
