// Tests for the words and numbers the screen shows (main/ui_text.c) and for the attention
// rules of the AI agent sessions (main/ui_agents.c): both have no LVGL and read the model's
// clock (ui_model_now), which this file drives. Run by build.sh.
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "ui_age.h"
#include "ui_agents.h"
#include "ui.h"
#include "ui_model.h"
#include "ui_text.h"
#include "ui_transit_view.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the seam -------------------------------------------------------------------------------
static uint32_t s_now = 1000;
static bool s_avail[UI_TAB_COUNT];
uint32_t ui_model_now(void) { return s_now; }
void ui_model_stored(int kind) { (void)kind; }
void hub_session_send_action(const char *kind, const char *id) { (void)kind; (void)id; }  // ui_actions.c
bool ui_tab_available(int tab) { return tab >= 0 && tab < UI_TAB_COUNT && s_avail[tab]; }

static uint32_t s_session = 1;  // hub_session_number(): the one that is signed in

static void reset(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    settings_defaults(&g_ui.set);
    g_ui.online = true;
    s_now = 1000;
    for (int i = 0; i < UI_TAB_COUNT; i++) s_avail[i] = true;
}

static struct tm at(int year, int hour, int min, int wday)
{
    struct tm tm;
    memset(&tm, 0, sizeof(tm));
    tm.tm_year = year - 1900;
    tm.tm_hour = hour;
    tm.tm_min = min;
    tm.tm_wday = wday;
    return tm;
}

