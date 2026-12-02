// The tap ledger: what was asked of a light on the board and has not come back yet.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_model.c), timed by
// ui_model_now(). A tap on Home's chip or on the Lights page opens an entry; the entry is
// settled when a `lights` message shows the light the way the tap asked for it, refused when
// an `action_result` says the light didn't take it, and times out on its own. Until then the
// light is "pending": the model still holds what the companion reported, and the pages draw
// the pending look on top of it. The pages only call this and draw; none of them keeps the
// state, so a tap made on Home reads the same on the Lights page.
//
// Wiring: ui_set_lights() settles, ui_action_result() refuses, ui_model_forget_pc() clears;
// whoever owns a timer calls ui_taps_tick() a few times a second while ui_taps_busy().
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui.h"

// What was asked. TAP_SET is "on" / "off" (the `on` argument), TAP_TOGGLE flips, TAP_RUN and
// TAP_SCENE start a scene (nothing reports back: they only ever read "sent").
enum { TAP_TOGGLE, TAP_BRI, TAP_RUN, TAP_SET, TAP_RGB, TAP_CT, TAP_SCENE };
// The life of an entry: pending until confirmed, then a short outcome, then nothing.
enum { TAP_NONE, TAP_PENDING, TAP_SENT, TAP_FAILED };

#define TAP_PENDING_MS 5000  // no confirmation by then: "No response"
#define TAP_FAILED_MS  6000  // how long "No response" / "Failed" stays up
#define TAP_SENT_MS    2500  // how long "Sent" stays up (nothing could confirm it)
#define TAP_RGB_TOL    8     // per channel: Govee may round the colour it was asked for
#define TAP_CT_TOL     100   // kelvin

typedef struct {
    char id[24];                // the light it was asked of (the list may change under it)
    uint8_t state;              // TAP_NONE .. TAP_FAILED
    uint32_t at;                // ui_model_now() when it entered that state
    int verb;                   // TAP_TOGGLE ..
    int on;                     // asked-for state 0 / 1, or -1 when it can't be told (any answer will do)
    int32_t arg;                // TAP_BRI: level; TAP_RGB: 0xRRGGBB; TAP_CT: kelvin; TAP_SCENE: index in the light's scenes
    char sent[UI_ACT_ID_LEN];   // the action as sent ("desk:rgb:FF7A00"), to match its action_result
    char label[24];             // TAP_SCENE: the scene's name
    bool refused;               // failed because the companion said so (action_result), not a timeout
    char reason[UI_ACT_ERROR_LEN];
} ui_tap_t;

// Is `a` within TAP_RGB_TOL of `b` on every channel?
bool ui_taps_rgb_near(int32_t a, int32_t b);

// Light i's entry (state TAP_NONE when nothing is asked of it). Never NULL for 0 <= i < UI_MAX_LIGHTS.
const ui_tap_t *ui_tap(int i);
bool ui_taps_pending(int i);
// The on/off state a pending tap asked for: 0 / 1, -1 when it asked for no state (or nothing is pending).
int ui_taps_want(int i);
uint8_t ui_taps_pending_mask(void);  // a bit per light
bool ui_taps_busy(void);             // any entry still has a clock running

// A tap on light i (g_ui.lights[i]). Returns the action to send to the companion
// (hub_session_send_action("light", ...)), valid until the next call, or NULL when the tap is
// ignored: no such light, or the same toggle / on / off is already pending (a second tap would
// send another toggle and undo the first).
const char *ui_taps_tap(int i, int verb, int on, int32_t arg);

// A `lights` message came: settles every pending entry the new state answers; entries whose
// light is gone are dropped. Returns a bit per light whose entry changed.
uint8_t ui_taps_settle(void);
// An `action_result` came: a refused colour, white or scene fails its entry. Returns the bits.
uint8_t ui_taps_refuse(const ui_action_result_t *res);
// Counts the refusals that changed an entry (ui_taps_refuse): a page that wants to redraw only
// for those remembers the last value it saw, instead of redrawing for every action_result.
uint32_t ui_taps_refusals(void);
// Time: pending entries time out, outcomes expire. Returns a bit per light that changed.
uint8_t ui_taps_tick(void);
// The computer went away: nothing is pending any more.
void ui_taps_clear(void);
