// The Claude view (see ui_claude_view.h): the Agents page's words and choices, without LVGL.
#include "ui_claude_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_agents.h"
#include "ui_text.h"

// ---- usage ---------------------------------------------------------------------------------
// "Resets in 2 h 9 min"; more than a day away and with the clock set, "Resets Wed 09:00".
static void reset_text(char *buf, int n, int until, time_t now, bool h24)
{
    if (until <= 0) {
        snprintf(buf, n, "%s", "Resets about now");
        return;
    }
    time_t at = now + until;
    struct tm tm;
    localtime_r(&at, &tm);
    if (until > 24 * 3600 && tm.tm_year >= 120) {
        char wd[4];
        snprintf(wd, sizeof(wd), "%s", ui_weekday(tm.tm_wday));  // "Wed"
        if (h24) {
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

// "~14:32" / "~2:32 PM" (on another day than today, "Wed ~09:00"); false when the clock isn't set.
static bool clock_time_text(char *buf, int n, int until, time_t now, bool h24)
{
    time_t at = now + until;
    struct tm tm, today;
    localtime_r(&at, &tm);
    localtime_r(&now, &today);
    if (tm.tm_year < 120) return false;
    char wd[16] = "";
    if (tm.tm_yday != today.tm_yday || tm.tm_year != today.tm_year) snprintf(wd, sizeof(wd), "%.3s ", ui_weekday(tm.tm_wday));
    if (h24) {
        snprintf(buf, n, "%s~%02d:%02d", wd, tm.tm_hour, tm.tm_min);
    } else {
        int h = tm.tm_hour % 12;
        snprintf(buf, n, "%s~%d:%02d %s", wd, h ? h : 12, tm.tm_min, tm.tm_hour < 12 ? "AM" : "PM");
    }
    return true;
}

// The forecast under a bar. `warn` when it says the window runs out first.
static void pace_text(char *buf, int n, const ui_claude_window_t *w, int since_msg, time_t now, bool h24, bool *warn)
{
    buf[0] = 0;
    *warn = false;
    if (w->pct >= 100) {
        snprintf(buf, n, "%s", "Limit reached");
        *warn = true;
    } else if (w->eta_s >= 0) {
        int eta = w->eta_s - since_msg;
        char t[40], d[24];
        *warn = true;
        if (eta < 60) snprintf(buf, n, "%s", "Runs out in under a minute");
        else if (clock_time_text(t, sizeof(t), eta, now, h24)) snprintf(buf, n, "Runs out %s", t);
        else {
            ui_duration_text(d, sizeof(d), eta, false);
            snprintf(buf, n, "Runs out in %s", d);
        }
    } else if (w->lasts) {
        snprintf(buf, n, "%s", "Lasts until reset");
    }
}

void ui_claude_window_view(const ui_claude_window_t *w, int k, bool stale, int since_msg, bool usage_known,
                           time_t now, bool h24, ui_claude_window_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->even = -1;
    v->known = w->known;
    v->stale = stale;
    if (!w->known) {
        v->dot = UI_CLAUDE_TONE_TEXT3;
        v->left_tone = UI_CLAUDE_TONE_TEXT3;
        v->pace_tone = UI_CLAUDE_TONE_TEXT3;
        snprintf(v->when, sizeof(v->when), "%s", usage_known ? "Not reported" : "");
        return;
    }
    bool warm = !stale && w->pct >= UI_USAGE_WARN, hot = !stale && w->pct >= UI_USAGE_HOT;
    v->tone = stale ? UI_CLAUDE_TONE_STALE : hot ? UI_CLAUDE_TONE_HOT : warm ? UI_CLAUDE_TONE_WARN : UI_CLAUDE_TONE_METRIC;
    v->dot = stale ? UI_CLAUDE_TONE_STALE : UI_CLAUDE_TONE_METRIC;
    v->warm = warm ? (hot ? UI_CLAUDE_TONE_HOT : UI_CLAUDE_TONE_WARN) : 0;
    v->value = w->pct;
    snprintf(v->left, sizeof(v->left), "%d%% left", 100 - w->pct);
    v->left_tone = stale ? UI_CLAUDE_TONE_TEXT3 : v->tone;
    snprintf(v->used, sizeof(v->used), "%d%% used", w->pct);
    v->used_tone = stale ? UI_CLAUDE_TONE_TEXT3 : UI_CLAUDE_TONE_TEXT;
    // How much of the window has gone by: used less than that is under an even pace. Nothing for an
    // old reading, nor for a reset further off than the window is long (not the window it seems).
    int window = k == 0 ? 5 * 3600 : 7 * 24 * 3600, left_s = w->resets_in_s - since_msg;
    if (!stale && w->resets_in_s >= 0 && left_s > 0 && left_s <= window) {
        int even = (int)(100 * (int64_t)(window - left_s) / window);
        v->even = even < 1 ? 1 : even > 99 ? 99 : even;
    }
    if (w->resets_in_s >= 0) reset_text(v->when, sizeof(v->when), w->resets_in_s - since_msg, now, h24);
    // The forecast; a grey (old) reading makes no promise either way. Only the two plan windows have one.
    bool warn = false;
    if (!stale && k <= 1) pace_text(v->pace, sizeof(v->pace), w, since_msg, now, h24, &warn);
    v->pace_tone = !warn ? UI_CLAUDE_TONE_TEXT3
                   : w->pct >= UI_USAGE_HOT || w->eta_s < 3600 ? UI_CLAUDE_TONE_HOT
                                                              : UI_CLAUDE_TONE_WARN;
}

void ui_claude_usage_view(const ui_claude_t *c, int age, bool tokens_view, ui_claude_usage_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->stale = age > UI_CLAUDE_STALE_S;
    // The one-model limit only when the plan has one (omp reports it; Claude Code doesn't).
    v->model = c->model_week.known && c->model_label[0];
    v->limits = !(c->tokens_known && tokens_view);  // the other view is the token totals
    // At the bottom: why there is nothing, or how old the reading is (or what the tokens count).
    v->note = v->limits && !c->usage_known;
    v->footer = v->limits && c->usage_known && age >= 0;
    v->tokens_note = !v->limits;
    v->footer_tone = v->stale ? UI_CLAUDE_TONE_WARN : UI_CLAUDE_TONE_TEXT3;
    if (c->usage_known && age >= 0) {
        char d[24];
        if (age < 60) snprintf(v->footer_text, sizeof(v->footer_text), "%s", "Updated just now");
        else {
            ui_duration_text(d, sizeof(d), age, true);
            snprintf(v->footer_text, sizeof(v->footer_text), "Updated %s ago", d);
        }
    }
}

// ---- tokens --------------------------------------------------------------------------------
void ui_claude_tokens_text(char *buf, int n, int64_t v)
{
    static const char UNIT[] = " KMBT";
    double d = (double)v;
    int u = 0;
    while (d >= 999.5 && u < 4) {
        d /= 1000.0;
        u++;
    }
    if (u == 0) snprintf(buf, n, "%d", (int)v);
    else if (d < 9.95) snprintf(buf, n, "%.1f%c", d, UNIT[u]);
    else snprintf(buf, n, "%.0f%c", d, UNIT[u]);
}

void ui_claude_tokens_view(const ui_claude_t *c, int view, time_t now, ui_claude_tokens_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->toggle = c->tokens_known;
    v->shown = c->tokens_known && view == 1;
    v->title = v->shown ? "TOKENS" : "CLAUDE PLAN";
    v->toggle_text = v->shown ? "Limits" : "Tokens";
    if (!v->shown) return;

    int64_t week = 0, peak = 1;
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) {
        week += c->token_days[i];
        if (c->token_days[i] > peak) peak = c->token_days[i];
    }
    ui_claude_tokens_text(v->today, sizeof(v->today), c->token_days[UI_CLAUDE_DAYS - 1]);
    ui_claude_tokens_text(v->week, sizeof(v->week), week);

    // Seven bars, the last is today; the weekday under each when the clock is set.
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) {
        int64_t d = c->token_days[i];
        int h = d > 0 ? (int)(d * UI_CLAUDE_CHART_H / peak) : 0;
        if (d > 0 && h < 4) h = 4;
        bool last = i == UI_CLAUDE_DAYS - 1;
        // A day with nothing is a thin stub, so the slot is still there.
        v->bar_h[i] = h ? h : 2;
        v->bar_tone[i] = h ? (last ? UI_CLAUDE_TONE_CLAUDE : UI_CLAUDE_TONE_PAST) : UI_CLAUDE_TONE_EMPTY;
        struct tm tm;
        time_t at = now - (time_t)(UI_CLAUDE_DAYS - 1 - i) * 86400;
        localtime_r(&at, &tm);
        if (tm.tm_year >= 120) snprintf(v->day[i], sizeof(v->day[i]), "%c", ui_weekday(tm.tm_wday)[0]);
        else if (last) snprintf(v->day[i], sizeof(v->day[i]), "%s", "now");
        else snprintf(v->day[i], sizeof(v->day[i]), "%dd", UI_CLAUDE_DAYS - 1 - i);
        v->day_tone[i] = last ? UI_CLAUDE_TONE_TEXT : UI_CLAUDE_TONE_TEXT3;
    }
    v->n_models = c->n_models < UI_CLAUDE_MODELS ? c->n_models : UI_CLAUDE_MODELS;
    if (v->n_models < 0) v->n_models = 0;
    for (int i = 0; i < v->n_models; i++) ui_claude_tokens_text(v->model_value[i], sizeof(v->model_value[i]), c->models[i].tokens);
}

// ---- sessions ------------------------------------------------------------------------------
// The tool asked for and how long it has been: "Bash · for 12 s", "4 min ago" (done); "" when
// nothing is known. The row and Home's tile both say it this way.
static void detail_text(const ui_claude_session_t *s, int st, int age, char *buf, int n)
{
    char d[24], when[48];
    when[0] = 0;
    if (age >= 0) {
        ui_duration_text(d, sizeof(d), age, true);
        if (st == UI_CLAUDE_DONE) snprintf(when, sizeof(when), "%s ago", d);
        else snprintf(when, sizeof(when), "for %s", d);
    }
    if (st == UI_CLAUDE_PERMISSION && s->detail[0]) snprintf(buf, n, when[0] ? "%s · %s" : "%s%s", s->detail, when);
    else snprintf(buf, n, "%s", when);
}

void ui_claude_row_view(const ui_claude_session_t *s, int age, bool online, bool show_pending,
                        ui_claude_row_view_t *v)
{
    static const char *const EN[UI_CLAUDE_STATE_COUNT] = {"Working", "Needs approval", "Waiting for you", "Done",
                                                          "Has a question"};
    static const uint8_t TONE[UI_CLAUDE_STATE_COUNT] = {UI_CLAUDE_TONE_ACCENT, UI_CLAUDE_TONE_WARN,
                                                        UI_CLAUDE_TONE_CLAUDE, UI_CLAUDE_TONE_OK, UI_CLAUDE_TONE_WARN};
    memset(v, 0, sizeof(*v));
    int st = s->state >= 0 && s->state < UI_CLAUDE_STATE_COUNT ? s->state : UI_CLAUDE_WORKING;
    v->label = EN[st];
    v->tone = TONE[st];
    v->blocked = ui_claude_blocked(st);
    // Waiting on a decision: the whole row turns amber and the chip is filled.
    v->chip = v->blocked ? UI_CLAUDE_CHIP_FILLED : st == UI_CLAUDE_DONE ? UI_CLAUDE_CHIP_DONE : UI_CLAUDE_CHIP_TINT;
    // Working: three dots; anything else: one.
    v->dots = st == UI_CLAUDE_WORKING ? 3 : 1;

    // The detail line, and which agent (last: it is the first thing a long line gives up).
    char buf[80];
    detail_text(s, st, age, buf, sizeof(buf));
    if (s->agent[0]) snprintf(v->detail, sizeof(v->detail), buf[0] ? "%s · %s" : "%s%s", buf, s->agent);
    else snprintf(v->detail, sizeof(v->detail), "%s", buf);
    v->detail_tone = v->blocked ? UI_CLAUDE_TONE_WARN : UI_CLAUDE_TONE_TEXT2;
    // "Show" (bring its terminal to the front), only when the companion can.
    v->show = s->can_show && s->id[0] && online;
    v->show_text = show_pending ? "..." : "Show";
}

void ui_claude_count_text(const ui_claude_t *c, bool online, char *buf, int n, bool *warn)
{
    int waiting = 0, questions = 0;
    for (int i = 0; i < c->n_sessions; i++) {
        waiting += ui_claude_blocked(c->sessions[i].state);
        questions += c->sessions[i].state == UI_CLAUDE_QUESTION;
    }
    *warn = waiting > 0;
    if (!online) buf[0] = 0;
    else if (waiting && !questions) snprintf(buf, n, "%d waiting for approval", waiting);
    else if (waiting) snprintf(buf, n, "%d waiting for an answer", waiting);
    else if (c->n_sessions) snprintf(buf, n, "%d %s", c->n_sessions, "active");
    else buf[0] = 0;
}

const char *ui_claude_empty_hint(bool ever_sessions, bool usage_known)
{
    return ever_sessions || usage_known ? "Sessions appear here while Claude Code or omp runs on your computer."
                                        : "Run bureau claude-setup or bureau omp-setup on your computer.";
}

void ui_claude_show_toast(bool ok, const char *project, const char *reason, char *buf, int n)
{
    if (ok) snprintf(buf, n, project[0] ? "Started · %s" : "Started%s", project);
    else snprintf(buf, n, reason[0] ? "Failed · %s" : "Failed%s", ui_reason_text(reason));
}

void ui_claude_tile_view(const ui_claude_session_t *s, int age, ui_claude_tile_view_t *v)
{
    memset(v, 0, sizeof(*v));
    int st = s->state >= 0 && s->state < UI_CLAUDE_STATE_COUNT ? s->state : UI_CLAUDE_WORKING;
    v->blocked = ui_claude_blocked(st);
    v->caption = s->agent[0] ? s->agent : "Agent";
    v->state = st == UI_CLAUDE_QUESTION ? "Question" : v->blocked ? "Approve?" : "Your turn";
    v->project = s->project[0] ? s->project : NULL;
    detail_text(s, st, age, v->detail, sizeof(v->detail));  // the agent is the caption
}

void ui_claude_line(const ui_claude_t *c, int tile, char *buf, int n)
{
    buf[0] = 0;
    if (tile >= 0 && tile < c->n_sessions) {
        snprintf(buf, n, "%s", ui_claude_blocked(c->sessions[tile].state) ? "Needs you" : "Your turn");
        return;
    }
    int working = 0;
    for (int i = 0; i < c->n_sessions; i++) working += c->sessions[i].state == UI_CLAUDE_WORKING;
    if (working) snprintf(buf, n, "%d working", working);
}
