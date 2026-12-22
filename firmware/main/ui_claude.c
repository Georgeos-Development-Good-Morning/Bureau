// Agents: AI coding agents on the computer (Claude Code, omp, ...): Claude's plan usage and what
// each session is doing, with the agent it belongs to.
//
//   [ CLAUDE PLAN                ][ SESSIONS                                                ]
//   [ • Current session 69% left ][ bureau    Bash · for 12 s · Claude       [Needs approval] ]
//   [ Resets in 2 h 9 min 31% used ][ website   for 3 min · omp                [... Working]    ]
//   [ ██████░░░░░░░░░░░░░░░░░░░░ ][                                                     ]
//   [ WEEKLY LIMITS              ][                                                     ]
//   [ • All models / • Fable ... ][                                                     ]
//   [ Updated 1 min ago          ][                                                     ]
//
// Usage comes from omp or Claude Code's status line (Pro / Max plans): until either reports
// it the meters say "—" and why, never 0 %. A reading older than STALE_S turns grey and says
// how old it is (UI_CLAUDE_STALE_S). Ages (in a state, since the reading, until a reset) advance between messages.
// Under each bar the companion's pace forecast, when it has one: "Runs out ~14:32" or "Lasts
// until reset" (the board only words it; nothing is guessed here). The mark across each bar is
// where an even pace would be by now: a bar short of it has room to spare.
//
// Token totals (counted by the companion from Claude Code's transcripts): a pill at the top of
// the plan card switches it to today's and the week's totals, 7 bars and the top models. The
// pill is there only when the companion sent `tokens`: never a chart of zeros.
//
// A session the companion can find the terminal of (`can_show`) has a "Show" button: it asks the
// computer to bring that window to the front and answers with a toast ("Started" / "Failed").
// Its wait ("..." on the button) is the action ledger's (ui_actions.h): one at a time, 5 s.
//
// The board only shows state: it cannot answer a permission prompt or a question. A
// session that waits for one is tinted amber here, gets a dot on the app, a line on Home and on
// Standby, and a toast when it starts waiting (ui.c).
//
// What every text says, its tone and the chart's numbers are the Claude view's (ui_claude_view.h);
// this file builds the objects, measures text and paints the answer.
//
// Every object is built once; messages only change texts, colours and visibility.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_actions.h"
#include "ui_claude_view.h"
#include "ui_internal.h"

#define USAGE_W    320
#define METER_H    60   // name and what is left / when it resets and what is used / the bar
#define PACE_H     20   // the forecast caption under the bar
#define METER_PAD  6    // around a meter, for its warm background when the window runs low
#define METER_STEP (METER_H + PACE_H + 2 * METER_PAD + 2)
#define WEEK_GAP   4    // between the session meter's caption and the WEEKLY LIMITS heading
#define BAR_H      10
#define EVEN_W     3    // the even-pace mark, EVEN_OVER px past the bar above and below
#define EVEN_OVER  3
#define SHOW_W     76   // the "Show" button on a session row
#define CHART_H    UI_CLAUDE_CHART_H
#define BAR_W      36
#define BAR_GAP    6    // 7 bars of BAR_W: the card's inner width (USAGE_W - 2 * UI_PAD_CARD)
#define ROW_H    80
#define ROW_GAP  6
#define CHIP_DOT 6

static lv_obj_t *s_offline, *s_main, *s_count, *s_usage_footer, *s_usage_note, *s_list_title, *s_empty,
    *s_empty_hint;
static struct {
    lv_obj_t *box, *dot, *name, *left, *when, *used, *bar, *pace, *even;
} s_win[3];  // current session (5 h), weekly (all models), weekly (one model)
static lv_obj_t *s_week_title, *s_plan_title;
static struct {
    lv_obj_t *row, *name, *detail, *chip, *dot[3], *chip_text, *show, *show_text;
    int anim_state;  // what the chip's dots are doing: -1 still, else the state they animate for
} s_row[UI_CLAUDE_SESSIONS];
static bool s_shown, s_ever_sessions;
static void usage_refresh(void);
// Tokens: the plan card shows either the limits (0) or the token totals (1).
static int s_view;
static lv_obj_t *s_toggle, *s_toggle_text, *s_tok, *s_tok_today, *s_tok_week, *s_tok_note;
static lv_obj_t *s_bar[UI_CLAUDE_DAYS], *s_day[UI_CLAUDE_DAYS];
static struct {
    lv_obj_t *dot, *name, *value;
} s_model[UI_CLAUDE_MODELS];
// The project of the last "Show" sent, for its toast (the ledger has one at a time).
static char s_show_project[32];

