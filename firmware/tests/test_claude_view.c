// The Claude view (main/ui_claude_view.c): the Agents page's words and choices, from the
// `claude` message in the model, the ages the page advanced and the time now. Tables of meters,
// forecasts, token charts and session rows, then the header, the empty hint and the toast.
// Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "ui_claude_view.h"
#include "ui_model.h"

// ui_text.c (durations, weekdays, reasons) reads its settings from the model: an empty one here.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

// Wednesday 9 December 2026, 12:00 UTC (the tests run in UTC).
static time_t noon(void)
{
    struct tm tm = {.tm_year = 126, .tm_mon = 11, .tm_mday = 9, .tm_hour = 12};
    return mktime(&tm);
}

static ui_claude_window_t win(int pct, int resets, int eta, bool lasts)
{
    ui_claude_window_t w = {.known = true, .pct = pct, .resets_in_s = resets, .eta_s = eta, .lasts = lasts};
    return w;
}

// ---- meters -----------------------------------------------------------------------------------
static void test_windows(void)
{
    const time_t T = noon();
    ui_claude_window_view_t v;
    // Unknown: never 0 %. "Not reported" only once the plan's usage is known at all.
    ui_claude_window_t none = {.known = false};
    ui_claude_window_view(&none, 0, false, 0, false, T, true, &v);
    CHECK(!v.known && v.value == 0 && v.left[0] == 0 && v.dot == UI_CLAUDE_TONE_TEXT3);
    CHECK_STR(v.when, "");
    ui_claude_window_view(&none, 2, false, 0, true, T, true, &v);
    CHECK_STR(v.when, "Not reported");

    struct {
        int pct;
        bool stale;
        uint8_t tone, warm, left_tone, used_tone;
        const char *left, *used;
    } rows[] = {
        {31, false, UI_CLAUDE_TONE_METRIC, 0, UI_CLAUDE_TONE_METRIC, UI_CLAUDE_TONE_TEXT, "69% left", "31% used"},
        {UI_USAGE_WARN, false, UI_CLAUDE_TONE_WARN, UI_CLAUDE_TONE_WARN, UI_CLAUDE_TONE_WARN, UI_CLAUDE_TONE_TEXT, "20% left", "80% used"},
        {UI_USAGE_HOT, false, UI_CLAUDE_TONE_HOT, UI_CLAUDE_TONE_HOT, UI_CLAUDE_TONE_HOT, UI_CLAUDE_TONE_TEXT, "5% left", "95% used"},
        {96, true, UI_CLAUDE_TONE_STALE, 0, UI_CLAUDE_TONE_TEXT3, UI_CLAUDE_TONE_TEXT3, "4% left", "96% used"},
        {0, false, UI_CLAUDE_TONE_METRIC, 0, UI_CLAUDE_TONE_METRIC, UI_CLAUDE_TONE_TEXT, "100% left", "0% used"},
    };
    for (size_t i = 0; i < sizeof(rows) / sizeof(rows[0]); i++) {
        ui_claude_window_t w = win(rows[i].pct, -1, -1, false);
        ui_claude_window_view(&w, 0, rows[i].stale, 0, true, T, true, &v);
        CHECK(v.known && v.value == rows[i].pct);
        CHECK(v.tone == rows[i].tone && v.warm == rows[i].warm);
        CHECK(v.left_tone == rows[i].left_tone && v.used_tone == rows[i].used_tone);
        CHECK(v.dot == (rows[i].stale ? UI_CLAUDE_TONE_STALE : UI_CLAUDE_TONE_METRIC));
        CHECK_STR(v.left, rows[i].left);
        CHECK_STR(v.used, rows[i].used);
        CHECK_STR(v.when, "");  // no reset sent
    }

    // When it resets: counted down from the message; a day away with the clock set, a weekday.
    struct {
        int resets, since;
        bool h24;
        time_t now;
        const char *when;
    } resets[] = {
        {7740, 0, true, T, "Resets in 2 h 9 min"},
        {7740, 7740, true, T, "Resets about now"},
        {7740, 9000, true, T, "Resets about now"},
        {3600, 0, true, T, "Resets in 1 h"},
        {2 * 86400, 0, true, T, "Resets Fri 12:00"},
        {2 * 86400 + 3600, 0, false, T, "Resets Fri 1:00 PM"},
        {2 * 86400 - 12 * 3600, 0, false, T, "Resets Fri 12:00 AM"},
        {2 * 86400, 0, true, 0, "Resets in 2 d"},  // the clock isn't set: a duration
    };
    for (size_t i = 0; i < sizeof(resets) / sizeof(resets[0]); i++) {
        ui_claude_window_t w = win(10, resets[i].resets, -1, false);
        ui_claude_window_view(&w, 0, false, resets[i].since, true, resets[i].now, resets[i].h24, &v);
        CHECK_STR(v.when, resets[i].when);
    }

    // The forecast: only the two plan windows, never on a grey reading.
    struct {
        int k, pct, eta, since;
        bool lasts, stale, h24;
        time_t now;
        const char *pace;
        uint8_t tone;
    } paces[] = {
        {0, 100, -1, 0, false, false, true, T, "Limit reached", UI_CLAUDE_TONE_HOT},
        {0, 50, 30, 0, false, false, true, T, "Runs out in under a minute", UI_CLAUDE_TONE_HOT},
        {0, 50, 4000, 3990, false, false, true, T, "Runs out in under a minute", UI_CLAUDE_TONE_WARN},
        {0, 50, 2 * 3600, 0, false, false, true, T, "Runs out ~14:00", UI_CLAUDE_TONE_WARN},
        {1, 50, 2 * 3600, 0, false, false, false, T, "Runs out ~2:00 PM", UI_CLAUDE_TONE_WARN},
        {1, 50, 20 * 3600, 0, false, false, true, T, "Runs out Thu ~08:00", UI_CLAUDE_TONE_WARN},
        {0, 96, 2 * 3600, 0, false, false, true, T, "Runs out ~14:00", UI_CLAUDE_TONE_HOT},
        {0, 50, 2 * 3600, 0, false, false, true, 0, "Runs out in 2 h", UI_CLAUDE_TONE_WARN},
        {0, 50, -1, 0, true, false, true, T, "Lasts until reset", UI_CLAUDE_TONE_TEXT3},
        {0, 50, -1, 0, false, false, true, T, "", UI_CLAUDE_TONE_TEXT3},
        {2, 100, 30, 0, true, false, true, T, "", UI_CLAUDE_TONE_TEXT3},  // the one-model meter
        {0, 100, 30, 0, true, true, true, T, "", UI_CLAUDE_TONE_TEXT3},   // stale
    };
    for (size_t i = 0; i < sizeof(paces) / sizeof(paces[0]); i++) {
        ui_claude_window_t w = win(paces[i].pct, -1, paces[i].eta, paces[i].lasts);
        ui_claude_window_view(&w, paces[i].k, paces[i].stale, paces[i].since, true, paces[i].now, paces[i].h24, &v);
        CHECK_STR(v.pace, paces[i].pace);
        CHECK(v.pace_tone == paces[i].tone);
    }
}

