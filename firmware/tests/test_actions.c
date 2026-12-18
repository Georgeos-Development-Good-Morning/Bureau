// Tests for the action ledger (main/ui_actions.c): every action but a light's, from the send to
// its answer or its timeout. Answers go in the way the board gets them, through
// ui_action_result() (main/ui_model.c). No LVGL: this file stands in for ui.c at the model's
// seam (ui_model_now, ui_model_stored) and for the hub session's send. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_actions.h"
#include "ui.h"
#include "ui_model.h"
#include "ui_taps.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the seam -------------------------------------------------------------------------------
static uint32_t s_now;
static int s_results;         // ui_model_stored(UI_PC_RESULT) calls: UI_EV_RESULT for the pages
static const ui_act_t *s_heard;  // ui_actions_answer() as a page reads it during UI_EV_RESULT
static int s_sent;
static char s_sent_kind[16], s_sent_id[UI_ACT_ID_LEN];

uint32_t ui_model_now(void) { return s_now; }
void ui_model_stored(int kind)
{
    if (kind != UI_PC_RESULT) return;
    s_results++;
    s_heard = ui_actions_answer();
}
void hub_session_send_action(const char *kind, const char *id)
{
    s_sent++;
    snprintf(s_sent_kind, sizeof(s_sent_kind), "%s", kind);
    snprintf(s_sent_id, sizeof(s_sent_id), "%s", id);
}

static void reset(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    ui_taps_clear();
    ui_actions_clear();
    g_ui.online = true;
    s_now = 0xFFFFF000u;  // close to the wrap: every age must survive it
    s_results = s_sent = 0;
    s_heard = NULL;
    s_sent_kind[0] = s_sent_id[0] = 0;
}

// The companion's answer, as the board takes it.
static void answer(int kind, const char *id, bool ok, const char *error)
{
    ui_action_result_t r = {.kind = kind, .ok = ok};
    snprintf(r.id, sizeof(r.id), "%s", id);
    snprintf(r.error, sizeof(r.error), "%s", error ? error : "");
    s_heard = NULL;
    ui_action_result(&r);
}

static int state(int kind, const char *id) { return ui_actions_find(kind, id)->state; }

static const struct {
    int kind;
    const char *wire;
    uint32_t wait;
} KINDS[] = {
    {UI_ACT_SHORTCUT, "shortcut", 5000},
    {UI_ACT_MEDIA, "media", 12000},
    {UI_ACT_AGENT, "agent", 5000},
    {UI_ACT_GITHUB, "github", 12000},
};
#define N_KINDS (int)(sizeof(KINDS) / sizeof(KINDS[0]))

// ---- every kind: send, answer, refusal, someone else's answer, timeout -------------------------
static void test_send_is_pending_and_sent(void)
{
    for (int k = 0; k < N_KINDS; k++) {
        reset();
        const ui_act_t *a = ui_actions_send(KINDS[k].kind, "x1");
        CHECK(a && a->state == ACT_PENDING && a->kind == KINDS[k].kind && strcmp(a->id, "x1") == 0);
        CHECK(a->sent == s_now && a->at == s_now);
        CHECK(s_sent == 1 && strcmp(s_sent_kind, KINDS[k].wire) == 0 && strcmp(s_sent_id, "x1") == 0);
        CHECK(state(KINDS[k].kind, "x1") == ACT_PENDING && ui_actions_busy(KINDS[k].kind));
        CHECK(state(KINDS[k].kind, "x2") == ACT_NONE);
        // Only its own kind is busy.
        for (int o = 0; o < N_KINDS; o++) CHECK(ui_actions_busy(KINDS[o].kind) == (o == k));
    }
}