// ---- usage ---------------------------------------------------------------------------------
// Laid out like Claude's own usage screen: "Current session", then the weekly limits for all
// models and, when the plan has one, a model's own; each with what is used and when it resets,
// plus what is left. Coloured like System's gauges: each meter its own colour, amber / red and a
// warm background as it runs low. The words and tones are the Claude view's (ui_claude_view.h).
static const ui_claude_window_t *window_of(const ui_claude_t *c, int k)
{
    return k == 0 ? &c->five_hour : k == 1 ? &c->seven_day : &c->model_week;
}

// A tone of the Claude view as a theme colour; k: the meter, for UI_CLAUDE_TONE_METRIC.
static uint32_t tone_color(uint8_t tone, int k)
{
    switch (tone) {
    case UI_CLAUDE_TONE_TEXT: return TK.text;
    case UI_CLAUDE_TONE_TEXT2: return TK.text2;
    case UI_CLAUDE_TONE_METRIC: return TK.metric[k];
    case UI_CLAUDE_TONE_STALE: return TK.stale;
    case UI_CLAUDE_TONE_WARN: return TK.warn;
    case UI_CLAUDE_TONE_HOT: return TK.hot;
    case UI_CLAUDE_TONE_OK: return TK.ok;
    case UI_CLAUDE_TONE_ACCENT: return TK.accent;
    case UI_CLAUDE_TONE_CLAUDE: return TK.id[UI_ID_CLAUDE];
    case UI_CLAUDE_TONE_PAST: return ui_mix(TK.id[UI_ID_CLAUDE], TK.surface, TK.dark ? 50 : 42);
    case UI_CLAUDE_TONE_EMPTY: return TK.surface2;
    default: return TK.text3;
    }
}

static void window_refresh(int k, const ui_claude_window_t *w, bool stale, int since_msg)
{
    ui_claude_window_view_t v;
    ui_claude_window_view(w, k, stale, since_msg, g_ui.claude.usage_known, time(NULL), g_ui.set.on[SET_CLOCK_24H], &v);
    ui_show(s_win[k].even, v.even >= 0);
    if (v.even >= 0) lv_obj_set_x(s_win[k].even, v.even * (USAGE_W - 2 * UI_PAD_CARD) / 100 - EVEN_W / 2);
    if (!v.known) {
        lv_label_set_text(s_win[k].pace, "");
        lv_bar_set_value(s_win[k].bar, 0, LV_ANIM_OFF);
        lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(TK.surface2), LV_PART_MAIN);
        ui_bg(s_win[k].dot, tone_color(v.dot, k));
        lv_obj_set_style_bg_opa(s_win[k].box, LV_OPA_TRANSP, 0);
        ui_value_text(s_win[k].left, NULL, tone_color(v.left_tone, k));
        lv_label_set_text(s_win[k].when, v.when);
        lv_label_set_text(s_win[k].used, "");
        return;
    }
    uint32_t c = tone_color(v.tone, k);
    ui_bg(s_win[k].dot, tone_color(v.dot, k));
    lv_obj_set_style_bg_opa(s_win[k].box, v.warm ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    if (v.warm) ui_bg(s_win[k].box, ui_mix(tone_color(v.warm, k), TK.surface, TK.dark ? 10 : 7));
    lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(c), LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(v.stale ? TK.surface2 : ui_mix(c, TK.surface, TK.dark ? 22 : 16)),
                              LV_PART_MAIN);
    lv_bar_set_value(s_win[k].bar, v.value, ANIM ? LV_ANIM_ON : LV_ANIM_OFF);
    ui_value_text(s_win[k].left, v.left, tone_color(v.left_tone, k));
    lv_label_set_text(s_win[k].used, v.used);
    ui_text_color(s_win[k].used, tone_color(v.used_tone, k));
    lv_label_set_text(s_win[k].when, v.when);
    lv_label_set_text(s_win[k].pace, v.pace);
    ui_text_color(s_win[k].pace, tone_color(v.pace_tone, k));
}

