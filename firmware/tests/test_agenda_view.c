// The Agenda view (main/ui_agenda_view.c): how a countdown and a watched website read on the
// Agenda page, Home's tile and "All apps". The time is the test's. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "ui_agenda_view.h"

// ui_text.c reads its settings from the model.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

#define DASH "\xE2\x80\x94"

// Saturday 5 December 2026, 9:41.
static struct tm today(void)
{
    struct tm tm = {.tm_year = 2026 - 1900, .tm_mon = 11, .tm_mday = 5, .tm_hour = 9, .tm_min = 41, .tm_isdst = -1};
    mktime(&tm);
    return tm;
}

static ui_countdown_t event(const char *title, int days, int month, int day)
{
    ui_countdown_t e = {.days = days, .month = month, .day = day, .year = month ? 2026 : 0};
    snprintf(e.title, sizeof(e.title), "%s", title);
    return e;
}

static void test_events(void)
{
    struct tm now = today();
    ui_agenda_event_t v;
    ui_countdown_t e = event("Party", 0, 12, 5);
    ui_agenda_event(&e, &now, &v);
    CHECK(v.days == 0 && v.hi == UI_AG_TONE_HOT && v.when_big && v.when_tone == UI_AG_TONE_HOT);
    CHECK_STR(v.when, "Today");
    CHECK_STR(v.mon, "DEC");
    CHECK_STR(v.day, "5");
    CHECK(!v.num_shown && !v.unit_shown);  // the row says it already

    e = event("Dentist", 9, 12, 6);  // the date wins over the days sent: tomorrow
    ui_agenda_event(&e, &now, &v);
    CHECK(v.days == 1 && v.hi == UI_AG_TONE_WARN);
    CHECK_STR(v.when, "Tomorrow");

    e = event("Trip", 0, 12, 10);  // Thursday, in five days
    ui_agenda_event(&e, &now, &v);
    CHECK(v.hi == 0 && !v.when_big && v.when_tone == UI_AG_TONE_TEXT2);
    CHECK_STR(v.when, "Thursday");
    CHECK(v.num_shown && v.unit_shown && v.num_known && v.num_tone == UI_AG_TONE_TEXT);
    CHECK_STR(v.num, "5");
    CHECK_STR(v.unit, "days");

    e = event("Later", 0, 12, 20);
    ui_agenda_event(&e, &now, &v);
    CHECK(v.num_tone == UI_AG_TONE_TEXT2);  // past a week: quieter
    CHECK_STR(v.num, "15");

    // No date: no leaf day, no weekday, the days the computer sent.
    e = event("Someday", 3, 0, 0);
    ui_agenda_event(&e, &now, &v);
    CHECK(!v.day_known);
    CHECK_STR(v.day, DASH);
    CHECK_STR(v.mon, "");
    CHECK_STR(v.when, "In 3 days");
    // Nothing known at all: dashes, no unit.
    e = event("Unknown", -1, 0, 0);
    ui_agenda_event(&e, &now, &v);
    CHECK(!v.num_known && v.num_shown && !v.unit_shown && v.when_tone == UI_AG_TONE_TEXT3);
    CHECK_STR(v.when, DASH);
    // The clock not set (1970): no weekday named, the days sent.
    struct tm unset = {.tm_year = 70, .tm_mday = 1};
    e = event("Trip", 5, 12, 10);
    ui_agenda_event(&e, &unset, &v);
    CHECK_STR(v.when, "In 5 days");
    e.days = 1;
    ui_agenda_event(&e, &unset, &v);
    CHECK_STR(v.when, "Tomorrow");
    CHECK_STR(v.unit, "day");
}