static void test_matching_answer_settles(void)
{
    for (int k = 0; k < N_KINDS; k++) {
        reset();
        ui_actions_send(KINDS[k].kind, "x1");
        s_now += 300;
        answer(KINDS[k].kind, "x1", true, NULL);
        CHECK(s_results == 1 && s_heard && s_heard->state == ACT_DONE && s_heard->kind == KINDS[k].kind);
        CHECK(strcmp(s_heard->id, "x1") == 0 && s_heard->reason[0] == 0 && s_heard->at == s_now);
        CHECK(state(KINDS[k].kind, "x1") == ACT_DONE);
        // Answered once: the same answer again settles nothing.
        answer(KINDS[k].kind, "x1", true, NULL);
        CHECK(s_results == 2 && s_heard == NULL);
    }
}

static void test_other_answers_are_ignored(void)
{
    for (int k = 0; k < N_KINDS; k++) {
        reset();
        ui_actions_send(KINDS[k].kind, "x1");
        answer(KINDS[k].kind, "x2", false, "unknown id");  // another id
        CHECK(s_heard == NULL && state(KINDS[k].kind, "x1") == ACT_PENDING);
        int other = KINDS[(k + 1) % N_KINDS].kind;
        answer(other, "x1", false, "unknown id");  // same id, another kind
        CHECK(s_heard == NULL && state(KINDS[k].kind, "x1") == ACT_PENDING);
        answer(UI_ACT_LIGHT, "x1", false, "unknown id");  // a light: the tap ledger's
        CHECK(s_heard == NULL && state(KINDS[k].kind, "x1") == ACT_PENDING);
        CHECK(s_results == 3);  // the pages still hear of each (the tap ledger may have taken it)
    }
}

static void test_refusal(void)
{
    for (int k = 0; k < N_KINDS; k++) {
        reset();
        ui_actions_send(KINDS[k].kind, "x1");
        answer(KINDS[k].kind, "x1", false, "not found");
        CHECK(s_heard && s_heard->state == ACT_REFUSED && strcmp(s_heard->reason, "not found") == 0);
        CHECK(state(KINDS[k].kind, "x1") == ACT_REFUSED);
        CHECK(strcmp(ui_actions_find(KINDS[k].kind, "x1")->reason, "not found") == 0);
        // A refusal without a reason.
        ui_actions_send(KINDS[k].kind, "x2");
        answer(KINDS[k].kind, "x2", false, NULL);
        CHECK(s_heard && s_heard->state == ACT_REFUSED && s_heard->reason[0] == 0);
    }
}

static void test_timeout(void)
{
    for (int k = 0; k < N_KINDS; k++) {
        reset();
        uint32_t t0 = s_now;
        ui_actions_send(KINDS[k].kind, "x1");
        s_now = t0 + KINDS[k].wait - 1;
        CHECK(state(KINDS[k].kind, "x1") == ACT_PENDING);
        s_now = t0 + KINDS[k].wait;
        const ui_act_t *a = ui_actions_find(KINDS[k].kind, "x1");
        CHECK(a->state == ACT_TIMED_OUT && a->at == t0 + KINDS[k].wait);
        // The answer comes too late: ignored.
        answer(KINDS[k].kind, "x1", true, NULL);
        CHECK(s_heard == NULL);
        // Timed out is readable for a moment, then the slot is free.
        s_now += 1000;
        CHECK(state(KINDS[k].kind, "x1") == ACT_NONE && !ui_actions_busy(KINDS[k].kind));
    }
    // Times out even when nothing reads it in between (the age is worked out on the next call).
    reset();
    uint32_t t0 = s_now;
    ui_actions_send(UI_ACT_SHORTCUT, "a");
    s_now = t0 + 5000 + 400;
    answer(UI_ACT_SHORTCUT, "a", true, NULL);
    CHECK(s_heard == NULL && state(UI_ACT_SHORTCUT, "a") == ACT_TIMED_OUT);
}

