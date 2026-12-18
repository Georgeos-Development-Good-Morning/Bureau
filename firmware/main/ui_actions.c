// The action ledger. See ui_actions.h. No LVGL here: this file is also built by firmware/tests.
#include "ui_actions.h"

#include <stdio.h>
#include <string.h>

#include "hub_session.h"
#include "ui_model.h"

// How long an outcome nothing draws stays readable (a page redrawing in the same second, the tests).
#define KEEP_MS 1000

// What a new send of a kind replaces: nothing (every send is its own entry, each answer is
// reacted to), an entry with the same id (a second tap on a key restarts its wait; the answer to
// the first tap then counts for it), or every entry of the kind (one at a time).
enum { REPLACE_NONE, REPLACE_SAME_ID, REPLACE_KIND };

static const struct {
    const char *name;               // the action's `kind` on the wire
    uint16_t wait_ms;               // an action_result may come until then; later ones are ignored
    uint16_t keep_ms[ACT_UNSENT + 1];  // how long each outcome stays readable, by ACT_* state
    uint8_t replaces;               // REPLACE_*
    bool online_only;               // not sent with the computer away: recorded as ACT_UNSENT
} RULE[] = {
    // A key says "Started" 1.8 s, "Failed · reason" 4.5 s (long enough to read), "Not sent" 2.4 s.
    // Older companions never answer: after 5 s a late answer is ignored (the key already said "Sent").
    [UI_ACT_SHORTCUT] = {"shortcut", 5000, {[ACT_DONE] = 1800, [ACT_REFUSED] = 4500, [ACT_TIMED_OUT] = KEEP_MS,
                                            [ACT_UNSENT] = 2400}, REPLACE_SAME_ID, true},
    // Sent whatever g_ui.online says (the hub drops it if the companion is gone). The wait outlasts the
    // companion's own 10 s limit on an action, so its "timed out" still reaches the player's toast.
    [UI_ACT_MEDIA] = {"media", 12000, {[ACT_DONE] = KEEP_MS, [ACT_REFUSED] = KEEP_MS, [ACT_TIMED_OUT] = KEEP_MS},
                      REPLACE_NONE, false},
    // "Show" on an agent session: one at a time, a new one forgets the one waiting (and its answer).
    [UI_ACT_AGENT] = {"agent", 5000, {[ACT_DONE] = KEEP_MS, [ACT_REFUSED] = KEEP_MS, [ACT_TIMED_OUT] = KEEP_MS,
                                      [ACT_UNSENT] = KEEP_MS}, REPLACE_KIND, true},
    // Opening a pull request: each answer is toasted; past the companion's 10 s limit, nothing comes.
    [UI_ACT_GITHUB] = {"github", 12000, {[ACT_DONE] = KEEP_MS, [ACT_REFUSED] = KEEP_MS, [ACT_TIMED_OUT] = KEEP_MS,
                                         [ACT_UNSENT] = KEEP_MS}, REPLACE_NONE, true},
    // A speed test: the answer says it started (or why not); how it goes is in `internet`.
    // "Started" is kept until the next of those messages (every 5 s) can say so.
    [UI_ACT_INTERNET] = {"internet", 12000, {[ACT_DONE] = 6000, [ACT_REFUSED] = KEEP_MS, [ACT_TIMED_OUT] = KEEP_MS,
                                             [ACT_UNSENT] = KEEP_MS}, REPLACE_KIND, true},
    // UI_ACT_LIGHT: no row (name NULL): the tap ledger's (ui_taps.h).
};
#define N_KINDS (int)(sizeof(RULE) / sizeof(RULE[0]))

static ui_act_t s_slot[UI_ACT_SLOTS];
static ui_act_t s_answer;
static bool s_have_answer;

static bool known(int kind) { return kind >= 0 && kind < N_KINDS && RULE[kind].name; }

static void enter(ui_act_t *a, int state, uint32_t at)
{
    a->state = (uint8_t)state;
    a->at = at;
}

// Time: a pending entry times out after its kind's wait (as of the moment it did, so its outcome
// is kept for the right time), and an outcome is forgotten once kept long enough.
static void age(void)
{
    uint32_t now = ui_model_now();
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        ui_act_t *a = &s_slot[i];
        if (a->state == ACT_NONE) continue;
        uint32_t wait = RULE[a->kind].wait_ms;
        if (a->state == ACT_PENDING && now - a->sent >= wait) enter(a, ACT_TIMED_OUT, a->sent + wait);
        if (a->state != ACT_PENDING && now - a->at >= RULE[a->kind].keep_ms[a->state]) a->state = ACT_NONE;
    }
}