// Where an even pace would have the bar by now.
static void test_even_pace(void)
{
    static const struct { int k, resets_in_s, since; bool stale; int even; } rows[] = {
        {0, 9000, 0, false, 50},      // half of the 5 hours gone
        {0, 9000, 1800, false, 60},   // ...and half an hour since the message
        {0, 18000, 0, false, 1},      // just started
        {0, 1, 0, false, 99},
        {0, 60, 60, false, -1},       // it has reset by now
        {0, 18001, 0, false, -1},     // further off than the window is long
        {1, 302400, 0, false, 50},    // the week
        {2, 302400, 0, false, 50},
        {0, -1, 0, false, -1},        // no reset time
        {0, 9000, 0, true, -1},       // an old reading
    };
    for (unsigned i = 0; i < sizeof(rows) / sizeof(rows[0]); i++) {
        ui_claude_window_t w = {.known = true, .pct = 30, .resets_in_s = rows[i].resets_in_s, .eta_s = -1};
        ui_claude_window_view_t v;
        ui_claude_window_view(&w, rows[i].k, rows[i].stale, rows[i].since, true, 0, true, &v);
        CHECK(v.even == rows[i].even);
    }
}

static void test_usage(void)
{
    ui_claude_t c;
    memset(&c, 0, sizeof(c));
    ui_claude_usage_view_t u;
    // Nothing reported yet: the note, not a footer.
    ui_claude_usage_view(&c, -1, false, &u);
    CHECK(u.limits && u.note && !u.footer && !u.tokens_note && !u.model && !u.stale);
    CHECK_STR(u.footer_text, "");

    c.usage_known = true;
    ui_claude_usage_view(&c, 30, false, &u);
    CHECK(u.limits && !u.note && u.footer && u.footer_tone == UI_CLAUDE_TONE_TEXT3);
    CHECK_STR(u.footer_text, "Updated just now");
    ui_claude_usage_view(&c, 300, false, &u);
    CHECK_STR(u.footer_text, "Updated 5 min ago");
    ui_claude_usage_view(&c, UI_CLAUDE_STALE_S, false, &u);
    CHECK(!u.stale);
    ui_claude_usage_view(&c, UI_CLAUDE_STALE_S + 1, false, &u);
    CHECK(u.stale && u.footer_tone == UI_CLAUDE_TONE_WARN);
    CHECK_STR(u.footer_text, "Updated 15 min ago");
    // Age unknown: no footer.
    ui_claude_usage_view(&c, -1, false, &u);
    CHECK(!u.footer && !u.note);

    // The one-model meter needs both the window and its name.
    c.model_week.known = true;
    ui_claude_usage_view(&c, 30, false, &u);
    CHECK(!u.model);
    snprintf(c.model_label, sizeof(c.model_label), "%s", "Fable");
    ui_claude_usage_view(&c, 30, false, &u);
    CHECK(u.model);

    // The token view replaces the limits only once totals came.
    ui_claude_usage_view(&c, 30, true, &u);
    CHECK(u.limits);
    c.tokens_known = true;
    ui_claude_usage_view(&c, 30, true, &u);
    CHECK(!u.limits && !u.footer && !u.note && u.tokens_note);
}