static void test_sites(void)
{
    ui_agenda_site_t v;
    ui_site_t s = {.state = UI_SITE_UP, .ms = 212};
    ui_agenda_site(&s, &v);
    CHECK(v.dot == UI_AG_TONE_OK && !v.down && v.ms_shown && v.ms_tone == UI_AG_TONE_TEXT2);
    CHECK_STR(v.ms, "212 ms");
    CHECK_STR(v.detail, "Up");
    s.ms = UI_AGENDA_SLOW_MS - 1;
    ui_agenda_site(&s, &v);
    CHECK_STR(v.detail, "Up");
    s.ms = UI_AGENDA_SLOW_MS;  // the slow limit: up, in amber
    ui_agenda_site(&s, &v);
    CHECK(v.dot == UI_AG_TONE_WARN && v.ms_tone == UI_AG_TONE_WARN && v.detail_tone == UI_AG_TONE_WARN);
    CHECK_STR(v.detail, "Up \xC2\xB7 slow");
    s.ms = 0;  // up, no time: a dash, not "0 ms"
    ui_agenda_site(&s, &v);
    CHECK_STR(v.ms, DASH);
    // Down: it answered badly. Check failed: the computer couldn't find out, no alarm.
    s = (ui_site_t){.state = UI_SITE_DOWN, .ms = 50};
    ui_agenda_site(&s, &v);
    CHECK(v.down && v.dot == UI_AG_TONE_HOT && !v.ms_shown && v.detail_tone == UI_AG_TONE_HOT);
    CHECK_STR(v.detail, "Not answering");
    s = (ui_site_t){.state = UI_SITE_ERROR, .ms = 50};
    ui_agenda_site(&s, &v);
    CHECK(!v.down && v.dot == UI_AG_TONE_WARN && v.ms_shown && v.ms_tone == UI_AG_TONE_TEXT3);
    CHECK_STR(v.ms, DASH);
    CHECK_STR(v.detail, "Check failed");

    char b[32];
    uint8_t dot, text;
    ui_sites_t sum = {.up = 3, .first_down = -1};
    ui_agenda_sites_chip(&sum, 3, b, sizeof(b), &dot, &text);
    CHECK_STR(b, "All 3 up");
    CHECK(dot == UI_AG_TONE_OK && text == UI_AG_TONE_TEXT2);
    sum = (ui_sites_t){.up = 1, .first_down = -1};
    ui_agenda_sites_chip(&sum, 1, b, sizeof(b), &dot, &text);
    CHECK_STR(b, "Up");
    sum = (ui_sites_t){.up = 1, .failed = 2, .first_down = -1};
    ui_agenda_sites_chip(&sum, 3, b, sizeof(b), &dot, &text);
    CHECK_STR(b, "2 not checked");
    CHECK(dot == UI_AG_TONE_WARN && text == UI_AG_TONE_WARN);
    sum = (ui_sites_t){.down = 1, .failed = 2, .first_down = 0};
    ui_agenda_sites_chip(&sum, 3, b, sizeof(b), &dot, &text);
    CHECK_STR(b, "1 down");
    CHECK(dot == UI_AG_TONE_HOT && text == UI_AG_TONE_HOT);
}

static void test_tile_and_line(void)
{
    struct tm now = today();
    ui_model_t m;
    memset(&m, 0, sizeof(m));
    ui_agenda_tile_t v;
    ui_sites_t none = {.first_down = -1};
    char b[32];

    ui_countdown_t e = event("Party", 0, 12, 5);
    ui_agenda_tile(&m, &e, &now, &none, &v);
    CHECK(v.today && v.known && v.num_tone == UI_AG_TONE_HOT && v.unit == NULL);
    CHECK_STR(v.caption, "Up next");
    CHECK_STR(v.title, "Party");
    ui_agenda_line(&e, &now, &none, b, sizeof(b));
    CHECK_STR(b, "Today");
    e = event("Trip", 0, 12, 8);
    ui_agenda_tile(&m, &e, &now, &none, &v);
    CHECK(!v.today && v.num_tone == UI_AG_TONE_AGENDA);  // three days: in the Agenda's colour
    CHECK_STR(v.num, "3");
    CHECK_STR(v.unit, "days");
    e = event("Trip", 0, 12, 9);
    ui_agenda_tile(&m, &e, &now, &none, &v);
    CHECK(v.num_tone == UI_AG_TONE_FG);
    e = event("Trip", 0, 12, 6);
    ui_agenda_tile(&m, &e, &now, &none, &v);
    CHECK_STR(v.unit, "day");
    ui_agenda_line(&e, &now, &none, b, sizeof(b));
    CHECK_STR(b, "Tomorrow");
    e = event("Unknown", -1, 0, 0);
    ui_agenda_tile(&m, &e, &now, &none, &v);
    CHECK(!v.known && !v.today && v.unit == NULL);
    ui_agenda_line(&e, &now, &none, b, sizeof(b));
    CHECK_STR(b, "");

    // Only websites: how many answer; when no check worked nobody knows, which is not "0 up".
    m.n_sites = 3;
    snprintf(m.sites[1].name, sizeof(m.sites[1].name), "Portfolio");
    ui_sites_t s = {.failed = 3, .first_down = -1};
    ui_agenda_tile(&m, NULL, &now, &s, &v);
    CHECK(!v.known && v.unit == NULL);
    CHECK_STR(v.caption, "Websites");
    CHECK_STR(v.title, "3 not checked");
    s = (ui_sites_t){.up = 3, .first_down = -1};
    ui_agenda_tile(&m, NULL, &now, &s, &v);
    CHECK(v.known && v.num_tone == UI_AG_TONE_FG);
    CHECK_STR(v.num, "3");
    CHECK_STR(v.unit, "up");
    CHECK_STR(v.title, "All answering");
    s = (ui_sites_t){.up = 1, .down = 2, .first_down = 1};
    ui_agenda_tile(&m, NULL, &now, &s, &v);
    CHECK(v.num_tone == UI_AG_TONE_HOT);
    CHECK_STR(v.num, "2");
    CHECK_STR(v.unit, "down");
    CHECK_STR(v.title, "Portfolio");
    // A site down outranks the next event on "All apps".
    e = event("Party", 0, 12, 5);
    ui_agenda_line(&e, &now, &s, b, sizeof(b));
    CHECK_STR(b, "2 down");
    ui_agenda_line(NULL, &now, &none, b, sizeof(b));
    CHECK_STR(b, "");
}

int main(void)
{
    setenv("TZ", "UTC", 1);
    tzset();
    test_events();
    test_sites();
    test_tile_and_line();
    printf("test_agenda_view: %d checks passed\n", checks);
    return 0;
}