static bool named(const ui_act_t *a, int kind, const char *id)
{
    return a->state != ACT_NONE && a->kind == kind && strcmp(a->id, id) == 0;
}

// The slot for a new entry: the one it replaces, else a free one, else the outcome kept longest,
// else the oldest pending entry of its own kind, else the oldest pending entry of any kind (its
// answer will be ignored). Own kind first: a volume drag sends several a second, and must not
// push out a shortcut's or a pull request's wait for its answer.
static ui_act_t *slot_for(int kind, const char *id)
{
    uint32_t now = ui_model_now();
    ui_act_t *free_slot = NULL, *oldest_done = NULL, *oldest_mine = NULL, *oldest = NULL;
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        ui_act_t *a = &s_slot[i];
        if (a->state != ACT_NONE && a->kind == kind) {
            if (RULE[kind].replaces == REPLACE_KIND) a->state = ACT_NONE;
            else if (RULE[kind].replaces == REPLACE_SAME_ID && strcmp(a->id, id) == 0) return a;
        }
        if (a->state == ACT_NONE) {
            if (!free_slot) free_slot = a;
        } else if (a->state != ACT_PENDING) {
            if (!oldest_done || now - a->at > now - oldest_done->at) oldest_done = a;
        } else {
            if (!oldest || now - a->sent > now - oldest->sent) oldest = a;
            if (a->kind == kind && (!oldest_mine || now - a->sent > now - oldest_mine->sent)) oldest_mine = a;
        }
    }
    if (free_slot) return free_slot;
    if (oldest_done) return oldest_done;
    return oldest_mine ? oldest_mine : oldest;
}

const ui_act_t *ui_actions_send(int kind, const char *id)
{
    if (!known(kind) || !id || !id[0]) return NULL;
    age();
    ui_act_t *a = slot_for(kind, id);
    memset(a, 0, sizeof(*a));
    a->kind = kind;
    snprintf(a->id, sizeof(a->id), "%s", id);
    a->sent = ui_model_now();
    if (RULE[kind].online_only && !g_ui.online) {
        enter(a, ACT_UNSENT, a->sent);
        return a;
    }
    enter(a, ACT_PENDING, a->sent);
    hub_session_send_action(RULE[kind].name, a->id);
    return a;
}

const ui_act_t *ui_actions_find(int kind, const char *id)
{
    static const ui_act_t none;
    if (!known(kind) || !id) return &none;
    char want[UI_ACT_ID_LEN];  // cut the way ui_actions_send() keeps it
    snprintf(want, sizeof(want), "%s", id);
    id = want;
    age();
    uint32_t now = ui_model_now();
    const ui_act_t *best = &none;
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        const ui_act_t *a = &s_slot[i];
        if (named(a, kind, id) && (best == &none || now - a->sent < now - best->sent)) best = a;
    }
    return best;
}

bool ui_actions_busy(int kind)
{
    age();
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        if (s_slot[i].state != ACT_NONE && s_slot[i].kind == kind) return true;
    }
    return false;
}

const ui_act_t *ui_actions_settle(const ui_action_result_t *r)
{
    s_have_answer = false;
    if (!r || !known(r->kind)) return NULL;
    age();
    uint32_t now = ui_model_now();
    ui_act_t *best = NULL;
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        ui_act_t *a = &s_slot[i];
        if (a->state == ACT_PENDING && named(a, r->kind, r->id) && (!best || now - a->sent < now - best->sent)) best = a;
    }
    if (!best) return NULL;
    enter(best, r->ok ? ACT_DONE : ACT_REFUSED, now);
    snprintf(best->reason, sizeof(best->reason), "%s", r->ok ? "" : r->error);
    s_answer = *best;
    s_have_answer = true;
    return &s_answer;
}

const ui_act_t *ui_actions_answer(void) { return s_have_answer ? &s_answer : NULL; }

void ui_actions_clear(void)
{
    memset(s_slot, 0, sizeof(s_slot));
    s_have_answer = false;
}