// ---- formatters -------------------------------------------------------------------------------
static void test_text(void)
{
    reset();
    char b[32];
    ui_thousands(0, b, sizeof(b));
    CHECK(strcmp(b, "0") == 0);
    ui_thousands(999, b, sizeof(b));
    CHECK(strcmp(b, "999") == 0);
    ui_thousands(1284, b, sizeof(b));
    CHECK(strcmp(b, "1,284") == 0);
    ui_thousands(-1234567, b, sizeof(b));
    CHECK(strcmp(b, "-1,234,567") == 0);
    char tiny[4];
    ui_thousands(1234567, tiny, sizeof(tiny));  // truncated, never overflows, always terminated
    CHECK(strlen(tiny) <= 3);

    const char *u;
    ui_rate_text(0, b, sizeof(b), &u);
    CHECK(strcmp(b, "0") == 0 && strcmp(u, "kb/s") == 0);
    ui_rate_text(-5, b, sizeof(b), &u);
    CHECK(strcmp(b, "0") == 0);
    ui_rate_text(NAN, b, sizeof(b), &u);
    CHECK(strcmp(b, "0") == 0 && strcmp(u, "kb/s") == 0);
    ui_rate_text(999.4f, b, sizeof(b), &u);
    CHECK(strcmp(b, "999") == 0 && strcmp(u, "kb/s") == 0);
    ui_rate_text(2300, b, sizeof(b), &u);
    CHECK(strcmp(b, "2.3") == 0 && strcmp(u, "Mb/s") == 0);
    ui_rate_text(250000, b, sizeof(b), &u);
    CHECK(strcmp(b, "250") == 0 && strcmp(u, "Mb/s") == 0);
    ui_rate_text(5e6f, b, sizeof(b), &u);
    CHECK(strcmp(b, "5.0") == 0 && strcmp(u, "Gb/s") == 0);
    ui_rate_text(1e12f, b, sizeof(b), &u);
    CHECK(strcmp(b, "999.0") == 0 && strcmp(u, "Gb/s") == 0);

    ui_duration_text(b, sizeof(b), -3, false);
    CHECK(strcmp(b, "0 s") == 0);
    ui_duration_text(b, sizeof(b), 59, false);
    CHECK(strcmp(b, "59 s") == 0);
    ui_duration_text(b, sizeof(b), 180, false);
    CHECK(strcmp(b, "3 min") == 0);
    ui_duration_text(b, sizeof(b), 7800, false);
    CHECK(strcmp(b, "2 h 10 min") == 0);
    ui_duration_text(b, sizeof(b), 7800, true);
    CHECK(strcmp(b, "2 h") == 0);
    ui_duration_text(b, sizeof(b), 7200, false);
    CHECK(strcmp(b, "2 h") == 0);
    ui_duration_text(b, sizeof(b), 3 * 86400 + 4 * 3600, false);
    CHECK(strcmp(b, "3 d 4 h") == 0);
    ui_duration_text(b, sizeof(b), 3 * 86400 + 4 * 3600, true);
    CHECK(strcmp(b, "3 d") == 0);

    // The clock: 12 h without AM/PM, 24 h padded, "--:--" until it is set.
    struct tm t = at(2026, 21, 5, 2);
    CHECK(ui_clock_format(b, sizeof(b), &t, true) && strcmp(b, "21:05") == 0);
    CHECK(ui_clock_format(b, sizeof(b), &t, false) && strcmp(b, "9:05") == 0);
    t = at(2026, 0, 7, 2);
    CHECK(ui_clock_format(b, sizeof(b), &t, false) && strcmp(b, "12:07") == 0);
    CHECK(ui_clock_format(b, sizeof(b), &t, true) && strcmp(b, "00:07") == 0);
    t = at(1970, 9, 41, 4);
    CHECK(!ui_clock_format(b, sizeof(b), &t, true) && strcmp(b, "--:--") == 0);

    // Night hours (menuconfig: 23 to 7 in the host build) span midnight; mornings are 6 to 10.
    CHECK(ui_night_hour(23) && ui_night_hour(0) && ui_night_hour(6) && !ui_night_hour(7) && !ui_night_hour(22));
    CHECK(!ui_morning_hour(5) && ui_morning_hour(6) && ui_morning_hour(9) && !ui_morning_hour(10));
    g_ui.set.num[SETN_MORNING_START] = 8;
    g_ui.set.num[SETN_MORNING_END] = 12;
    CHECK(!ui_morning_hour(7) && ui_morning_hour(8) && ui_morning_hour(11) && !ui_morning_hour(12));
    settings_defaults(&g_ui.set);

    // When the night next starts or ends: on the hour, across midnight; 0 before the clock is set.
    struct { int h, m, day, to_h; } next[] = {{23, 0, 1, 7}, {23, 59, 1, 7}, {0, 5, 0, 7}, {6, 59, 0, 7}, {7, 0, 0, 23}, {14, 30, 0, 23}};
    for (size_t i = 0; i < sizeof(next) / sizeof(next[0]); i++) {
        struct tm a = {.tm_year = 126, .tm_mon = 11, .tm_mday = 31, .tm_hour = next[i].h, .tm_min = next[i].m, .tm_sec = 12, .tm_isdst = -1};
        struct tm z = {.tm_year = 126, .tm_mon = 11, .tm_mday = 31 + next[i].day, .tm_hour = next[i].to_h, .tm_isdst = -1};
        CHECK(ui_night_next_change(mktime(&a)) == mktime(&z));
    }
    CHECK(ui_night_next_change(1000) == 0);

    // Greetings by the time of day, with a little personality at a few moments of the week.
    t = at(2026, 3, 0, 3);
    CHECK(strcmp(ui_greeting(&t), "Still up?") == 0);
    t = at(2026, 9, 0, 1);
    CHECK(strcmp(ui_greeting(&t), "New week, let's go") == 0);
    t = at(2026, 9, 0, 3);
    CHECK(strcmp(ui_greeting(&t), "Good morning") == 0);
    t = at(2026, 15, 0, 5);
    CHECK(strcmp(ui_greeting(&t), "Happy Friday") == 0);
    t = at(2026, 10, 0, 6);
    CHECK(strcmp(ui_greeting(&t), "Happy weekend") == 0);
    t = at(2026, 14, 0, 2);
    CHECK(strcmp(ui_greeting(&t), "Good afternoon") == 0);
    t = at(2026, 19, 0, 2);
    CHECK(strcmp(ui_greeting(&t), "Good evening") == 0);
    t = at(2026, 23, 0, 2);
    CHECK(strcmp(ui_greeting(&t), "Good night") == 0);

    CHECK(strcmp(ui_weekday(0), "Sunday") == 0 && ui_weekday(7)[0] == 0 && strcmp(ui_month(11), "December") == 0);
    CHECK(strcmp(ui_reason_text(NULL), "") == 0 && strcmp(ui_reason_text("timed out"), "timed out") == 0);

    // Temperatures follow the unit chosen in Settings.
    g_ui.set.on[SET_FAHRENHEIT] = false;
    CHECK(ui_degrees(-3.4f) == -3 && ui_degrees(21.5f) == 22 && strcmp(ui_temp_unit(), "°C") == 0);
    g_ui.set.on[SET_FAHRENHEIT] = true;
    CHECK(ui_degrees(0) == 32 && ui_degrees(-40) == -40 && strcmp(ui_temp_unit(), "°F") == 0);
    char deg[16];
    ui_degrees_text(deg, sizeof(deg), 21.5f);
    CHECK(strcmp(deg, "71°") == 0);
    ui_degrees_text(deg, sizeof(deg), UI_WX_NONE);  // left out of the forecast
    CHECK(strcmp(deg, "\xE2\x80\x94") == 0);
    g_ui.set.on[SET_FAHRENHEIT] = false;

    // An agenda leaf's weekday comes from its date, so a daylight-saving change can't shift it:
    // 00:30 on the Saturday before New York falls back, Monday 2 November is a Monday.
    setenv("TZ", "EST5EDT,M3.2.0,M11.1.0", 1);
    tzset();
    struct tm today = {.tm_year = 126, .tm_mon = 9, .tm_mday = 31, .tm_hour = 0, .tm_min = 30, .tm_isdst = -1};
    mktime(&today);
    CHECK(ui_date_wday(&today, 11, 2) == 1 && ui_date_wday(&today, 10, 31) == 6);
    CHECK(ui_date_wday(&today, 1, 1) == 5);  // passed: next year's (Friday 1 January 2027)
    CHECK(ui_date_wday(&today, 4, 31) == -1 && ui_date_wday(&today, 0, 5) == -1 && ui_date_wday(&today, 13, 1) == -1);
}

