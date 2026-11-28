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
// how old it is. Ages (in a state, since the reading, until a reset) advance between messages.
//
// The board only shows state: it cannot answer a permission prompt or a question. A
// session that waits for one is tinted amber here, gets a dot on the app, a line on Home and on
// Standby, and a toast when it starts waiting (ui.c).
//
// Every object is built once; messages only change texts, colours and visibility.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_internal.h"

#define USAGE_W    320
#define METER_H    60   // name and what is left / when it resets and what is used / the bar
#define METER_PAD  6    // around a meter, for its warm background when the window runs low
#define BAR_H      10
#define ROW_H    80
#define ROW_GAP  6
#define CHIP_DOT 6
#define STALE_S  (15 * 60)

static lv_obj_t *s_offline, *s_main, *s_count, *s_usage_footer, *s_usage_note, *s_list_title, *s_empty,
    *s_empty_hint;
static struct {
    lv_obj_t *box, *dot, *name, *left, *when, *used, *bar;
} s_win[3];  // current session (5 h), weekly (all models), weekly (one model)
static lv_obj_t *s_week_title;
static struct {
    lv_obj_t *row, *name, *detail, *chip, *dot[3], *chip_text;
    int anim_state;  // what the chip's dots are doing: -1 still, else the state they animate for
} s_row[UI_CLAUDE_SESSIONS];
static bool s_shown, s_ever_sessions;

// ---- usage ---------------------------------------------------------------------------------
// Laid out like Claude's own usage screen: "Current session", then the weekly limits for all
// models and, when the plan has one, a model's own; each with what is used and when it resets,
// plus what is left. Coloured like System's gauges: each meter its own colour, amber / red and a
// warm background as it runs low.
static const ui_claude_window_t *window_of(const ui_claude_t *c, int k)
{
    return k == 0 ? &c->five_hour : k == 1 ? &c->seven_day : &c->model_week;
}

// "Resets in 2 h 9 min"; more than a day away and with the clock set, "Resets Wed 09:00".
static void reset_text(char *buf, int n, int until)
{
    if (until <= 0) {
        snprintf(buf, n, "%s", "Resets about now");
        return;
    }
    time_t at = time(NULL) + until;
    struct tm tm;
    localtime_r(&at, &tm);
    if (until > 24 * 3600 && tm.tm_year >= 120) {
        char wd[4];
        snprintf(wd, sizeof(wd), "%s", ui_weekday(tm.tm_wday));  // "Wed"
        if (g_ui.set.on[SET_CLOCK_24H]) {
            snprintf(buf, n, "Resets %s %02d:%02d", wd, tm.tm_hour, tm.tm_min);
        } else {
            int h = tm.tm_hour % 12;
            snprintf(buf, n, "Resets %s %d:%02d %s", wd, h ? h : 12, tm.tm_min, tm.tm_hour < 12 ? "AM" : "PM");
        }
        return;
    }
    char d[24];
    ui_duration_text(d, sizeof(d), until, false);
    snprintf(buf, n, "Resets in %s", d);
}

static void window_refresh(int k, const ui_claude_window_t *w, bool stale, int since_msg)
{
    char buf[48];
    uint32_t base = TK.metric[k];
    if (!w->known) {
        lv_bar_set_value(s_win[k].bar, 0, LV_ANIM_OFF);
        lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(TK.surface2), LV_PART_MAIN);
        ui_bg(s_win[k].dot, TK.text3);
        lv_obj_set_style_bg_opa(s_win[k].box, LV_OPA_TRANSP, 0);
        ui_value_text(s_win[k].left, NULL, TK.text3);
        lv_label_set_text(s_win[k].when, g_ui.claude.usage_known ? "Not reported" : "");
        lv_label_set_text(s_win[k].used, "");
        return;
    }
    bool warm = !stale && w->pct >= UI_USAGE_WARN, hot = !stale && w->pct >= UI_USAGE_HOT;
    uint32_t c = stale ? TK.stale : hot ? TK.hot : warm ? TK.warn : base;
    ui_bg(s_win[k].dot, stale ? TK.stale : base);
    lv_obj_set_style_bg_opa(s_win[k].box, warm ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    if (warm) ui_bg(s_win[k].box, ui_mix(hot ? TK.hot : TK.warn, TK.surface, TK.dark ? 10 : 7));
    lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(c), LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(s_win[k].bar, UI_HEX(stale ? TK.surface2 : ui_mix(c, TK.surface, TK.dark ? 22 : 16)),
                              LV_PART_MAIN);
    lv_bar_set_value(s_win[k].bar, w->pct, ANIM ? LV_ANIM_ON : LV_ANIM_OFF);
    snprintf(buf, sizeof(buf), "%d%% left", 100 - w->pct);
    ui_value_text(s_win[k].left, buf, stale ? TK.text3 : c);
    snprintf(buf, sizeof(buf), "%d%% used", w->pct);
    lv_label_set_text(s_win[k].used, buf);
    ui_text_color(s_win[k].used, stale ? TK.text3 : TK.text);
    if (w->resets_in_s < 0) buf[0] = 0;
    else reset_text(buf, sizeof(buf), w->resets_in_s - since_msg);
    lv_label_set_text(s_win[k].when, buf);
}

