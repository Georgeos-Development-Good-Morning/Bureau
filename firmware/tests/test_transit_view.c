// The transit view (main/ui_transit_view.c): which bus comes first, how its minutes read and when
// they are out of date, and what each metro line says. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_transit_view.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

static ui_model_t m;

static void reset(void)
{
    memset(&m, 0, sizeof(m));
    settings_defaults(&m.set);
}

static ui_transit_dep_t dep(const char *route, int n, int a, int b, int c)
{
    ui_transit_dep_t d = {.minutes = {a, b, c}, .n_minutes = n};
    snprintf(d.route, sizeof(d.route), "%s", route);
    return d;
}

static void test_next(void)
{
    reset();
    CHECK(ui_transit_next(&m) == NULL);
    m.transit.n_deps = 4;
    m.transit.deps[0] = dep("165", 0, 0, 0, 0);  // none coming: its zeros are not "now"
    m.transit.deps[1] = dep("24", 2, 9, 20, 0);
    m.transit.deps[2] = dep("80", 1, 4, 0, 0);
    m.transit.deps[3] = dep("105", 1, 4, 0, 0);
    CHECK_STR(ui_transit_next(&m)->route, "80");  // of two at once, the first listed
    m.set.on[SET_TRANSIT_BUSES] = false;
    CHECK(ui_transit_next(&m) == NULL);
    m.set.on[SET_TRANSIT_BUSES] = true;
    m.transit.n_deps = 1;
    CHECK(ui_transit_next(&m) == NULL);
}

static void test_bus_words(void)
{
    ui_transit_bus_t b;
    ui_transit_dep_t d = dep("24", 3, 3, 12, 25);
    ui_transit_bus(&d, 0, 2, &b);
    CHECK_STR(b.min, "3");
    CHECK_STR(b.then, "then 12, 25 min");
    CHECK(b.unit && b.tone == UI_BUS_TONE_SOON && !b.stale && !b.old[0]);
    ui_transit_bus(&d, 0, 1, &b);  // Standby names one
    CHECK_STR(b.then, "then 12 min");
    d = dep("24", 2, 1, 14, 0);
    ui_transit_bus(&d, 0, 2, &b);
    CHECK_STR(b.min, "1");
    CHECK_STR(b.then, "then 14 min");
    CHECK(b.unit && b.tone == UI_BUS_TONE_NOW);
    d = dep("24", 1, 0, 0, 0);
    ui_transit_bus(&d, 0, 2, &b);
    CHECK_STR(b.min, "Now");
    CHECK(!b.unit && !b.then[0] && b.tone == UI_BUS_TONE_NOW);
    d = dep("24", 1, 2, 0, 0);
    ui_transit_bus(&d, 0, 2, &b);
    CHECK(b.tone == UI_BUS_TONE_SOON);
    // None coming: a dash, never 0.
    d = dep("24", 0, 0, 0, 0);
    ui_transit_bus(&d, 0, 2, &b);
    CHECK_STR(b.min, "\xE2\x80\x94");
    CHECK(!b.unit && !b.then[0] && b.tone == UI_BUS_TONE_GREY && !b.stale);
    // The widest numbers fit.
    d = dep("24", 3, -2147483647, -2147483647, -2147483647);
    ui_transit_bus(&d, 2147483647, 2, &b);
    CHECK(strlen(b.then) == 33 && strstr(b.old, " min old"));
}

