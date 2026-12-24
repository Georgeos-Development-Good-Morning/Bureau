// What needs the user's attention, and when: the rules for AI agent sessions and for the
// dots and status line Home and the dock show.
//
// No LVGL in here: it reads g_ui and the model's clock (ui_model_now), so the host tests can
// drive it (firmware/tests/test_agents.c). ui.c keeps what shows it: the toast, the chime, the
// wake-up and the overlays.
#pragma once

#include <stdbool.h>

#include "ui_model.h"

// A state someone has to answer before an agent can go on: a permission prompt or a question.
static inline bool ui_claude_blocked(int state)
{
    return state == UI_CLAUDE_PERMISSION || state == UI_CLAUDE_QUESTION;
}

// A session that finished its turn shows on Home ("Your turn") only for this long: an open
// Claude Code or omp window can wait for hours, and the Agents page lists it all the while.
#define UI_CLAUDE_INPUT_FRESH_S (15 * 60)

// Seconds since the `claude` message arrived (the model's clock).
int ui_claude_since_msg(void);
// Seconds since a Claude session entered its state, or the usage reading's age, advanced
// locally since the message arrived; -1 when unknown.
int ui_claude_age(int age_s);
// The first session waiting on the user's answer (a permission prompt or a question); -1 when
// none. `with_input` also counts a session that finished its turn and has waited for a reply
// less than UI_CLAUDE_INPUT_FRESH_S (an idle window stays on the Agents page, not on Home).
int ui_claude_waiting(bool with_input);
// The name Home and Standby give session i: its project, else its agent ("omp"), else "An agent".
const char *ui_claude_name(int i);
// "bureau needs approval · Bash" / "bureau has a question" for session i; `detail` adds the
// tool name of a permission prompt.
void ui_claude_alert_text(char *buf, int n, int i, bool detail);

// Who a session is: its id, else its project. Every part that remembers a session (who was blocked
// before, the one "Needs you" shows) uses this and no other. At most UI_CLAUDE_KEY_LEN bytes with the NUL.
#define UI_CLAUDE_KEY_LEN 32
const char *ui_claude_key(const ui_claude_session_t *s);

// Call once for every `claude` message (after it is stored). `session` is hub_session_number():
// who was blocked is forgotten only when it changes (a gap in one session, where the board dropped
// the agents, does not make an agent that was already waiting new). Returns the first session that is
// blocked now and was not in the previous message, or -1: the chime, the pop-up and the
// wake-up come once when a session starts waiting, not with every message.
int ui_agents_observe(uint32_t session);

// Something in an app the user should see from anywhere: a watched website down (Agenda), a
// failing CI run (GitHub), a metro disruption (Transit), an agent blocked. Shown as a dot on
// the app's dock button / "All apps" icon and in Home's status line.
bool ui_attention(int tab);
// The most important of those as one short line ("Portfolio is down"), and its page; NULL
// when all is well.
const char *ui_attention_text(int *tab);

// What an app would say if you opened it, in a few words for "All apps" ("7 to buy", "3 on",
// "CI failing"); "" when it has nothing to say or the computer it needs is away. Each app's own
// view words its line (ui_github_line, ui_transit_line, ui_cv_line, ...): this only picks it.
// `to_buy`: shopping_left(). True when the line is a problem (its dot's colour).
bool ui_app_line(int tab, int to_buy, char *buf, int n);

// Implemented by ui_nav.c on the board and in the simulator, and by the host tests: shown (its
// switch is on, the computer announced what it needs).
bool ui_tab_available(int tab);
