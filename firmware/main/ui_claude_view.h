// The Claude view: how the Agents page reads, worked out from the `claude` message in the model.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_claude_view.c). Given Claude's
// usage, token totals and sessions, with the ages the page advanced and the time now, it answers
// with words and choices: each meter's texts, value and tone, the forecast under it, the token
// chart's bars and day letters, each session row's chip, detail line and Show button, the
// header's count and the empty state's hint. ui_claude.c only paints the answer (the tones
// become theme colours there).
#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <time.h>

#include "ui_types.h"

// Plan usage: a window nearly used up is a warning, not yet an emergency at 92 (System's loads).
#define UI_USAGE_WARN 80
#define UI_USAGE_HOT  95
// A reading older than this turns grey and says how old it is.
#define UI_CLAUDE_STALE_S (15 * 60)
// The token chart's height: a bar's height is its day's share of the busiest day's.
#define UI_CLAUDE_CHART_H 96

// The tone of a text, a dot or a bar. The page turns it into a theme colour.
enum {
    UI_CLAUDE_TONE_TEXT,
    UI_CLAUDE_TONE_TEXT2,
    UI_CLAUDE_TONE_TEXT3,
    UI_CLAUDE_TONE_METRIC,  // the meter's own colour (TK.metric[k])
    UI_CLAUDE_TONE_STALE,
    UI_CLAUDE_TONE_WARN,
    UI_CLAUDE_TONE_HOT,
    UI_CLAUDE_TONE_OK,
    UI_CLAUDE_TONE_ACCENT,
    UI_CLAUDE_TONE_CLAUDE,  // Claude's identity colour
    UI_CLAUDE_TONE_PAST,    // the identity colour softened: a past day's bar
    UI_CLAUDE_TONE_EMPTY,   // a day with nothing: a stub in the track's colour
};

// One meter (k: 0 current session, 1 weekly all models, 2 weekly one model).
typedef struct {
    bool known;         // false: "—", an empty bar, "Not reported" once usage is known
    int value;          // the bar, 0-100 (0 when unknown)
    int even;           // where an even pace would have the bar by now, 1-99: a mark on it; -1 none
    uint8_t tone;       // the bar and what is left: METRIC, STALE, WARN or HOT
    uint8_t dot;        // METRIC or STALE (TEXT3 when unknown)
    uint8_t warm;       // 0, or WARN / HOT: a warm background, the window runs low
    bool stale;         // grey: the bar's track plain, no forecast
    char left[24];      // "31% left"; "" when unknown
    uint8_t left_tone;  // TEXT3 when stale, else `tone`
    char used[24];      // "69% used"
    uint8_t used_tone;  // TEXT3 when stale, else TEXT
    char when[80];      // "Resets in 2 h 9 min", "Resets Wed 09:00", "Not reported"; or ""
    char pace[80];      // "Runs out ~14:32", "Lasts until reset", "Limit reached"; or ""
    uint8_t pace_tone;  // TEXT3, WARN or HOT
} ui_claude_window_view_t;

// Meter k showing window `w`. `stale`: the reading is old; `since_msg`: seconds since the message
// (the reset and the forecast count down from it); `now` and `h24` word clock times.
void ui_claude_window_view(const ui_claude_window_t *w, int k, bool stale, int since_msg, bool usage_known,
                           time_t now, bool h24, ui_claude_window_view_t *v);

// The plan card: which parts show, and the line at its bottom.
typedef struct {
    bool stale;            // the reading is older than UI_CLAUDE_STALE_S
    bool limits;           // the meters show (else the token totals)
    bool model;            // the one-model meter shows (the plan has one: omp reports it)
    bool note;             // "Shows once omp or Claude Code reports your plan."
    bool footer;           // "Updated ... ago"
    bool tokens_note;      // what the tokens count, in the footer's place
    char footer_text[64];
    uint8_t footer_tone;   // WARN when stale, else TEXT3
} ui_claude_usage_view_t;

// `age`: the usage reading's age (-1 unknown); `tokens_view`: the token totals are switched on.
void ui_claude_usage_view(const ui_claude_t *c, int age, bool tokens_view, ui_claude_usage_view_t *v);

