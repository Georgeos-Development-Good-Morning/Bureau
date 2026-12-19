// A value asked for on the board and not yet confirmed by the computer: the seek position, the
// volume, shuffle and repeat of the Music page. No LVGL, no model (host-tested:
// firmware/tests/test_pending.c).
//
// One ask: the board shows what it asked for, marked pending, until the player reports a value
// near it (a message already on its way still has the old one), stops offering the control, or the
// wait is over; then it shows what the player said. A refusal names the ask it answers by the value
// in its id ("volume:40"): an older ask refused after a newer one leaves the newer one alone.
#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    int shown;      // what to show: what was asked while pending, else the player's last word
    int reported;   // the player's last word; -1: none (not offered, or unknown)
    int asked;      // what the pending ask wants; the value of the id its refusal carries
    bool pending;
    uint32_t tick;  // when it was asked
} ui_pending_t;

// Ask for `value`: shown at once, pending.
void ui_pending_ask(ui_pending_t *p, int value, uint32_t now);
// The player's word (`reported`, -1 when it gives none). `offered`: it still offers the control.
// The ask stays while the word is not within `tolerance` of `near` (what the player should be at
// now: normally p->asked, for a seek the position that moves on), the control is offered, and
// `timeout_ms` has not passed. Otherwise it ends and the word is shown. True while still waiting.
bool ui_pending_report(ui_pending_t *p, int reported, int near, bool offered, int tolerance, uint32_t timeout_ms,
                       uint32_t now);
// The player refused the ask for `value`: ends it (back to the last word) only when that is the
// ask pending. True when it did.
bool ui_pending_refused(ui_pending_t *p, int value);
// The wait is over without an answer: back to the last word. True when it ended one.
bool ui_pending_expired(ui_pending_t *p, uint32_t now, uint32_t timeout_ms);
// The control went away: no ask, nothing shown (-1).
void ui_pending_clear(ui_pending_t *p);