// ---- tokens --------------------------------------------------------------------------------
static void tokens_refresh(void)
{
    const ui_claude_t *c = &g_ui.claude;
    if (!c->tokens_known) s_view = 0;
    ui_claude_tokens_view_t v;
    ui_claude_tokens_view(c, s_view, time(NULL), &v);
    ui_show(s_toggle, v.toggle);
    ui_show(s_tok, v.shown);
    lv_label_set_text(s_plan_title, v.title);
    lv_label_set_text(s_toggle_text, v.toggle_text);
    if (!v.shown) return;

    lv_label_set_text(s_tok_today, v.today);
    lv_label_set_text(s_tok_week, v.week);
    // Seven bars on a shared baseline, the last is today; a letter for each day under them.
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) {
        lv_obj_set_size(s_bar[i], BAR_W, v.bar_h[i]);
        lv_obj_set_pos(s_bar[i], i * (BAR_W + BAR_GAP), CHART_H - v.bar_h[i]);
        ui_bg(s_bar[i], tone_color(v.bar_tone[i], 0));
        lv_label_set_text(s_day[i], v.day[i]);
        ui_text_color(s_day[i], tone_color(v.day_tone[i], 0));
    }
    for (int i = 0; i < UI_CLAUDE_MODELS; i++) {
        bool on = i < v.n_models;
        ui_show(s_model[i].dot, on);
        ui_show(s_model[i].name, on);
        ui_show(s_model[i].value, on);
        if (!on) continue;
        lv_label_set_text(s_model[i].name, c->models[i].name);
        lv_label_set_text(s_model[i].value, v.model_value[i]);
    }
}

static void toggle_cb(lv_event_t *e)
{
    (void)e;
    if (!g_ui.claude.tokens_known) return;
    s_view = !s_view;
    tokens_refresh();
    usage_refresh();  // the meters come back (or go) with the view
}

static void usage_refresh(void)
{
    const ui_claude_t *c = &g_ui.claude;
    int age = c->usage_known ? ui_claude_age(c->age_s) : -1;
    ui_claude_usage_view_t u;
    ui_claude_usage_view(c, age, s_view == 1, &u);
    int since_msg = ui_claude_since_msg();
    for (int k = 0; k < 3; k++) window_refresh(k, window_of(c, k), u.stale, since_msg);
    ui_show(s_win[0].box, u.limits);
    ui_show(s_win[1].box, u.limits);
    ui_show(s_week_title, u.limits);
    ui_show(s_win[2].box, u.limits && u.model);
    if (u.model) lv_label_set_text(s_win[2].name, c->model_label);
    ui_show(s_usage_note, u.note);
    ui_show(s_usage_footer, u.footer);
    ui_show(s_tok_note, u.tokens_note);
    if (u.footer_text[0]) {
        lv_label_set_text(s_usage_footer, u.footer_text);
        ui_text_color(s_usage_footer, tone_color(u.footer_tone, 0));
    }
}

// ---- sessions ------------------------------------------------------------------------------
// The working chip's three dots take turns brightening while the page is open.
static void dots_run(int i, int state)
{
    bool run = s_shown && ANIM && state == UI_CLAUDE_WORKING;
    int want = run ? state : -1;
    if (s_row[i].anim_state == want) return;
    s_row[i].anim_state = want;
    for (int k = 0; k < 3; k++) {
        lv_obj_t *d = s_row[i].dot[k];
        lv_anim_delete(d, ui_anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(d, LV_OPA_COVER, 0);
        if (!run) continue;
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, d);
        lv_anim_set_exec_cb(&a, ui_anim_bg_opa_cb);
        lv_anim_set_values(&a, LV_OPA_30, LV_OPA_COVER);
        lv_anim_set_duration(&a, UI_DUR_DOTS);
        lv_anim_set_playback_duration(&a, UI_DUR_DOTS);
        lv_anim_set_repeat_delay(&a, UI_DUR_DOTS);  // a full cycle is 3 x UI_DUR_DOTS: the dots go one after another
        lv_anim_set_delay(&a, k * UI_DUR_DOTS_STEP);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_set_early_apply(&a, true);
        lv_anim_start(&a);
    }
}