// ---- tokens -----------------------------------------------------------------------------------
static void test_tokens(void)
{
    struct {
        int64_t v;
        const char *text;
    } texts[] = {
        {0, "0"}, {999, "999"}, {1000, "1.0K"}, {1234, "1.2K"}, {9949, "9.9K"}, {9950, "10K"},
        {34000, "34K"}, {999499, "999K"}, {999500, "1.0M"}, {5600000, "5.6M"}, {78000000000LL, "78B"},
        {9100000000000LL, "9.1T"}, {9100000000000000LL, "9100T"},
    };
    char b[24];
    for (size_t i = 0; i < sizeof(texts) / sizeof(texts[0]); i++) {
        ui_claude_tokens_text(b, sizeof(b), texts[i].v);
        CHECK_STR(b, texts[i].text);
    }

    ui_claude_t c;
    memset(&c, 0, sizeof(c));
    ui_claude_tokens_view_t v;
    // No totals: no pill, never a chart of zeros, whatever the pill said last.
    ui_claude_tokens_view(&c, 1, noon(), &v);
    CHECK(!v.toggle && !v.shown);
    CHECK_STR(v.title, "CLAUDE PLAN");
    CHECK_STR(v.toggle_text, "Tokens");

    c.tokens_known = true;
    ui_claude_tokens_view(&c, 0, noon(), &v);
    CHECK(v.toggle && !v.shown);
    int64_t days[UI_CLAUDE_DAYS] = {0, 0, 0, 0, 10, 500, 1000};
    memcpy(c.token_days, days, sizeof(days));
    c.n_models = 2;
    snprintf(c.models[0].name, sizeof(c.models[0].name), "%s", "Opus");
    c.models[0].tokens = 1200;
    c.models[1].tokens = 310;
    ui_claude_tokens_view(&c, 1, noon(), &v);
    CHECK(v.shown);
    CHECK_STR(v.title, "TOKENS");
    CHECK_STR(v.toggle_text, "Limits");
    CHECK_STR(v.today, "1.0K");
    CHECK_STR(v.week, "1.5K");
    // A day with nothing is a 2 px stub; a little is at least 4 px; the busiest day fills the chart.
    int heights[UI_CLAUDE_DAYS] = {2, 2, 2, 2, 4, UI_CLAUDE_CHART_H / 2, UI_CLAUDE_CHART_H};
    uint8_t tones[UI_CLAUDE_DAYS] = {UI_CLAUDE_TONE_EMPTY, UI_CLAUDE_TONE_EMPTY, UI_CLAUDE_TONE_EMPTY, UI_CLAUDE_TONE_EMPTY,
                                     UI_CLAUDE_TONE_PAST, UI_CLAUDE_TONE_PAST, UI_CLAUDE_TONE_CLAUDE};
    const char *letters[UI_CLAUDE_DAYS] = {"T", "F", "S", "S", "M", "T", "W"};  // up to Wednesday
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) {
        CHECK(v.bar_h[i] == heights[i] && v.bar_tone[i] == tones[i]);
        CHECK_STR(v.day[i], letters[i]);
        CHECK(v.day_tone[i] == (i == UI_CLAUDE_DAYS - 1 ? UI_CLAUDE_TONE_TEXT : UI_CLAUDE_TONE_TEXT3));
    }
    CHECK(v.n_models == 2);
    CHECK_STR(v.model_value[0], "1.2K");
    CHECK_STR(v.model_value[1], "310");
    // The clock not set: days counted back, the last "now".
    ui_claude_tokens_view(&c, 1, 0, &v);
    CHECK_STR(v.day[0], "6d");
    CHECK_STR(v.day[5], "1d");
    CHECK_STR(v.day[6], "now");
    // A week of nothing: seven stubs, "0".
    memset(c.token_days, 0, sizeof(c.token_days));
    c.n_models = 99;  // out of range: clamped
    ui_claude_tokens_view(&c, 1, noon(), &v);
    CHECK_STR(v.today, "0");
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) CHECK(v.bar_h[i] == 2 && v.bar_tone[i] == UI_CLAUDE_TONE_EMPTY);
    CHECK(v.n_models == UI_CLAUDE_MODELS);
}