// ---- agents -----------------------------------------------------------------------------------
static void session(int i, const char *id, const char *project, int state, int age_s)
{
    ui_claude_session_t *s = &g_ui.claude.sessions[i];
    memset(s, 0, sizeof(*s));
    snprintf(s->id, sizeof(s->id), "%s", id);
    snprintf(s->project, sizeof(s->project), "%s", project);
    s->state = state;
    s->age_s = age_s;
    if (i + 1 > g_ui.claude.n_sessions) g_ui.claude.n_sessions = i + 1;
}

// A `claude` message arrives now (what ui_set_claude does to the clock).
static void arrives(void) { g_ui.claude_tick = s_now; }

static void test_claude_age_and_waiting(void)
{
    reset();
    session(0, "a", "api", UI_CLAUDE_WORKING, 10);
    session(1, "b", "web", UI_CLAUDE_INPUT, 30);
    arrives();
    // Ages advance from the message on the model's clock; unknown stays unknown.
    CHECK(ui_claude_age(10) == 10 && ui_claude_age(-1) == -1 && ui_claude_since_msg() == 0);
    s_now += 5000;
    CHECK(ui_claude_age(10) == 15 && ui_claude_since_msg() == 5);
    CHECK(ui_claude_age(2000000000) == 1000000000);  // never overflows

    // A finished turn shows on Home for 15 minutes, then only the Agents page lists it.
    s_now = 1000;
    arrives();
    CHECK(ui_claude_waiting(true) == 1 && ui_claude_waiting(false) == -1);
    s_now += (UI_CLAUDE_INPUT_FRESH_S - 30) * 1000u;  // exactly 15 min old
    CHECK(ui_claude_waiting(true) == 1);
    s_now += 1000;
    CHECK(ui_claude_waiting(true) == -1);
    // ...but an unknown age counts, and a blocked session always does.
    session(1, "b", "web", UI_CLAUDE_INPUT, -1);
    CHECK(ui_claude_waiting(true) == 1);
    session(0, "a", "api", UI_CLAUDE_PERMISSION, 1);
    CHECK(ui_claude_waiting(false) == 0 && ui_claude_waiting(true) == 0);
    session(0, "a", "api", UI_CLAUDE_QUESTION, 1);
    CHECK(ui_claude_waiting(false) == 0);

    char buf[96];
    session(0, "a", "api", UI_CLAUDE_PERMISSION, 1);
    snprintf(g_ui.claude.sessions[0].detail, sizeof(g_ui.claude.sessions[0].detail), "Bash");
    ui_claude_alert_text(buf, sizeof(buf), 0, true);
    CHECK(strcmp(buf, "api needs approval · Bash") == 0);
    ui_claude_alert_text(buf, sizeof(buf), 0, false);
    CHECK(strcmp(buf, "api needs approval") == 0);
    session(0, "a", "", UI_CLAUDE_QUESTION, 1);
    ui_claude_alert_text(buf, sizeof(buf), 0, true);
    CHECK(strcmp(buf, "An agent has a question") == 0);
    snprintf(g_ui.claude.sessions[0].agent, sizeof(g_ui.claude.sessions[0].agent), "omp");
    CHECK(strcmp(ui_claude_name(0), "omp") == 0);
}

