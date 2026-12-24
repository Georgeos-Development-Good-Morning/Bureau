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
// An entry belongs to a light by its id, never by its place in g_ui.lights: it is asked and read by id,
// survives a reordered or shortened list and is dropped only when its light is gone. Only the masks
// returned are by place (the light's place now): they say which cards to paint again. A card or chip acts
// on the light it showed when the finger went down (ui_taps_hold), not on whoever has that place when the
// finger lifts.
//
// Hiding and showing (Edit on the Lights page) is a second, smaller ledger keyed by the entry's
// id: ui_set_light_entries() settles it, the same refusals and timeout.
//
// Wiring: ui_set_lights() settles, ui_action_result() refuses, ui_model_forget_pc() clears;
// whoever owns a timer calls ui_taps_tick() a few times a second while ui_taps_busy().
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_types.h"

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

// The entry of light `id` (state TAP_NONE when nothing is asked of it, or there is no such light). Never NULL.
const ui_tap_t *ui_tap(const char *id);
bool ui_taps_pending(const char *id);
// The on/off state a pending tap asked for: 0 / 1, -1 when it asked for no state (or nothing is pending).
int ui_taps_want(const char *id);
uint8_t ui_taps_pending_mask(void);  // a bit per light
bool ui_taps_busy(void);             // any entry still has a clock running

// A tap on light `id`. Returns the action to send to the companion
// (hub_session_send_action("light", ...)), valid until the next call, or NULL when the tap is
// ignored: no such light, the same toggle / on / off is already pending (a second tap would
// send another toggle and undo the first), or the scene was just run (it still reads "Sent").
const char *ui_taps_tap(const char *id, int verb, int on, int32_t arg);

// A `lights` message came: settles every pending entry the new state answers; entries whose
// light is gone are dropped. Returns a bit per light whose entry changed.
uint8_t ui_taps_settle(void);
// An `action_result` came: a refused colour, white or scene fails its entry, and so does any refused
// request on a group (its reason is "1 of 2 failed"). A refused hide / show fails its slot too, and
// counts in ui_taps_refusals(), but the returned bits are lights only: they never carry slot bits.
uint8_t ui_taps_refuse(const ui_action_result_t *res);
// Counts the refusals that changed an entry (ui_taps_refuse): a page that wants to redraw only
// for those remembers the last value it saw, instead of redrawing for every action_result.
uint32_t ui_taps_refusals(void);
// Time: pending entries time out, outcomes expire. Returns a bit per light that changed.
uint8_t ui_taps_tick(void);
// The finger went down on what shows light `id` (NULL: none). ui_taps_held() is that light when the finger
// lifts; NULL when it is gone from the list since, the computer left meanwhile, or nothing was held.
void ui_taps_hold(const char *id);
const ui_light_t *ui_taps_held(void);
// The computer went away: nothing is pending any more.
void ui_taps_clear(void);

// ---- hide / show of an entry (Edit on the Lights page) ----------------------------------------
// Requests are keyed by the entry's id, never by its place in g_ui.light_entries: a page built from
// an older `all` can only ask about an entry that is there now, and a reordered, extended or
// shortened `all` settles or keeps the right request. At most UI_VIS_SLOTS are in flight; each lives
// until a later entries list shows the asked `hidden` (settled), the companion refuses it, or it
// times out. An entry that disappears from `all` (or an `all` that stops coming) clears its request.
#define UI_VIS_SLOTS 4

typedef struct {
    char id[24];        // the entry it was asked of
    uint8_t state;      // TAP_NONE (free), TAP_PENDING or TAP_FAILED
    bool want_hidden;   // what it asked for
    bool refused;       // failed because the companion said so (action_result), not a timeout
    uint32_t at;        // ui_model_now() when it entered that state
} ui_vis_tap_t;

// The request for entry `id`: state TAP_NONE when there is none. Never NULL.
const ui_vis_tap_t *ui_vis_tap(const char *id);
bool ui_vis_pending(const char *id);
// The companion's reason for the last refused hide / show ("board full"); "" when it gave none.
const char *ui_vis_reason(void);

// Hide (hidden = true) or show the entry `id`. Returns the action ("desk:hide") for
// hub_session_send_action("light", ...), valid until the next call, or NULL:
//
//   id is not in g_ui.light_entries            nothing to ask
//   the entry already is as asked              nothing to ask (unless a request for the other state is pending)
//   the same request is already pending        a double tap is one request
//   all UI_VIS_SLOTS are in use (other ids)    the page may show "Try again in a moment"
const char *ui_taps_set_hidden(const char *id, bool hidden);
// A later entries list came (ui_set_light_entries calls this): settles requests the list answers and
// clears those whose entry is gone. Returns a bit per slot that changed (0 = nothing).
uint8_t ui_taps_settle_visibility(void);
// Time: a pending request fails after TAP_PENDING_MS ("No response": the model still holds what the
// companion said) and the failure clears after TAP_FAILED_MS. Returns a bit per slot that changed.
// ui_taps_busy() is true while any slot has a clock running: whoever owns the page's timer must call
// this (as well as ui_taps_tick()) a few times a second until it is false (stage B2 wires it).
// A refused hide / show (`action_result` "<id>:hide|show", ok:false, e.g. "board full") is taken by
// ui_taps_refuse().
uint8_t ui_taps_tick_visibility(void);