// ---- two in flight, per kind's rule ----------------------------------------------------------
static void test_two_shortcuts(void)
{
    reset();
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    ui_actions_send(UI_ACT_SHORTCUT, "deploy");
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING && state(UI_ACT_SHORTCUT, "deploy") == ACT_PENDING);
    answer(UI_ACT_SHORTCUT, "deploy", false, "not found");
    CHECK(state(UI_ACT_SHORTCUT, "deploy") == ACT_REFUSED && state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING);
    answer(UI_ACT_SHORTCUT, "vscode", true, NULL);
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_DONE && state(UI_ACT_SHORTCUT, "deploy") == ACT_REFUSED);

    // The same key twice: one entry, its wait restarted. The first answer counts for it, the
    // second finds nothing waiting (the key already says "Started").
    reset();
    uint32_t t0 = s_now;
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    s_now = t0 + 4000;
    const ui_act_t *a = ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    CHECK(s_sent == 2 && a->sent == t0 + 4000);
    s_now = t0 + 5500;  // past the first tap's wait, within the second's
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING);
    answer(UI_ACT_SHORTCUT, "vscode", true, NULL);
    CHECK(s_heard && s_heard->state == ACT_DONE);
    answer(UI_ACT_SHORTCUT, "vscode", false, "busy");
    CHECK(s_heard == NULL && state(UI_ACT_SHORTCUT, "vscode") == ACT_DONE);
}

static void test_two_media(void)
{
    // Every media action is its own entry and each answer is heard (each refusal is toasted).
    reset();
    ui_actions_send(UI_ACT_MEDIA, "next");
    s_now += 100;
    ui_actions_send(UI_ACT_MEDIA, "next");
    ui_actions_send(UI_ACT_MEDIA, "volume:40");
    CHECK(s_sent == 3);
    answer(UI_ACT_MEDIA, "next", false, "no player");
    CHECK(s_heard && s_heard->state == ACT_REFUSED && s_heard->sent == s_now);  // the newest first
    answer(UI_ACT_MEDIA, "next", false, "no player");
    CHECK(s_heard && s_heard->state == ACT_REFUSED && s_heard->sent == s_now - 100);
    answer(UI_ACT_MEDIA, "next", false, "no player");
    CHECK(s_heard == NULL);
    CHECK(state(UI_ACT_MEDIA, "volume:40") == ACT_PENDING);
    // Sent with the computer away too (the hub drops it): media never reads "Not sent".
    g_ui.online = false;
    CHECK(ui_actions_send(UI_ACT_MEDIA, "play")->state == ACT_PENDING && s_sent == 4);
}

static void test_two_agents(void)
{
    // One "Show" at a time: a second one, on another session or the same, forgets the first
    // and the first's answer.
    reset();
    ui_actions_send(UI_ACT_AGENT, "show:aaaa");
    ui_actions_send(UI_ACT_AGENT, "show:bbbb");
    CHECK(s_sent == 2 && state(UI_ACT_AGENT, "show:aaaa") == ACT_NONE && state(UI_ACT_AGENT, "show:bbbb") == ACT_PENDING);
    answer(UI_ACT_AGENT, "show:aaaa", true, NULL);
    CHECK(s_heard == NULL && state(UI_ACT_AGENT, "show:bbbb") == ACT_PENDING);
    answer(UI_ACT_AGENT, "show:bbbb", false, "unknown id");
    CHECK(s_heard && s_heard->state == ACT_REFUSED && strcmp(s_heard->id, "show:bbbb") == 0);
    // A Show on another kind's id leaves others alone.
    ui_actions_send(UI_ACT_SHORTCUT, "show:cccc");
    ui_actions_send(UI_ACT_AGENT, "show:cccc");
    CHECK(state(UI_ACT_SHORTCUT, "show:cccc") == ACT_PENDING);
}