// Ages stop at 30 days: after 49.7 the 32-bit clock comes round and they used to start again at 0.
static void test_ages_never_come_round(void)
{
    CHECK(ui_age_s(5999, 1000) == 4 && ui_age_s(1000, 1000) == 0 && ui_age_ms(1500, 1000) == 500);
    CHECK(ui_age_s(4000, 0xFFFFFFFFu - 999) == 5);  // a short one over the wrap
    CHECK(ui_age_s(0xF0000000u, 0) == (int)(UI_AGE_MAX_MS / 1000));
    uint32_t t = 2;
    ui_age_hold(UI_AGE_MAX_MS + 1, &t);
    CHECK(t == 2);  // not old enough to move
    ui_age_hold(UI_AGE_MAX_MS + 4, &t);
    CHECK(t == 5);
    t = 0xFFFFFFF0u;
    ui_age_hold(UI_AGE_MAX_MS, &t);
    CHECK(t == 1);  // never moved to 0
    // A tick kept as `now | 1` is 1 ms ahead: just now, and not moved.
    t = 1000 | 1;
    CHECK(ui_age_ms(1000, t) == 0 && ui_age_s(1000, t) == 0);
    ui_age_hold(1000, &t);
    CHECK(t == 1001);

    // Everything came once, then nothing for 110 days of the 1 s tick (an hour a step here).
    const uint32_t HOUR = 3600u * 1000;
    reset();
    s_now = 5001;
    arrives();
    g_ui.stats_tick = g_ui.github_tick = g_ui.transit_tick = g_ui.media.reported_tick = s_now;
    for (uint32_t h = 1; h <= 110 * 24; h++) {
        s_now += HOUR;
        ui_model_tick(true);
        int want = h < 30 * 24 ? (int)(h * 3600) : (int)(UI_AGE_MAX_MS / 1000);
        const int ages[] = {ui_claude_since_msg(), ui_transit_age_s(&g_ui, s_now), ui_age_s(s_now, g_ui.stats_tick),
                            ui_age_s(s_now, g_ui.github_tick), ui_age_s(s_now, g_ui.media.reported_tick)};
        for (size_t i = 0; i < sizeof(ages) / sizeof(ages[0]); i++) CHECK(ages[i] <= want && ages[i] >= want - 1);
        CHECK(ui_claude_age(10) >= want);
    }
    // No transit data stays "none", however long the board runs.
    g_ui.transit_tick = 0;
    ui_model_tick(true);
    CHECK(ui_transit_age_s(&g_ui, s_now) == -1);
}