// Is a "Show" for session s waiting for its answer (the action ledger)?
static bool show_waiting(const ui_claude_session_t *s)
{
    if (!s->id[0]) return false;
    char id[UI_ACT_ID_LEN];
    snprintf(id, sizeof(id), "show:%s", s->id);
    return ui_actions_find(UI_ACT_AGENT, id)->state == ACT_PENDING;
}

// Every row's "Show" / "...", after a send or an answer.
static void show_texts_refresh(void)
{
    for (int i = 0; i < g_ui.claude.n_sessions && i < UI_CLAUDE_SESSIONS; i++) {
        lv_label_set_text(s_row[i].show_text, show_waiting(&g_ui.claude.sessions[i]) ? "..." : "Show");
    }
}

static void row_refresh(int i)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    ui_claude_row_view_t v;
    ui_claude_row_view(s, ui_claude_age(s->age_s), g_ui.online, show_waiting(s), &v);
    uint32_t c = tone_color(v.tone, 0);

    // Waiting on a decision: the whole row turns amber and the chip is filled.
    lv_obj_set_style_bg_opa(s_row[i].row, v.blocked ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    ui_bg(s_row[i].row, ui_mix(TK.warn, TK.surface, TK.dark ? 14 : 11));
    ui_bg(s_row[i].chip, v.chip == UI_CLAUDE_CHIP_FILLED ? c
                         : v.chip == UI_CLAUDE_CHIP_DONE ? TK.surface2
                                                          : ui_mix(c, TK.surface, TK.dark ? 18 : 13));
    uint32_t chip_fg = v.chip == UI_CLAUDE_CHIP_FILLED ? ui_ink_on(c) : v.chip == UI_CLAUDE_CHIP_DONE ? TK.text2 : c;
    ui_text_color(s_row[i].chip_text, chip_fg);
    lv_label_set_text(s_row[i].chip_text, v.label);
    for (int k = 0; k < 3; k++) {
        ui_bg(s_row[i].dot[k], v.blocked ? chip_fg : c);
        ui_show(s_row[i].dot[k], k < v.dots);
    }

    if (s->project[0]) ui_value_text(s_row[i].name, s->project, TK.text);
    else ui_value_text(s_row[i].name, NULL, TK.text);

    // Nothing known for the detail line: leave it out and centre the name, rather than a second "—".
    lv_label_set_text(s_row[i].detail, v.detail);
    ui_text_color(s_row[i].detail, tone_color(v.detail_tone, 0));
    lv_obj_set_y(s_row[i].name, v.detail[0] ? 12 : (ROW_H - lv_font_get_line_height(FT.heading)) / 2);
    // The texts take the room the chip leaves.
    int chip_w = 2 * 12 + UI_SP_S + (v.dots == 3 ? 3 * CHIP_DOT + 2 * 3 : CHIP_DOT) +
                 lv_text_get_width(v.label, strlen(v.label), FT.caption, 0);
    // "Show" (bring its terminal to the front) sits left of the chip, only when the companion can.
    ui_show(s_row[i].show, v.show);
    if (v.show) lv_obj_align_to(s_row[i].show, s_row[i].chip, LV_ALIGN_OUT_LEFT_MID, -UI_SP_S, 0);
    int room = chip_w + UI_SP_L + (v.show ? SHOW_W + UI_SP_S : 0);
    lv_obj_set_style_pad_right(s_row[i].name, room, 0);
    lv_obj_set_style_pad_right(s_row[i].detail, room, 0);
    lv_label_set_text(s_row[i].show_text, v.show_text);
    dots_run(i, s->state);
}

