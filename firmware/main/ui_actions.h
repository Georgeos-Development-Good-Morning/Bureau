// The action ledger: every action the board sent, except taps on lights, until the companion
// answers it or the wait is over.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_actions.c), timed by
// ui_model_now(). A page sends through ui_actions_send(), never hub_session_send_action() (a
// light excepted: the tap ledger hands the page the action to send):
// the ledger sends the `action` and opens an entry (kind, id, when). The entry is settled by
// an `action_result` with the same kind and id (done or refused), times out on its own, and
// its outcome stays readable for a moment before the slot is free again. Pages only read it:
// ui_actions_find() to draw an entry (a shortcut key's chip, an agent's "Show"), and
// ui_actions_answer() while UI_EV_RESULT is being sent to react once to an answer (a toast).
//
// Each kind has its own rules (wait, how long each outcome is kept, what a new send replaces,
// whether it goes out with the computer away), in one table in ui_actions.c.
//
// Taps on lights have their own ledger beside this one (ui_taps.h): they are settled by a
// `lights` message and have rules no other kind needs. A seek or volume change is sent through
// here like any media action, but whether the position or volume shows as pending is the
// model's (ui_model_seek / ui_model_volume): the companion's `media` message settles that.
//
// Wiring: ui_action_result() calls ui_actions_settle(). The ledger ages itself on every call, so
// no timer is needed for it to be right; a page that draws an entry redraws while
// ui_actions_busy() for its kind (the Shortcuts page's timer, the Agents page's 1 s tick).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_types.h"

// The life of an entry. ACT_UNSENT: asked for with the computer away, by a kind that is never
// sent then (the tap is recorded so the page can say "Not sent").
enum { ACT_NONE, ACT_PENDING, ACT_DONE, ACT_REFUSED, ACT_TIMED_OUT, ACT_UNSENT };

#define UI_ACT_SLOTS 16  // entries in flight at once; a send when all are taken drops the oldest

typedef struct {
    int kind;                       // UI_ACT_* (never UI_ACT_LIGHT)
    char id[UI_ACT_ID_LEN];         // as sent ("vscode", "seek:73", "show:3f2a91c0")
    uint8_t state;                  // ACT_*
    uint32_t sent;                  // ui_model_now() when it was sent (or found it couldn't be)
    uint32_t at;                    // ui_model_now() when it entered `state`
    char reason[UI_ACT_ERROR_LEN];  // ACT_REFUSED: the companion's reason; may be ""
} ui_act_t;

// Sends the action `kind` ("shortcut", "media", "agent", "github" on the wire) named `id`, and
// records it. Returns its entry, valid until the next call into the ledger: ACT_PENDING, or
// ACT_UNSENT when the kind is not sent with the computer away (g_ui.online false). NULL, and
// nothing sent, for UI_ACT_LIGHT (the tap ledger's), an unknown kind or an empty id.
const ui_act_t *ui_actions_send(int kind, const char *id);

// The newest entry of `kind` named `id`; state ACT_NONE when there is none. Never NULL.
const ui_act_t *ui_actions_find(int kind, const char *id);
// Any entry of `kind` still readable (pending, or an outcome not yet expired).
bool ui_actions_busy(int kind);

// An `action_result` came: settles the newest pending entry with its kind and id (done when ok,
// refused with its reason when not). Returns that entry, or NULL when it answers nothing
// pending here (a light, an action already settled or timed out, one never sent). Called by
// ui_action_result(); the same entry is ui_actions_answer() until the next action_result.
const ui_act_t *ui_actions_settle(const ui_action_result_t *r);
// What the last action_result settled (as ui_actions_settle returned it), NULL if nothing.
// For the pages while UI_EV_RESULT is sent.
const ui_act_t *ui_actions_answer(void);

// Forgets every entry (the host tests between cases).
void ui_actions_clear(void);