static void test_alert_once_per_blocked_session(void)
{
    reset();
    CHECK(ui_agents_observe(s_session) == -1);
    session(0, "a", "api", UI_CLAUDE_WORKING, 1);
    session(1, "b", "web", UI_CLAUDE_WORKING, 1);
    CHECK(ui_agents_observe(s_session) == -1);
    // A session starts waiting: once.
    g_ui.claude.sessions[1].state = UI_CLAUDE_PERMISSION;
    CHECK(ui_agents_observe(s_session) == 1);
    CHECK(ui_agents_observe(s_session) == -1);  // the same message again: no second alert
    // A second one joins while the first is still waiting: only the new one is fresh.
    g_ui.claude.sessions[0].state = UI_CLAUDE_QUESTION;
    CHECK(ui_agents_observe(s_session) == 0);
    CHECK(ui_agents_observe(s_session) == -1);
    // It is answered, then asks again: fresh again.
    g_ui.claude.sessions[1].state = UI_CLAUDE_WORKING;
    CHECK(ui_agents_observe(s_session) == -1);
    g_ui.claude.sessions[1].state = UI_CLAUDE_PERMISSION;
    CHECK(ui_agents_observe(s_session) == 1);
    // The computer leaves (nothing blocked), comes back with the same one: alerts again.
    g_ui.claude.n_sessions = 0;
    CHECK(ui_agents_observe(s_session) == -1);
    session(0, "b", "web", UI_CLAUDE_PERMISSION, 1);
    CHECK(ui_agents_observe(s_session) == 0);
    // Sessions without an id are tracked by project.
    session(0, "", "solo", UI_CLAUDE_PERMISSION, 1);
    CHECK(ui_agents_observe(s_session) == 0 && ui_agents_observe(s_session) == -1);
}

// The board dropped the agents after 5 s of quiet and the same session carries on: an agent that was
// already waiting is not news. A new session starts from nothing.
static void test_a_gap_in_one_session_raises_no_second_alert(void)
{
    reset();
    session(0, "a", "api", UI_CLAUDE_PERMISSION, 1);
    CHECK(ui_agents_observe(s_session) == 0);
    memset(&g_ui.claude, 0, sizeof(g_ui.claude));  // what ui_model_forget_pc does; no message in between
    session(0, "a", "api", UI_CLAUDE_PERMISSION, 1);
    CHECK(ui_agents_observe(s_session) == -1);
    session(1, "b", "web", UI_CLAUDE_QUESTION, 1);
    CHECK(ui_agents_observe(s_session) == 1);  // a different one is news
    s_session++;  // the computer signed in again
    CHECK(ui_agents_observe(s_session) == 0);
    CHECK(ui_agents_observe(s_session) == -1);
}

// One definition of who a session is: its id, else its project.
static void test_session_key(void)
{
    reset();
    session(0, "ab12cd34", "api", UI_CLAUDE_WORKING, 1);
    session(1, "", "web", UI_CLAUDE_WORKING, 1);
    CHECK(strcmp(ui_claude_key(&g_ui.claude.sessions[0]), "ab12cd34") == 0);
    CHECK(strcmp(ui_claude_key(&g_ui.claude.sessions[1]), "web") == 0);
    // The widest key fits where the keys are kept.
    CHECK(sizeof(g_ui.claude.sessions[0].project) <= UI_CLAUDE_KEY_LEN && sizeof(g_ui.claude.sessions[0].id) <= UI_CLAUDE_KEY_LEN);
}