// ---- sessions ---------------------------------------------------------------------------------
static ui_claude_session_t session(int state, const char *detail, const char *agent, int age)
{
    ui_claude_session_t s;
    memset(&s, 0, sizeof(s));
    s.state = state;
    snprintf(s.id, sizeof(s.id), "%s", "abcd1234");
    snprintf(s.project, sizeof(s.project), "%s", "bureau");
    snprintf(s.detail, sizeof(s.detail), "%s", detail);
    snprintf(s.agent, sizeof(s.agent), "%s", agent);
    s.age_s = age;
    return s;
}

static void test_rows(void)
{
    struct {
        int state;
        const char *detail, *agent;
        int age;
        const char *label, *line;
        uint8_t tone, chip;
        int dots;
    } rows[] = {
        {UI_CLAUDE_WORKING, "", "omp", 180, "Working", "for 3 min · omp", UI_CLAUDE_TONE_ACCENT, UI_CLAUDE_CHIP_TINT, 3},
        {UI_CLAUDE_PERMISSION, "Bash", "Claude Code", 12, "Needs approval", "Bash · for 12 s · Claude Code",
         UI_CLAUDE_TONE_WARN, UI_CLAUDE_CHIP_FILLED, 1},
        {UI_CLAUDE_PERMISSION, "Bash", "", -1, "Needs approval", "Bash", UI_CLAUDE_TONE_WARN, UI_CLAUDE_CHIP_FILLED, 1},
        {UI_CLAUDE_INPUT, "Bash", "", 7200, "Waiting for you", "for 2 h", UI_CLAUDE_TONE_CLAUDE, UI_CLAUDE_CHIP_TINT, 1},
        {UI_CLAUDE_DONE, "", "Claude Code", 90000, "Done", "1 d ago · Claude Code", UI_CLAUDE_TONE_OK, UI_CLAUDE_CHIP_DONE, 1},
        {UI_CLAUDE_QUESTION, "", "", -1, "Has a question", "", UI_CLAUDE_TONE_WARN, UI_CLAUDE_CHIP_FILLED, 1},
        {UI_CLAUDE_WORKING, "", "", -1, "Working", "", UI_CLAUDE_TONE_ACCENT, UI_CLAUDE_CHIP_TINT, 3},
        {UI_CLAUDE_STATE_COUNT, "", "", -1, "Working", "", UI_CLAUDE_TONE_ACCENT, UI_CLAUDE_CHIP_TINT, 3},  // out of range
    };
    ui_claude_row_view_t v;
    for (size_t i = 0; i < sizeof(rows) / sizeof(rows[0]); i++) {
        ui_claude_session_t s = session(rows[i].state, rows[i].detail, rows[i].agent, rows[i].age);
        ui_claude_row_view(&s, rows[i].age, true, false, &v);
        CHECK_STR(v.label, rows[i].label);
        CHECK_STR(v.detail, rows[i].line);
        CHECK(v.tone == rows[i].tone && v.chip == rows[i].chip && v.dots == rows[i].dots);
        bool blocked = rows[i].chip == UI_CLAUDE_CHIP_FILLED;
        CHECK(v.blocked == blocked);
        CHECK(v.detail_tone == (blocked ? UI_CLAUDE_TONE_WARN : UI_CLAUDE_TONE_TEXT2));
    }

    // "Show": the companion can find its terminal, the id was kept whole, and it is online.
    ui_claude_session_t s = session(UI_CLAUDE_WORKING, "", "", -1);
    ui_claude_row_view(&s, -1, true, false, &v);
    CHECK(!v.show);
    s.can_show = true;
    ui_claude_row_view(&s, -1, true, false, &v);
    CHECK(v.show);
    CHECK_STR(v.show_text, "Show");
    ui_claude_row_view(&s, -1, true, true, &v);
    CHECK_STR(v.show_text, "...");
    ui_claude_row_view(&s, -1, false, false, &v);
    CHECK(!v.show);
    s.id[0] = 0;
    ui_claude_row_view(&s, -1, true, false, &v);
    CHECK(!v.show);
}