bool ui_claude_show(int i)
{
    if (!g_ui.online || i < 0 || i >= g_ui.claude.n_sessions) return false;
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    if (!s->can_show || !s->id[0]) return false;
    // Only the session's id goes out; the computer finds the window and refuses an id it doesn't know.
    char id[UI_ACT_ID_LEN];
    snprintf(id, sizeof(id), "show:%s", s->id);
    snprintf(s_show_project, sizeof(s_show_project), "%s", s->project);
    ui_actions_send(UI_ACT_AGENT, id);  // forgets a "Show" still waiting on another row
    return true;
}

// "Show" acts on the session its row had when the finger went down: a `claude` message can reorder
// the rows before it lifts.
static char s_show_held[sizeof(((ui_claude_session_t *)0)->id)];

static void show_down_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    s_show_held[0] = 0;
    if (i < g_ui.claude.n_sessions) snprintf(s_show_held, sizeof(s_show_held), "%s", g_ui.claude.sessions[i].id);
}

static void show_cb(lv_event_t *e)
{
    (void)e;
    for (int i = 0; s_show_held[0] && i < g_ui.claude.n_sessions; i++) {
        if (strcmp(g_ui.claude.sessions[i].id, s_show_held) != 0) continue;
        if (ui_claude_show(i)) show_texts_refresh();  // "..." until the computer answers
        return;
    }
}

// The companion's answer for a "Show": a toast, like a shortcut's "Started" / "Failed". Also for one
// sent from the full-screen alert, with this page not built.
static void on_result(void)
{
    const ui_act_t *a = ui_actions_answer();
    if (!a || a->kind != UI_ACT_AGENT) return;
    char msg[80];
    bool ok = a->state == ACT_DONE;
    ui_claude_show_toast(ok, s_show_project, a->reason, msg, sizeof(msg));
    ui_toast(msg, ok ? TK.ok : TK.warn);
}

static void sessions_refresh(void)
{
    const ui_claude_t *c = &g_ui.claude;
    if (c->n_sessions > 0) s_ever_sessions = true;
    for (int i = 0; i < UI_CLAUDE_SESSIONS; i++) {
        bool on = i < c->n_sessions;
        ui_show(s_row[i].row, on);
        if (on) row_refresh(i);
        else dots_run(i, -1);
    }
    ui_show(s_empty, c->n_sessions == 0);
    // Before anything was ever seen, the likely reason is that the hooks aren't installed.
    lv_label_set_text(s_empty_hint, ui_claude_empty_hint(s_ever_sessions, c->usage_known));
    // Header: how many sessions, and how many wait on you.
    char buf[48];
    bool warn;
    ui_claude_count_text(c, g_ui.online, buf, sizeof(buf), &warn);
    lv_label_set_text(s_count, buf);
    ui_text_color(s_count, warn ? TK.warn : TK.text2);
}

static void refresh(void)
{
    ui_show(s_offline, !g_ui.online);
    ui_show(s_main, g_ui.online);
    usage_refresh();
    tokens_refresh();
    sessions_refresh();
}

// Ages, and a "Show" whose wait ran out in the action ledger ("Show" again, no toast): once a
// second while the page is open.
static void tick(void)
{
    usage_refresh();
    for (int i = 0; i < g_ui.claude.n_sessions; i++) row_refresh(i);
}