static void test_attention(void)
{
    reset();
    int tab = -1;
    CHECK(ui_attention_text(&tab) == NULL);
    // A site down shows on Agenda; a failed check is not news.
    g_ui.n_sites = 2;
    g_ui.sites[0].state = UI_SITE_ERROR;
    snprintf(g_ui.sites[1].name, sizeof(g_ui.sites[1].name), "Portfolio");
    g_ui.sites[1].state = UI_SITE_DOWN;
    CHECK(ui_attention(UI_TAB_AGENDA) && !ui_attention(UI_TAB_GITHUB));
    const char *t = ui_attention_text(&tab);
    CHECK(t && strcmp(t, "Portfolio is down") == 0 && tab == UI_TAB_AGENDA);
    // Hidden page or computer away: no dot, no line.
    s_avail[UI_TAB_AGENDA] = false;
    CHECK(!ui_attention(UI_TAB_AGENDA) && ui_attention_text(&tab) == NULL);
    s_avail[UI_TAB_AGENDA] = true;
    g_ui.online = false;
    CHECK(!ui_attention(UI_TAB_AGENDA) && ui_attention_text(&tab) == NULL);
    g_ui.online = true;
    // CI failing comes after a site; a blocked agent comes first.
    g_ui.github.n_ci = 1;
    snprintf(g_ui.github.ci[0].repo, sizeof(g_ui.github.ci[0].repo), "bureau");
    g_ui.github.ci[0].status = UI_CI_FAILURE;
    t = ui_attention_text(&tab);
    CHECK(strcmp(t, "Portfolio is down") == 0);
    g_ui.n_sites = 0;
    t = ui_attention_text(&tab);
    CHECK(strcmp(t, "CI failing: bureau") == 0 && tab == UI_TAB_GITHUB);
    // A companion that sends repositories: theirs count, all six of them (the older `ci` list
    // stops at four), and as their tiles say it: the default branch, not any branch's last run.
    g_ui.github.n_repos = UI_GH_TILES;
    for (int i = 0; i < UI_GH_TILES; i++) {
        snprintf(g_ui.github.repos[i].name, sizeof(g_ui.github.repos[i].name), "repo%d", i + 1);
        g_ui.github.repos[i].ci_main = UI_CI_SUCCESS;
    }
    g_ui.github.repos[5].ci_main = UI_CI_FAILURE;
    g_ui.github.ci[0].status = UI_CI_SUCCESS;
    CHECK(ui_attention(UI_TAB_GITHUB));
    t = ui_attention_text(&tab);
    CHECK(strcmp(t, "CI failing: repo6") == 0 && tab == UI_TAB_GITHUB);
    g_ui.github.repos[5].ci_main = UI_CI_SUCCESS;
    g_ui.github.ci[0].status = UI_CI_FAILURE;  // a branch's run
    CHECK(!ui_attention(UI_TAB_GITHUB) && ui_attention_text(&tab) == NULL);
    g_ui.github.n_repos = 0;
    g_ui.transit.n_lines = 1;
    snprintf(g_ui.transit.lines[0].id, sizeof(g_ui.transit.lines[0].id), "2");
    g_ui.transit.lines[0].status = UI_LINE_ALERT;
    g_ui.github.n_ci = 0;
    t = ui_attention_text(&tab);
    CHECK(strcmp(t, "Orange line disrupted") == 0 && tab == UI_TAB_TRANSIT);
    g_ui.set.on[SET_TRANSIT_METRO] = false;  // the metro section is off
    CHECK(!ui_attention(UI_TAB_TRANSIT) && ui_attention_text(&tab) == NULL);
    g_ui.set.on[SET_TRANSIT_METRO] = true;
    snprintf(g_ui.transit.lines[0].id, sizeof(g_ui.transit.lines[0].id), "9");
    CHECK(strcmp(ui_attention_text(&tab), "Metro disrupted") == 0);

    session(0, "a", "api", UI_CLAUDE_PERMISSION, 1);
    arrives();
    CHECK(ui_attention(UI_TAB_CLAUDE));
    t = ui_attention_text(&tab);
    CHECK(strcmp(t, "api needs approval") == 0 && tab == UI_TAB_CLAUDE);
    // A finished turn is a line, not a dot, and only while fresh.
    session(0, "a", "api", UI_CLAUDE_INPUT, 0);
    arrives();
    g_ui.transit.n_lines = 0;
    CHECK(!ui_attention(UI_TAB_CLAUDE));
    t = ui_attention_text(&tab);
    CHECK(t && strcmp(t, "api is waiting for you") == 0 && tab == UI_TAB_CLAUDE);
    s_now += (UI_CLAUDE_INPUT_FRESH_S + 1) * 1000u;
    CHECK(ui_attention_text(&tab) == NULL);
}

// ---- "All apps" -------------------------------------------------------------------------------
static char s_line[UI_TITLE_LEN];
static bool line(int tab) { return ui_app_line(tab, 0, s_line, sizeof(s_line)); }
#define LINE(tab, problem, text) do { CHECK(line(tab) == (problem)); if (strcmp(s_line, text) != 0) fprintf(stderr, "\"%s\"\n", s_line); CHECK(strcmp(s_line, text) == 0); } while (0)