static void usage_refresh(void)
{
    const ui_claude_t *c = &g_ui.claude;
    int age = c->usage_known ? ui_claude_age(c->age_s) : -1;
    bool stale = age > STALE_S;
    int since_msg = (int)(lv_tick_elaps(g_ui.claude_tick) / 1000);
    for (int k = 0; k < 3; k++) window_refresh(k, window_of(c, k), stale, since_msg);
    // The one-model limit only when the plan has one (omp reports it; Claude Code doesn't).
    bool model = c->model_week.known && c->model_label[0];
    ui_show(s_win[2].box, model);
    if (model) lv_label_set_text(s_win[2].name, c->model_label);

    // At the bottom: why there is nothing, or how old the reading is.
    ui_show(s_usage_note, !c->usage_known);
    ui_show(s_usage_footer, c->usage_known && age >= 0);
    if (c->usage_known && age >= 0) {
        char d[24], buf[64];
        if (age < 60) snprintf(buf, sizeof(buf), "%s", "Updated just now");
        else {
            ui_duration_text(d, sizeof(d), age, true);
            snprintf(buf, sizeof(buf), "Updated %s ago", d);
        }
        lv_label_set_text(s_usage_footer, buf);
        ui_text_color(s_usage_footer, stale ? TK.warn : TK.text3);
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
        lv_anim_set_duration(&a, 420);
        lv_anim_set_playback_duration(&a, 420);
        lv_anim_set_repeat_delay(&a, 420);  // one full cycle is 3 x 420 ms: the dots go one after another
        lv_anim_set_delay(&a, k * 280);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_set_early_apply(&a, true);
        lv_anim_start(&a);
    }
}