// ---- building -------------------------------------------------------------------------------
static void window_build(lv_obj_t *card, int k, int y)
{
    int w = USAGE_W - 2 * UI_PAD_CARD;
    lv_obj_t *box = ui_box(card);
    s_win[k].box = box;
    lv_obj_set_size(box, w + 2 * METER_PAD, METER_H + PACE_H + 2 * METER_PAD);
    lv_obj_set_pos(box, -METER_PAD, y - METER_PAD);
    lv_obj_set_style_pad_all(box, METER_PAD, 0);
    lv_obj_set_style_radius(box, UI_R_CHIP, 0);
    s_win[k].name = ui_label(box, FT.heading, TK.text, k == 0 ? "Current session" : k == 1 ? "All models" : "");
    lv_obj_set_pos(s_win[k].name, 18, 0);
    ui_one_line(s_win[k].name, w - 18 - 90);
    s_win[k].dot = ui_dot(box, 10, TK.metric[k]);
    lv_obj_align_to(s_win[k].dot, s_win[k].name, LV_ALIGN_OUT_LEFT_MID, -8, 0);
    s_win[k].left = ui_label(box, FT.label, TK.text3, UI_DASH);
    lv_obj_align(s_win[k].left, LV_ALIGN_TOP_RIGHT, 0, 3);
    s_win[k].when = ui_label(box, FT.caption, TK.text2, "");
    lv_obj_set_pos(s_win[k].when, 0, 28);
    ui_one_line(s_win[k].when, w - 84);
    s_win[k].used = ui_label(box, FT.caption, TK.text, "");
    lv_obj_align(s_win[k].used, LV_ALIGN_TOP_RIGHT, 0, 28);
    s_win[k].bar = ui_bar(box, TK.metric[k], TK.surface2);
    lv_obj_set_size(s_win[k].bar, LV_PCT(100), BAR_H);
    lv_obj_set_pos(s_win[k].bar, 0, METER_H - BAR_H);
    s_win[k].even = ui_rect(box, 0, METER_H - BAR_H - EVEN_OVER, EVEN_W, BAR_H + 2 * EVEN_OVER, TK.text, 1);
    ui_show(s_win[k].even, false);
    s_win[k].pace = ui_label(box, FT.caption, TK.text3, "");
    lv_obj_set_pos(s_win[k].pace, 0, METER_H + 3);
    ui_one_line(s_win[k].pace, w);
}

static void row_build(lv_obj_t *card, int i)
{
    lv_obj_t *row = ui_box(card);
    lv_obj_set_size(row, LV_PCT(100), ROW_H);
    lv_obj_set_pos(row, 0, 30 + i * (ROW_H + ROW_GAP));
    lv_obj_set_style_radius(row, UI_R_CHIP, 0);
    lv_obj_set_style_pad_hor(row, UI_SP_M, 0);
    s_row[i].row = row;
    s_row[i].anim_state = -1;

    lv_obj_t *chip = ui_hbox(row, UI_SP_S);
    lv_obj_set_style_bg_opa(chip, LV_OPA_COVER, 0);
    lv_obj_set_style_radius(chip, UI_R_FULL, 0);
    lv_obj_set_style_pad_hor(chip, 12, 0);
    lv_obj_set_height(chip, 34);
    lv_obj_align(chip, LV_ALIGN_RIGHT_MID, 0, 0);
    s_row[i].chip = chip;
    lv_obj_t *dots = ui_hbox(chip, 3);
    for (int k = 0; k < 3; k++) s_row[i].dot[k] = ui_dot(dots, CHIP_DOT, TK.accent);
    s_row[i].chip_text = ui_label(chip, FT.caption, TK.text2, "");

    // "Show": bring this session's terminal to the front (placed by row_refresh, left of the chip).
    s_row[i].show = ui_button(row, "Show", UI_BTN_SECONDARY, show_cb, (void *)(intptr_t)i);
    lv_obj_add_event_cb(s_row[i].show, show_down_cb, LV_EVENT_PRESSED, (void *)(intptr_t)i);
    lv_obj_set_width(s_row[i].show, SHOW_W);
    lv_obj_set_style_pad_hor(s_row[i].show, 0, 0);
    s_row[i].show_text = ui_btn_label(s_row[i].show);
    ui_show(s_row[i].show, false);

    // Name and detail on the left; row_refresh leaves the chip its room.
    s_row[i].name = ui_label(row, FT.heading, TK.text, "");
    lv_obj_set_pos(s_row[i].name, 0, 12);
    ui_one_line(s_row[i].name, LV_PCT(100));
    s_row[i].detail = ui_label(row, FT.label, TK.text2, "");
    lv_obj_set_pos(s_row[i].detail, 0, 42);
    ui_one_line(s_row[i].detail, LV_PCT(100));
}