// ---- countdowns: days from the date when the clock is set -------------------------------------
static void test_countdown_days(void)
{
    ui_countdown_t e = {.days = 3, .year = 2026, .month = 12, .day = 2};  // sent 3 days at 29 Nov
    struct tm now = at(2026, 9, 0, 0);
    now.tm_mon = 10;
    now.tm_mday = 29;
    CHECK(ui_countdown_days(&e, &now) == 3);
    now.tm_mday = 30;  // midnight passed, no message since: two days left, not the sent three
    CHECK(ui_countdown_days(&e, &now) == 2);
    now.tm_mon = 11;
    now.tm_mday = 1;
    CHECK(ui_countdown_days(&e, &now) == 1);
    now.tm_mday = 2;
    CHECK(ui_countdown_days(&e, &now) == 0);
    now.tm_mday = 3;  // over: unknown, not -1 days and not the stale 3
    CHECK(ui_countdown_days(&e, &now) == -1);
    // Across a year end and a leap day.
    e = (ui_countdown_t){.days = 40, .year = 2027, .month = 1, .day = 11};
    now.tm_year = 2026 - 1900; now.tm_mon = 11; now.tm_mday = 1;
    CHECK(ui_countdown_days(&e, &now) == 41);
    e = (ui_countdown_t){.days = 0, .year = 2028, .month = 3, .day = 1};
    now.tm_year = 2028 - 1900; now.tm_mon = 1; now.tm_mday = 28;
    CHECK(ui_countdown_days(&e, &now) == 2);
    // No clock, no year, no date: the days that were sent.
    e = (ui_countdown_t){.days = 5, .year = 2026, .month = 12, .day = 2};
    CHECK(ui_countdown_days(&e, NULL) == 5);
    struct tm unset;
    memset(&unset, 0, sizeof(unset));
    CHECK(ui_countdown_days(&e, &unset) == 5);
    e.year = 0;
    now = at(2026, 9, 0, 0);
    CHECK(ui_countdown_days(&e, &now) == 5);
    e.year = 2026; e.month = 0;
    CHECK(ui_countdown_days(&e, &now) == 5);
    e.days = -1; e.month = 12;
    now.tm_mon = 10; now.tm_mday = 29;
    CHECK(ui_countdown_days(&e, &now) == 3);  // the date alone is enough
    char b[24];
    ui_countdown_words(-1, b, sizeof(b));
    CHECK(strcmp(b, "\xE2\x80\x94") == 0);
    ui_countdown_words(0, b, sizeof(b));
    CHECK(strcmp(b, "Today") == 0);
    ui_countdown_words(1, b, sizeof(b));
    CHECK(strcmp(b, "Tomorrow") == 0);
    ui_countdown_words(12, b, sizeof(b));
    CHECK(strcmp(b, "In 12 days") == 0);
}

