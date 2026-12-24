// The light view: how a light reads on the board, and what a tap on it asks.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_light_view.c). Given a light
// from the model and its entry in the tap ledger (ui_taps.h), it answers with words and
// choices: the line under the light's name and its tone, which control it gets, whether it
// offers colours and scenes, and what a tap on it asks for. The Lights page's cards and its
// Edit sheet, and Home's light chips, only paint the answer (the tones become theme colours
// there), so the same light reads the same everywhere.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_taps.h"
#include "ui_types.h"

// The tone of a caption. The page turns it into a colour for its card (a lit card may soften it).
enum {
    UI_LIGHT_TONE_PLAIN,    // secondary text: "Off", "Sent"
    UI_LIGHT_TONE_HI,       // the light is on: "On · 80 %", "1 of 2 on"
    UI_LIGHT_TONE_PENDING,  // asked and not confirmed: "Turning on…"
    UI_LIGHT_TONE_FAILED,   // "No response", "Failed · …"
    UI_LIGHT_TONE_STALE,    // "Searching…", "Not responding", "1 not responding"
    UI_LIGHT_TONE_UNKNOWN,  // "Unverifiable": its state can't be known
};

// The control at the bottom of a light's card.
enum {
    UI_LIGHT_CTRL_NONE,    // away (searching / not responding): a hint saying what to do instead
    UI_LIGHT_CTRL_BAR,     // a brightness bar
    UI_LIGHT_CTRL_POWER,   // a power button (power_text)
    UI_LIGHT_CTRL_ON_OFF,  // state unknown, takes on / off: two buttons, On and Off
};

typedef struct {
    bool lit;          // the companion says it is on (never a scene)
    bool unknown;      // its state can't be known (on == -1; never a scene)
    bool away;         // unknown because the companion is looking for it or can't reach it
    bool mark;         // not responding: a warning dot on its bulb or chip
    bool pending;      // a tap on it is waiting for the companion
    char caption[64];  // the line under its name
    uint8_t tone;      // UI_LIGHT_TONE_*
    const char *hint;  // away: what to do about it; else NULL
    uint8_t control;   // UI_LIGHT_CTRL_*
    const char *power_text;  // UI_LIGHT_CTRL_POWER: "Turn on", "Turn off" or "Switch"
    int8_t asked;      // UI_LIGHT_CTRL_ON_OFF: the button just asked for (0 Off, 1 On), -1 none
    bool looks;        // offers colours or scenes now: the colour button
    bool look_pending; // a colour or white asked of it is pending
    int level;         // UI_LIGHT_CTRL_BAR: the level the bar shows (the asked one while pending), >= 1
    bool level_lit;    // the bar is drawn lit (the light is on, or a level is pending)
} ui_light_view_t;

// How light `l` reads with its tap ledger entry `t` (ui_tap(i)); `online`: the computer is signed in.
void ui_light_view(const ui_light_t *l, const ui_tap_t *t, bool online, ui_light_view_t *v);

// Has colours or scenes to offer, and can be asked now (the colour button and its sheet).
bool ui_light_has_looks(const ui_light_t *l, bool online);
// The scenes it offers: a group offers none (they belong to one lamp).
int ui_light_scene_count(const ui_light_t *l);

// What a tap on a light's card, power button or Home chip does.
enum {
    UI_LIGHT_TAP_ASK,      // ask the tap ledger for verb / on
    UI_LIGHT_TAP_EXPLAIN,  // away: send nothing, say why (ui_light_explain)
    UI_LIGHT_TAP_CHOOSE,   // state unknown with On / Off: a tap would be a guess, the buttons decide
};
typedef struct {
    uint8_t what;  // UI_LIGHT_TAP_*
    int verb;      // UI_LIGHT_TAP_ASK: TAP_TOGGLE or TAP_SET
    int on;        // with it: 0 / 1, or -1 when its state can't be known
} ui_light_tap_t;
ui_light_tap_t ui_light_tap(const ui_light_t *l);
// A group is never toggled: a toggle asked of one becomes "off" when every member that answers
// is on, else "on". Anything else is left as it is.
void ui_light_group_rule(const ui_light_t *l, int *verb, int *on);
// "All off": what to ask of this light (*verb, with on = 0), or false to leave it alone (a scene,
// a light already off, one being asked something). `pending`: its tap is pending.
bool ui_light_all_off(const ui_light_t *l, bool pending, int *verb);
// Why a tap on an away light sends nothing ("Still looking for Desk"); false when it isn't away.
// *searching: it is being looked for (stale), not unreachable (a warning).
bool ui_light_explain(const ui_light_t *l, char *buf, int n, bool *searching);

// The one count of lights (the Lights page header, Home's tile and "All apps" read it, through
// ui_summary.h): lights and scenes shown, how many are on, how many can say (a state is known;
// an Apple Home switch never says), how many aren't responding; and its text ("2 of 3 on · 1 not responding").
typedef struct {
    int lights, scenes, on, known, lost;
} ui_lights_tally_t;
ui_lights_tally_t ui_lights_tally(const ui_light_t *ls, int n);
void ui_lights_tally_text(const ui_lights_tally_t *t, char *buf, int n);

// One row of the Edit sheet: an entry with its hide / show request `v` (ui_vis_tap) and the
// companion's reason for the last refusal (ui_vis_reason).
typedef struct {
    bool shown;        // shown on the board once its request (if any) is answered
    bool pending;
    char detail[48];   // "Showing…", "Hiding…", "No response", the reason; "" otherwise
    uint8_t tone;      // UI_LIGHT_TONE_PLAIN, _PENDING or _FAILED
} ui_light_entry_view_t;
void ui_light_entry_view(const ui_light_entry_t *e, const ui_vis_tap_t *v, const char *reason,
                         ui_light_entry_view_t *out);
// Just `shown` (counting how many would be shown, before a switch may show one more).
bool ui_light_entry_shown(const ui_light_entry_t *e, const ui_vis_tap_t *v);