static void test_header(void)
{
    ui_claude_t c;
    memset(&c, 0, sizeof(c));
    char b[48];
    bool warn;
    ui_claude_count_text(&c, true, b, sizeof(b), &warn);
    CHECK_STR(b, "");
    CHECK(!warn);
    c.n_sessions = 2;
    c.sessions[0].state = UI_CLAUDE_WORKING;
    c.sessions[1].state = UI_CLAUDE_DONE;
    ui_claude_count_text(&c, true, b, sizeof(b), &warn);
    CHECK_STR(b, "2 active");
    CHECK(!warn);
    c.sessions[1].state = UI_CLAUDE_PERMISSION;
    ui_claude_count_text(&c, true, b, sizeof(b), &warn);
    CHECK_STR(b, "1 waiting for approval");
    CHECK(warn);
    c.sessions[0].state = UI_CLAUDE_QUESTION;
    ui_claude_count_text(&c, true, b, sizeof(b), &warn);
    CHECK_STR(b, "2 waiting for an answer");
    ui_claude_count_text(&c, false, b, sizeof(b), &warn);
    CHECK_STR(b, "");

    CHECK_STR(ui_claude_empty_hint(false, false), "Run bureau claude-setup or bureau omp-setup on your computer.");
    CHECK_STR(ui_claude_empty_hint(true, false), "Sessions appear here while Claude Code or omp runs on your computer.");
    CHECK_STR(ui_claude_empty_hint(false, true), "Sessions appear here while Claude Code or omp runs on your computer.");

    char t[80];
    ui_claude_show_toast(true, "bureau", "", t, sizeof(t));
    CHECK_STR(t, "Started · bureau");
    ui_claude_show_toast(true, "", "", t, sizeof(t));
    CHECK_STR(t, "Started");
    ui_claude_show_toast(false, "bureau", "no window", t, sizeof(t));
    CHECK_STR(t, "Failed · no window");
    ui_claude_show_toast(false, "bureau", "", t, sizeof(t));
    CHECK_STR(t, "Failed");
}