static void test_two_github(void)
{
    // Two pull requests opened: each answer is its own (toasted), matched by id.
    reset();
    ui_actions_send(UI_ACT_GITHUB, "pr:r0#12");
    ui_actions_send(UI_ACT_GITHUB, "pr:r1#3");
    answer(UI_ACT_GITHUB, "pr:r1#3", true, NULL);
    CHECK(s_heard && strcmp(s_heard->id, "pr:r1#3") == 0 && state(UI_ACT_GITHUB, "pr:r0#12") == ACT_PENDING);
    answer(UI_ACT_GITHUB, "pr:r9#1", false, "unknown id");  // a request this board never made
    CHECK(s_heard == NULL);
    answer(UI_ACT_GITHUB, "pr:r0#12", false, "no browser");
    CHECK(s_heard && s_heard->state == ACT_REFUSED && strcmp(s_heard->id, "pr:r0#12") == 0);
}

// ---- the computer away; what is never the ledger's; a full ledger -------------------------------
static void test_speed_test(void)
{
    reset();
    CHECK(ui_actions_send(UI_ACT_INTERNET, "speedtest")->state == ACT_PENDING && s_sent == 1);
    CHECK(ui_actions_send(UI_ACT_INTERNET, "speedtest")->state == ACT_PENDING);  // one at a time
    answer(UI_ACT_INTERNET, "speedtest", false, "too soon");
    CHECK(state(UI_ACT_INTERNET, "speedtest") == ACT_REFUSED && strcmp(s_heard->reason, "too soon") == 0);
}

static void test_unsent_with_the_computer_away(void)
{
    static const int AWAY[] = {UI_ACT_SHORTCUT, UI_ACT_AGENT, UI_ACT_GITHUB};
    for (int k = 0; k < 3; k++) {
        reset();
        g_ui.online = false;
        const ui_act_t *a = ui_actions_send(AWAY[k], "x1");
        CHECK(a && a->state == ACT_UNSENT && s_sent == 0);
        answer(AWAY[k], "x1", true, NULL);  // can't answer what never left
        CHECK(s_heard == NULL && state(AWAY[k], "x1") == ACT_UNSENT);
    }
    // A shortcut key says "Not sent" for 2.4 s.
    reset();
    g_ui.online = false;
    uint32_t t0 = s_now;
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    s_now = t0 + 2399;
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_UNSENT);
    s_now = t0 + 2400;
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_NONE && !ui_actions_busy(UI_ACT_SHORTCUT));
}

static void test_shortcut_outcomes_kept(void)
{
    // "Started" 1.8 s, "Failed · reason" 4.5 s.
    reset();
    ui_actions_send(UI_ACT_SHORTCUT, "a");
    ui_actions_send(UI_ACT_SHORTCUT, "b");
    s_now += 200;
    uint32_t t = s_now;
    answer(UI_ACT_SHORTCUT, "a", true, NULL);
    answer(UI_ACT_SHORTCUT, "b", false, "not found");
    s_now = t + 1799;
    CHECK(state(UI_ACT_SHORTCUT, "a") == ACT_DONE);
    s_now = t + 1800;
    CHECK(state(UI_ACT_SHORTCUT, "a") == ACT_NONE && state(UI_ACT_SHORTCUT, "b") == ACT_REFUSED);
    s_now = t + 4500;
    CHECK(state(UI_ACT_SHORTCUT, "b") == ACT_NONE && !ui_actions_busy(UI_ACT_SHORTCUT));
}