// The token totals: the pill, the two numbers, seven bars (the last is today) and the top models.
typedef struct {
    bool toggle;                         // the pill (only once `tokens` came)
    bool shown;                          // the token view shows (else the limits)
    const char *title, *toggle_text;     // "TOKENS" / "CLAUDE PLAN", "Limits" / "Tokens"
    char today[24], week[24];
    int bar_h[UI_CLAUDE_DAYS];           // drawn height: a day with nothing is a 2 px stub
    uint8_t bar_tone[UI_CLAUDE_DAYS];    // CLAUDE (today), PAST, EMPTY
    char day[UI_CLAUDE_DAYS][8];         // "M" (the weekday, clock set), else "now" / "3d"
    uint8_t day_tone[UI_CLAUDE_DAYS];    // TEXT today, TEXT3 before
    int n_models;
    char model_value[UI_CLAUDE_MODELS][24];
} ui_claude_tokens_view_t;

// `view`: what the pill last chose (1 the tokens); without totals it is the limits.
void ui_claude_tokens_view(const ui_claude_t *c, int view, time_t now, ui_claude_tokens_view_t *v);
// 999 / 1.2K / 34K / 5.6M / 78B / 9.1T: always short enough for a 140 px column.
void ui_claude_tokens_text(char *buf, int n, int64_t v);

// The chip on a session row.
enum {
    UI_CLAUDE_CHIP_TINT,    // the state's colour, softened; text in the colour
    UI_CLAUDE_CHIP_FILLED,  // waiting on a decision: filled with the colour, ink on it
    UI_CLAUDE_CHIP_DONE,    // plain track, secondary text
};

typedef struct {
    const char *label;  // "Working", "Needs approval", "Waiting for you", "Done", "Has a question"
    uint8_t tone;       // ACCENT, WARN, CLAUDE, OK
    bool blocked;       // waits on a permission or a question: the row turns amber
    uint8_t chip;       // UI_CLAUDE_CHIP_*
    int dots;           // 3 (working) or 1
    char detail[112];   // "Bash · for 12 s · Claude"; "" when nothing is known
    uint8_t detail_tone;  // WARN when blocked, else TEXT2
    bool show;          // the "Show" button (the companion can bring its terminal up)
    const char *show_text;  // "Show", or "..." while one waits for its answer
} ui_claude_row_view_t;

// Session `s`, in its state for `age` seconds (-1 unknown); `show_pending`: a Show for it waits.
void ui_claude_row_view(const ui_claude_session_t *s, int age, bool online, bool show_pending,
                        ui_claude_row_view_t *v);

// The header: "2 active", "1 waiting for approval", "1 waiting for an answer"; "" offline or
// with none. *warn: some wait on the user.
void ui_claude_count_text(const ui_claude_t *c, bool online, char *buf, int n, bool *warn);
// The empty state's hint: before anything was ever seen, the hooks are likely not installed.
const char *ui_claude_empty_hint(bool ever_sessions, bool usage_known);
// The toast for a Show's answer: "Started · bureau", "Failed · <reason>".
void ui_claude_show_toast(bool ok, const char *project, const char *reason, char *buf, int n);

// Home's agents tile for session `s`, waiting `age` seconds (-1 unknown).
typedef struct {
    const char *caption;  // which AI tool waits ("omp"), else "Agent"
    const char *state;    // "Approve?", "Question", "Your turn"
    bool blocked;         // a prompt or a question: warn colour, the dot pulses
    const char *project;  // NULL when unknown (a dash)
    char detail[80];      // the row's detail line without the agent: "Bash · for 12 s"
} ui_claude_tile_view_t;
void ui_claude_tile_view(const ui_claude_session_t *s, int age, ui_claude_tile_view_t *v);
// "All apps", as before: "Needs you" when Home's tile (`tile`: ui_summary_agents_tile(), -1 none)
// shows a prompt or a question, else "2 working" while any work, else the tile's "Your turn", or "".
void ui_claude_line(const ui_claude_t *c, int tile, char *buf, int n);