// Home's agents tile: the row's detail without the agent (the caption names it), and its words.
static void test_tile(void)
{
    ui_claude_tile_view_t t;
    ui_claude_row_view_t r;
    ui_claude_session_t s = session(UI_CLAUDE_PERMISSION, "Bash", "omp", 12);
    ui_claude_tile_view(&s, 12, &t);
    ui_claude_row_view(&s, 12, true, false, &r);
    CHECK(t.blocked);
    CHECK_STR(t.caption, "omp");
    CHECK_STR(t.state, "Approve?");
    CHECK_STR(t.project, "bureau");
    CHECK_STR(t.detail, "Bash \xC2\xB7 for 12 s");
    CHECK_STR(r.detail, "Bash \xC2\xB7 for 12 s \xC2\xB7 omp");  // the same words, and the agent
    s = session(UI_CLAUDE_QUESTION, "", "", -1);
    s.project[0] = 0;
    ui_claude_tile_view(&s, -1, &t);
    CHECK(t.blocked && t.project == NULL);
    CHECK_STR(t.caption, "Agent");
    CHECK_STR(t.state, "Question");
    CHECK_STR(t.detail, "");
    s = session(UI_CLAUDE_INPUT, "Bash", "", 300);
    ui_claude_tile_view(&s, 300, &t);
    ui_claude_row_view(&s, 300, true, false, &r);
    CHECK(!t.blocked);
    CHECK_STR(t.state, "Your turn");
    CHECK_STR(t.detail, "for 5 min");
    CHECK_STR(t.detail, r.detail);

    // "All apps": the tile's "Needs you", then who is working, then the tile's "Your turn".
    ui_claude_t c;
    memset(&c, 0, sizeof(c));
    char b[32];
    ui_claude_line(&c, -1, b, sizeof(b));
    CHECK_STR(b, "");
    c.n_sessions = 3;
    c.sessions[0] = session(UI_CLAUDE_WORKING, "", "", 1);
    c.sessions[1] = session(UI_CLAUDE_WORKING, "", "", 1);
    c.sessions[2] = session(UI_CLAUDE_INPUT, "", "", 1);
    ui_claude_line(&c, -1, b, sizeof(b));
    CHECK_STR(b, "2 working");
    ui_claude_line(&c, 2, b, sizeof(b));
    CHECK_STR(b, "2 working");  // one finished turn, two working: the working ones
    c.sessions[0].state = c.sessions[1].state = UI_CLAUDE_INPUT;
    ui_claude_line(&c, 2, b, sizeof(b));
    CHECK_STR(b, "Your turn");  // none working: Home's tile's words
    c.sessions[0].state = UI_CLAUDE_WORKING;
    c.sessions[2].state = UI_CLAUDE_PERMISSION;
    ui_claude_line(&c, 2, b, sizeof(b));
    CHECK_STR(b, "Needs you");
}

int main(void)
{
    setenv("TZ", "UTC0", 1);
    tzset();
    test_windows();
    test_even_pace();
    test_usage();
    test_tokens();
    test_rows();
    test_header();
    test_tile();
    printf("test_claude_view: %d checks passed\n", checks);
    return 0;
}