static void test_not_the_ledgers(void)
{
    reset();
    CHECK(ui_actions_send(UI_ACT_LIGHT, "desk:toggle") == NULL && s_sent == 0);
    CHECK(ui_actions_send(99, "x") == NULL && ui_actions_send(-1, "x") == NULL && s_sent == 0);
    CHECK(ui_actions_send(UI_ACT_SHORTCUT, "") == NULL && ui_actions_send(UI_ACT_SHORTCUT, NULL) == NULL);
    CHECK(state(UI_ACT_LIGHT, "desk:toggle") == ACT_NONE && state(99, "x") == ACT_NONE);
    CHECK(ui_actions_find(UI_ACT_SHORTCUT, NULL)->state == ACT_NONE);
    // An id longer than the protocol's is cut as it is sent, and found the same way.
    char longid[80];
    memset(longid, 'k', sizeof(longid) - 1);
    longid[sizeof(longid) - 1] = 0;
    CHECK(ui_actions_send(UI_ACT_GITHUB, longid)->state == ACT_PENDING);
    CHECK(strlen(s_sent_id) == UI_ACT_ID_LEN - 1 && state(UI_ACT_GITHUB, longid) == ACT_PENDING);
    // An answer with no id never reaches the ledger.
    answer(UI_ACT_GITHUB, "", true, NULL);
    CHECK(s_results == 0);
}

static void test_full_ledger_drops_the_oldest(void)
{
    reset();
    char id[24];
    for (int i = 0; i <= UI_ACT_SLOTS; i++) {
        snprintf(id, sizeof(id), "volume:%d", i);
        ui_actions_send(UI_ACT_MEDIA, id);
        s_now += 10;
    }
    CHECK(state(UI_ACT_MEDIA, "volume:0") == ACT_NONE);
    for (int i = 1; i <= UI_ACT_SLOTS; i++) {
        snprintf(id, sizeof(id), "volume:%d", i);
        CHECK(state(UI_ACT_MEDIA, id) == ACT_PENDING);
    }
    answer(UI_ACT_MEDIA, "volume:0", false, NULL);
    CHECK(s_heard == NULL);
    // An outcome still kept goes before anything pending.
    answer(UI_ACT_MEDIA, "volume:9", true, NULL);
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    CHECK(state(UI_ACT_MEDIA, "volume:9") == ACT_NONE && state(UI_ACT_MEDIA, "volume:1") == ACT_PENDING);
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING);
}

static void test_a_volume_drag_never_pushes_out_another_kind(void)
{
    reset();
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    s_now += 10;
    ui_actions_send(UI_ACT_GITHUB, "pr:r0#12");
    s_now += 10;
    char id[24];
    for (int i = 0; i < 3 * UI_ACT_SLOTS; i++) {  // the player slow to answer: all still pending
        snprintf(id, sizeof(id), "volume:%d", i);
        ui_actions_send(UI_ACT_MEDIA, id);
        s_now += 10;
    }
    CHECK(state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING && state(UI_ACT_GITHUB, "pr:r0#12") == ACT_PENDING);
    snprintf(id, sizeof(id), "volume:%d", 3 * UI_ACT_SLOTS - 1);
    CHECK(state(UI_ACT_MEDIA, id) == ACT_PENDING);
    answer(UI_ACT_SHORTCUT, "vscode", true, NULL);
    CHECK(s_heard && s_heard->state == ACT_DONE);
    // With nothing of its own kind to drop, a send still takes the oldest pending of any kind.
    reset();
    for (int i = 0; i < UI_ACT_SLOTS; i++) {
        snprintf(id, sizeof(id), "volume:%d", i);
        ui_actions_send(UI_ACT_MEDIA, id);
        s_now += 10;
    }
    ui_actions_send(UI_ACT_SHORTCUT, "vscode");
    CHECK(state(UI_ACT_MEDIA, "volume:0") == ACT_NONE && state(UI_ACT_SHORTCUT, "vscode") == ACT_PENDING);
}

int main(void)
{
    test_send_is_pending_and_sent();
    test_matching_answer_settles();
    test_other_answers_are_ignored();
    test_refusal();
    test_timeout();
    test_two_shortcuts();
    test_two_media();
    test_two_agents();
    test_two_github();
    test_speed_test();
    test_unsent_with_the_computer_away();
    test_shortcut_outcomes_kept();
    test_not_the_ledgers();
    test_full_ledger_drops_the_oldest();
    test_a_volume_drag_never_pushes_out_another_kind();
    printf("test_actions: %d checks passed\n", checks);
    return 0;
}