// The token view and the pill that switches to it: built once, hidden until `tokens` arrives.
static void tokens_build(lv_obj_t *card)
{
    int w = USAGE_W - 2 * UI_PAD_CARD;
    // A 48 px tap area at the card's top right, with a smaller pill inside it.
    s_toggle = ui_box(card);
    lv_obj_set_size(s_toggle, 112, UI_TAP);
    lv_obj_align(s_toggle, LV_ALIGN_TOP_RIGHT, 0, -UI_SP_M);
    lv_obj_add_flag(s_toggle, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(s_toggle, toggle_cb, LV_EVENT_CLICKED, NULL);
    lv_obj_t *pill = ui_rect(s_toggle, 0, 0, 88, 30, TK.surface2, UI_R_FULL);
    lv_obj_align(pill, LV_ALIGN_RIGHT_MID, 0, 0);
    s_toggle_text = ui_label(pill, FT.caption, TK.text2, "Tokens");
    lv_obj_center(s_toggle_text);
    ui_show(s_toggle, false);

    s_tok = ui_box(card);
    lv_obj_set_size(s_tok, w, 300);
    lv_obj_set_pos(s_tok, 0, 36);
    ui_show(s_tok, false);
    // Today and the week, side by side.
    lv_obj_t *cap = ui_label(s_tok, FT.caption, TK.text3, "Today");
    lv_obj_set_pos(cap, 0, 0);
    s_tok_today = ui_label(s_tok, FT.metric, TK.text, UI_DASH);
    lv_obj_set_pos(s_tok_today, 0, 18);
    cap = ui_label(s_tok, FT.caption, TK.text3, "7 days");
    lv_obj_set_pos(cap, w / 2, 0);
    s_tok_week = ui_label(s_tok, FT.metric, TK.text, UI_DASH);
    lv_obj_set_pos(s_tok_week, w / 2, 18);
    // The chart: seven bars on a shared baseline, a letter for each weekday under them.
    lv_obj_t *chart = ui_box(s_tok);
    lv_obj_set_size(chart, w, CHART_H);
    lv_obj_set_pos(chart, 0, 76);
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) {
        s_bar[i] = ui_rect(chart, i * (BAR_W + BAR_GAP), CHART_H - 2, BAR_W, 2, TK.surface2, UI_R_CHIP);
        s_day[i] = ui_label(s_tok, FT.caption, TK.text3, "");
        lv_obj_set_width(s_day[i], BAR_W);
        lv_obj_set_style_text_align(s_day[i], LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_set_pos(s_day[i], i * (BAR_W + BAR_GAP), 76 + CHART_H + 4);
    }
    // The top models over the week.
    for (int i = 0; i < UI_CLAUDE_MODELS; i++) {
        int y = 76 + CHART_H + 4 + 24 + 10 + i * 28;
        s_model[i].dot = ui_dot(s_tok, 10, TK.metric[i]);
        lv_obj_set_pos(s_model[i].dot, 0, y + 7);
        s_model[i].name = ui_label(s_tok, FT.label, TK.text, "");
        lv_obj_set_pos(s_model[i].name, 18, y);
        ui_one_line(s_model[i].name, w - 18 - 74);
        s_model[i].value = ui_label(s_tok, FT.label, TK.text2, "");
        lv_obj_set_width(s_model[i].value, 70);
        lv_obj_set_style_text_align(s_model[i].value, LV_TEXT_ALIGN_RIGHT, 0);
        lv_obj_set_pos(s_model[i].value, w - 70, y);
    }
    // What is counted, where the plan card keeps its "Updated ..." line.
    s_tok_note = ui_label(card, FT.caption, TK.text3, "Input, output and cache writes");
    ui_one_line(s_tok_note, LV_PCT(100));
    lv_obj_align(s_tok_note, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    ui_show(s_tok_note, false);
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_count = ui_label(ui_nav_header_actions(UI_TAB_CLAUDE), FT.label, TK.text2, "");

    // Offline: the whole page says so.
    s_offline = ui_vbox(body, UI_SP_S);
    lv_obj_set_size(s_offline, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_flex_align(s_offline, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_t *ring = ui_rect(s_offline, 0, 0, 72, 72, TK.surface, UI_R_FULL);
    lv_obj_set_style_margin_bottom(ring, UI_SP_S, 0);
    lv_obj_center(ui_icon(ring, UI_GLYPH_AGENT, 34, TK.text3));
    ui_label(s_offline, FT.title, TK.text2, "Computer offline");
    lv_obj_t *h = ui_label(s_offline, FT.label, TK.text3,
                           "Agent activity comes from the Bureau app on your computer.");
    lv_obj_set_style_text_align(h, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_center(s_offline);

    s_main = ui_card_row(body, 0, UI_BODY_H);

    // Usage: Claude's own usage screen in a column (see "usage" above).
    lv_obj_t *u = ui_card(s_main);
    lv_obj_set_size(u, USAGE_W, LV_PCT(100));
    s_plan_title = ui_section(u, "CLAUDE PLAN", TK.text2);
    window_build(u, 0, 38);
    s_week_title = ui_section(u, "WEEKLY LIMITS", TK.text2);
    lv_obj_set_pos(s_week_title, 0, 38 + METER_STEP - METER_PAD + WEEK_GAP);
    window_build(u, 1, 38 + METER_STEP + 26 + WEEK_GAP);
    window_build(u, 2, 38 + 2 * METER_STEP + 26 + WEEK_GAP);
    tokens_build(u);
    s_usage_footer = ui_label(u, FT.caption, TK.text3, "");
    ui_one_line(s_usage_footer, LV_PCT(100));
    lv_obj_align(s_usage_footer, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    s_usage_note = ui_label(u, FT.label, TK.text3,
                            "Shows once omp or Claude Code reports your plan.");
    lv_obj_set_width(s_usage_note, LV_PCT(100));
    lv_obj_align(s_usage_note, LV_ALIGN_BOTTOM_LEFT, 0, 0);

    // Sessions: up to four rows, most urgent first.
    lv_obj_t *l = ui_card(s_main);
    lv_obj_set_height(l, LV_PCT(100));
    lv_obj_set_flex_grow(l, 1);
    lv_obj_set_style_pad_hor(l, UI_SP_S, 0);
    s_list_title = ui_section(l, "SESSIONS", TK.text2);
    lv_obj_set_pos(s_list_title, UI_SP_S, 0);
    for (int i = 0; i < UI_CLAUDE_SESSIONS; i++) row_build(l, i);

    s_empty = ui_vbox(l, UI_SP_S);
    lv_obj_set_size(s_empty, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_flex_align(s_empty, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_t *er = ui_rect(s_empty, 0, 0, 72, 72, TK.surface2, UI_R_FULL);
    lv_obj_set_style_margin_bottom(er, UI_SP_S, 0);
    lv_obj_center(ui_icon(er, UI_GLYPH_AGENT, 34, TK.id[UI_ID_CLAUDE]));
    ui_label(s_empty, FT.title, TK.text2, "No agent sessions");
    s_empty_hint = ui_label(s_empty, FT.label, TK.text3, "");
    lv_obj_set_width(s_empty_hint, 360);
    lv_obj_set_style_text_align(s_empty_hint, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_center(s_empty);
    refresh();
}

// Whether any session was ever seen (the empty state's hint changes), built or not.
static void model(int ev)
{
    if (ev == UI_EV_CLAUDE && g_ui.claude.n_sessions > 0) s_ever_sessions = true;
    if (ev == UI_EV_RESULT) on_result();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_CLAUDE:
    case UI_EV_ONLINE:
    case UI_EV_LAYOUT: refresh(); break;
    case UI_EV_RESULT: show_texts_refresh(); break;
    case UI_EV_TICK:
        if (s_shown && g_ui.online) tick();
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        refresh();
        break;
    case UI_EV_DESTROY:
        s_shown = false;
        for (int i = 0; i < UI_CLAUDE_SESSIONS; i++) dots_run(i, -1);
        break;
    default: break;
    }
}

const ui_page_t ui_page_claude = {
    .name = "Agents", .key = "claude", .glyph = UI_GLYPH_AGENT, .identity = UI_ID_CLAUDE,
    .setting = SET_TAB_CLAUDE, .caps = CAP_CLAUDE, .dock_rank = 8,
    .build = build, .event = event, .model = model,
};