static void test_stale(void)
{
    ui_transit_bus_t b;
    char t[32];
    ui_transit_dep_t d = dep("24", 1, 0, 0, 0);
    // 149 s is still live, 150 s is not: grey, with its age, whatever it said.
    ui_transit_bus(&d, 149, 2, &b);
    CHECK(!b.stale && b.tone == UI_BUS_TONE_NOW && !b.old[0]);
    CHECK(!ui_transit_fresh_text(t, sizeof(t), 149));
    CHECK_STR(t, "Live");
    ui_transit_bus(&d, 150, 2, &b);
    CHECK(b.stale && b.tone == UI_BUS_TONE_GREY);
    CHECK_STR(b.old, "2 min old");
    CHECK_STR(b.min, "Now");
    CHECK(ui_transit_fresh_text(t, sizeof(t), 150));
    CHECK_STR(t, "2 min old");
    CHECK(ui_transit_fresh_text(t, sizeof(t), 180));
    CHECK_STR(t, "3 min old");
    CHECK(!ui_transit_fresh_text(t, sizeof(t), -1));  // nothing came yet

    // The age in seconds, from the model's millisecond clock, also when it wraps.
    reset();
    CHECK(ui_transit_age_s(&m, 5000) == -1);
    m.transit_tick = 1001;
    CHECK(ui_transit_age_s(&m, 1001 + 149999) == 149 && ui_transit_age_s(&m, 1001 + 150000) == 150);
    m.transit_tick = 0xFFFFFF01u;
    CHECK(ui_transit_age_s(&m, 0xFFFFFF01u + 150000u) == 150);
    // The reading's own age (`age_s`) counts too: 100 s old when sent, 50 s on the board.
    m.transit_tick = 1001;
    m.transit.age_s = 100;
    CHECK(ui_transit_age_s(&m, 1001) == 100 && ui_transit_age_s(&m, 1001 + 50000) == 150);
    CHECK(ui_transit_age_s(&m, 1001 + 49999) == 149);
    m.transit.age_s = 1000000000;  // never past what an int holds, however long it waits
    CHECK(ui_transit_age_s(&m, 1001 + 3600000) == 1000000000);
    m.transit_tick = 0;  // none came: still none, whatever the last said
    CHECK(ui_transit_age_s(&m, 5000) == -1);
    // 149 s old when sent is already stale for the buses, with no time on the board.
    d = (ui_transit_dep_t){.minutes = {3}, .n_minutes = 1};
    m.transit_tick = 1001;
    m.transit.age_s = 149;
    ui_transit_bus(&d, ui_transit_age_s(&m, 1001), 1, &b);
    CHECK(!b.stale);
    ui_transit_bus(&d, ui_transit_age_s(&m, 2001), 1, &b);
    CHECK(b.stale && strcmp(b.old, "2 min old") == 0);
}

static void test_metro(void)
{
    reset();
    ui_transit_metro_t v;
    char t[64];
    CHECK(ui_transit_alert(&m) == -1);
    m.transit.n_lines = 3;
    snprintf(m.transit.lines[0].id, 4, "4");
    m.transit.lines[0].status = UI_LINE_NORMAL;
    snprintf(m.transit.lines[1].id, 4, "2");
    m.transit.lines[1].status = UI_LINE_ALERT;
    snprintf(m.transit.lines[2].id, 4, "9");
    m.transit.lines[2].status = UI_LINE_ALERT;
    // Listed in the board's order, whatever order they came in.
    ui_transit_metro(&m.transit, 2, &v);
    CHECK(v.line == &m.transit.lines[0] && v.status == UI_LINE_NORMAL);
    CHECK_STR(v.text, "Normal service");
    ui_transit_metro(&m.transit, 1, &v);
    CHECK(v.status == UI_LINE_ALERT);
    CHECK_STR(v.text, "Disrupted");
    snprintf(m.transit.lines[1].text, sizeof(m.transit.lines[1].text), "Closed at Berri");
    ui_transit_metro(&m.transit, 1, &v);
    CHECK_STR(v.text, "Closed at Berri");
    ui_transit_metro(&m.transit, 0, &v);  // not sent
    CHECK(v.line == NULL && v.status == UI_LINE_UNKNOWN);
    CHECK_STR(v.text, "Status unavailable");

    CHECK(ui_transit_alert(&m) == 1);
    ui_transit_alert_text(&m, 1, t, sizeof(t));
    CHECK_STR(t, "Orange line disrupted");
    ui_transit_alert_text(&m, 2, t, sizeof(t));
    CHECK_STR(t, "Metro disrupted");
    m.set.on[SET_TRANSIT_METRO] = false;
    CHECK(ui_transit_alert(&m) == -1);
}

// "All apps": a disruption, or "Normal service" only when every line the page lists says so.
static void test_line(void)
{
    char b[32];
    reset();
    CHECK(!ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "") == 0);
    static const char *const IDS[] = {"1", "2", "4", "5"};
    m.transit.n_lines = 3;
    for (int i = 0; i < 3; i++) {
        snprintf(m.transit.lines[i].id, 4, "%s", IDS[i]);
        m.transit.lines[i].status = UI_LINE_NORMAL;
    }
    CHECK(!ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "") == 0);  // the Blue line wasn't reported
    m.transit.n_lines = 4;
    snprintf(m.transit.lines[3].id, 4, "%s", IDS[3]);
    m.transit.lines[3].status = UI_LINE_UNKNOWN;
    CHECK(!ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "") == 0);
    m.transit.lines[3].status = UI_LINE_NORMAL;
    CHECK(!ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "Normal service") == 0);
    m.transit.lines[1].status = UI_LINE_ALERT;
    CHECK(ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "Disruption") == 0);
    m.set.on[SET_TRANSIT_METRO] = false;  // the metro switched off: nothing to say about it
    CHECK(!ui_transit_line(&m, b, sizeof(b)) && strcmp(b, "") == 0);
}

int main(void)
{
    test_next();
    test_bus_words();
    test_stale();
    test_metro();
    test_line();
    printf("test_transit_view: %d checks passed\n", checks);
    return 0;
}