static void test_app_lines(void)
{
    reset();
    // Nothing known yet: nothing said.
    static const int PC[] = {UI_TAB_SYSTEM, UI_TAB_MUSIC, UI_TAB_SHORTCUTS, UI_TAB_LIGHTS, UI_TAB_TRANSIT, UI_TAB_AGENDA,
                             UI_TAB_GITHUB, UI_TAB_CLAUDE, UI_TAB_WEATHER, UI_TAB_SETTINGS};
    for (unsigned i = 0; i < sizeof(PC) / sizeof(PC[0]); i++) LINE(PC[i], false, "");

    // What lives on the board.
    LINE(UI_TAB_SHOPPING, false, "Nothing to buy");
    ui_app_line(UI_TAB_SHOPPING, 7, s_line, sizeof(s_line));
    CHECK(strcmp(s_line, "7 to buy") == 0);
    g_ui.weather.valid = true;
    g_ui.weather.temp = -3.4f;
    g_ui.weather.code = 73;
    LINE(UI_TAB_WEATHER, false, "-3° Snow");
    g_ui.weather.code = -1;
    LINE(UI_TAB_WEATHER, false, "-3°");

    g_ui.have_stats = true;
    g_ui.stats.cpu_load = 23.4f;
    LINE(UI_TAB_SYSTEM, false, "CPU 23 %");
    g_ui.stats.cpu_load = -1;
    LINE(UI_TAB_SYSTEM, false, "");
    g_ui.caps = CAP_INTERNET;
    LINE(UI_TAB_SYSTEM, false, "");  // announced, nothing sent: not "no internet"
    g_ui.internet_tick = 1;
    LINE(UI_TAB_SYSTEM, true, "No internet");

    g_ui.media.has_track = true;
    snprintf(g_ui.media.title, sizeof(g_ui.media.title), "Wait");
    LINE(UI_TAB_MUSIC, false, "Paused");
    g_ui.media.playing = true;
    LINE(UI_TAB_MUSIC, false, "Wait");

    g_ui.n_shortcuts = 1;
    g_ui.mic = UI_MIC_MUTED;
    LINE(UI_TAB_SHORTCUTS, false, "");
    g_ui.shortcuts[0].shows_mic = true;
    LINE(UI_TAB_SHORTCUTS, false, "Mic muted");

    g_ui.n_lights = 3;
    g_ui.lights[0].on = g_ui.lights[1].on = 0;
    g_ui.lights[2].on = -1;
    LINE(UI_TAB_LIGHTS, false, "");  // the one nobody can read might be on
    g_ui.lights[2].scene = true;
    LINE(UI_TAB_LIGHTS, false, "All off");
    g_ui.lights[0].on = 1;
    LINE(UI_TAB_LIGHTS, false, "1 on");

    g_ui.transit.n_lines = 1;
    g_ui.transit.lines[0].status = UI_LINE_UNKNOWN;
    LINE(UI_TAB_TRANSIT, false, "");
    g_ui.transit.lines[0].status = UI_LINE_NORMAL;
    LINE(UI_TAB_TRANSIT, false, "Normal service");
    g_ui.transit.lines[0].status = UI_LINE_ALERT;
    LINE(UI_TAB_TRANSIT, true, "Disruption");

    g_ui.n_countdowns = 1;
    static const struct { int days; const char *text; } DAYS[] = {{-1, ""}, {0, "Today"}, {1, "Tomorrow"}, {12, "In 12 days"}};
    for (int i = 0; i < 4; i++) {
        g_ui.countdowns[0].days = DAYS[i].days;
        LINE(UI_TAB_AGENDA, false, DAYS[i].text);
    }
    g_ui.n_sites = 1;
    g_ui.sites[0].state = UI_SITE_DOWN;
    LINE(UI_TAB_AGENDA, true, "1 down");

    g_ui.github.prs = 3;
    LINE(UI_TAB_GITHUB, false, "3 open PRs");
    g_ui.github.n_repos = 1;
    g_ui.github.repos[0].ci_main = UI_CI_UNKNOWN;
    g_ui.github.repos[0].prs_need_you = -1;
    LINE(UI_TAB_GITHUB, false, "");
    g_ui.github.repos[0].ci_main = UI_CI_SUCCESS;
    LINE(UI_TAB_GITHUB, false, "CI passing");
    g_ui.github.repos[0].prs_need_you = 1;
    LINE(UI_TAB_GITHUB, false, "1 PR for you");
    g_ui.github.repos[0].ci_main = UI_CI_FAILURE;
    LINE(UI_TAB_GITHUB, true, "CI failing");

    g_ui.claude.n_sessions = 2;
    g_ui.claude.sessions[0].state = g_ui.claude.sessions[1].state = UI_CLAUDE_WORKING;
    LINE(UI_TAB_CLAUDE, false, "2 working");
    g_ui.claude.sessions[0].state = UI_CLAUDE_INPUT;
    g_ui.claude.sessions[1].state = UI_CLAUDE_DONE;
    LINE(UI_TAB_CLAUDE, false, "Your turn");
    g_ui.claude.sessions[1].state = UI_CLAUDE_QUESTION;
    LINE(UI_TAB_CLAUDE, true, "Needs you");

    // The computer is away: only what the board knows itself.
    g_ui.online = false;
    for (int i = 0; i < 8; i++) LINE(PC[i], false, "");
    LINE(UI_TAB_WEATHER, false, "-3°");
}

int main(void)
{
    test_text();
    test_countdown_days();
    test_claude_age_and_waiting();
    test_ages_never_come_round();
    test_alert_once_per_blocked_session();
    test_session_key();
    test_a_gap_in_one_session_raises_no_second_alert();
    test_attention();
    test_app_lines();
    printf("agents and text tests passed (%d checks)\n", checks);
    return 0;
}