static void row_refresh(int i)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    int st = s->state;
    static const char *const EN[UI_CLAUDE_STATE_COUNT] = {"Working", "Needs approval", "Waiting for you", "Done",
                                                          "Has a question"};
    const uint32_t col[UI_CLAUDE_STATE_COUNT] = {TK.accent, TK.warn, TK.id[UI_ID_CLAUDE], TK.ok, TK.warn};
    uint32_t c = col[st];
    bool perm = ui_claude_blocked(st);

    // Waiting on a decision: the whole row turns amber and the chip is filled.
    lv_obj_set_style_bg_opa(s_row[i].row, perm ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    ui_bg(s_row[i].row, ui_mix(TK.warn, TK.surface, TK.dark ? 14 : 11));
    ui_bg(s_row[i].chip, perm ? c : st == UI_CLAUDE_DONE ? TK.surface2 : ui_mix(c, TK.surface, TK.dark ? 18 : 13));
    uint32_t chip_fg = perm ? ui_ink_on(c) : st == UI_CLAUDE_DONE ? TK.text2 : c;
    ui_text_color(s_row[i].chip_text, chip_fg);
    lv_label_set_text(s_row[i].chip_text, EN[st]);
    // Working: three dots; anything else: one.
    for (int k = 0; k < 3; k++) {
        ui_bg(s_row[i].dot[k], perm ? chip_fg : c);
        ui_show(s_row[i].dot[k], k == 0 || st == UI_CLAUDE_WORKING);
    }

    if (s->project[0]) ui_value_text(s_row[i].name, s->project, TK.text);
    else ui_value_text(s_row[i].name, NULL, TK.text);

    // The detail line: the tool asked for, how long it has been, and which agent (last: it is
    // the first thing a long line gives up).
    char d[24], when[48], buf[80], line[112];
    int age = ui_claude_age(s->age_s);
    when[0] = 0;
    if (age >= 0) {
        ui_duration_text(d, sizeof(d), age, true);
        if (st == UI_CLAUDE_DONE) snprintf(when, sizeof(when), "%s ago", d);
        else snprintf(when, sizeof(when), "for %s", d);
    }
    if (st == UI_CLAUDE_PERMISSION && s->detail[0]) snprintf(buf, sizeof(buf), when[0] ? "%s · %s" : "%s%s", s->detail, when);
    else snprintf(buf, sizeof(buf), "%s", when);
    if (s->agent[0]) snprintf(line, sizeof(line), buf[0] ? "%s · %s" : "%s%s", buf, s->agent);
    else snprintf(line, sizeof(line), "%s", buf);
    // Nothing known for the line: leave it out and centre the name, rather than a second "—".
    lv_label_set_text(s_row[i].detail, line);
    ui_text_color(s_row[i].detail, perm ? TK.warn : TK.text2);
    lv_obj_set_y(s_row[i].name, line[0] ? 12 : (ROW_H - lv_font_get_line_height(FT.heading)) / 2);
    // The texts take the room the chip leaves.
    const char *label = EN[st];
    int chip_w = 2 * 12 + UI_SP_S + (st == UI_CLAUDE_WORKING ? 3 * CHIP_DOT + 2 * 3 : CHIP_DOT) +
                 lv_text_get_width(label, strlen(label), FT.caption, 0);
    lv_obj_set_style_pad_right(s_row[i].name, chip_w + UI_SP_L, 0);
    lv_obj_set_style_pad_right(s_row[i].detail, chip_w + UI_SP_L, 0);
    dots_run(i, st);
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
    lv_label_set_text(s_empty_hint, s_ever_sessions || c->usage_known
                                        ? "Sessions appear here while Claude Code or omp runs on your computer."
                                        : "Run bureau claude-setup or bureau omp-setup on your computer.");
    // Header: how many sessions, and how many wait on you.
    int waiting = 0, questions = 0;
    for (int i = 0; i < c->n_sessions; i++) {
        waiting += ui_claude_blocked(c->sessions[i].state);
        questions += c->sessions[i].state == UI_CLAUDE_QUESTION;
    }
    char buf[48];
    if (waiting && !questions) snprintf(buf, sizeof(buf), "%d waiting for approval", waiting);
    else if (waiting) snprintf(buf, sizeof(buf), "%d waiting for an answer", waiting);
    else if (c->n_sessions) snprintf(buf, sizeof(buf), "%d %s", c->n_sessions, "active");
    else buf[0] = 0;
    lv_label_set_text(s_count, g_ui.online ? buf : "");
    ui_text_color(s_count, waiting ? TK.warn : TK.text2);
}

static void refresh(void)
{
    ui_show(s_offline, !g_ui.online);
    ui_show(s_main, g_ui.online);
    usage_refresh();
    sessions_refresh();
}

// Ages only: once a second while the page is open.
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
    lv_obj_set_size(box, w + 2 * METER_PAD, METER_H + 2 * METER_PAD);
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

    // Name and detail on the left; row_refresh leaves the chip its room.
    s_row[i].name = ui_label(row, FT.heading, TK.text, "");
    lv_obj_set_pos(s_row[i].name, 0, 12);
    ui_one_line(s_row[i].name, LV_PCT(100));
    s_row[i].detail = ui_label(row, FT.label, TK.text2, "");
    lv_obj_set_pos(s_row[i].detail, 0, 42);
    ui_one_line(s_row[i].detail, LV_PCT(100));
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
    ui_section(u, "CLAUDE PLAN", TK.text2);
    window_build(u, 0, 38);
    s_week_title = ui_section(u, "WEEKLY LIMITS", TK.text2);
    lv_obj_set_pos(s_week_title, 0, 122);
    window_build(u, 1, 154);
    window_build(u, 2, 236);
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
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_CLAUDE:
    case UI_EV_ONLINE:
    case UI_EV_LAYOUT: refresh(); break;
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

static bool available(void) { return g_ui.set.on[SET_TAB_CLAUDE] && (g_ui.caps & CAP_CLAUDE); }

const ui_page_t ui_page_claude = {
    .name = "Agents", .glyph = UI_GLYPH_AGENT, .identity = UI_ID_CLAUDE,
    .build = build, .event = event, .model = model, .available = available,
};
