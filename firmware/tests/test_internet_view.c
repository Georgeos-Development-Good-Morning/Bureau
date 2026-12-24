// The Internet view (main/ui_internet_view.c): the words and numbers of the computer's connection,
// and when a speed test can be asked for. Run by build.sh.
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_actions.h"
#include "ui_internet_view.h"
#include "ui_model.h"

// ui_text.c reads its settings from the model.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

#define DASH "\xE2\x80\x94"

static ui_internet_t d;
static ui_internet_view_t v;

static void unknown(void)
{
    memset(&d, 0, sizeof(d));
    d.online = -1;
    d.latency_ms = d.since_s = d.drop_ago_s = d.drop_for_s = d.speed_age_s = -1;
    d.jitter_ms = d.loss_pct = d.today_mb = d.month_mb = d.down_mbps = d.up_mbps = d.ping_ms = -1;
}

static void typical(void)
{
    static const int16_t HIST[] = {12, 41, -1, 13};
    unknown();
    d.online = 1;
    d.latency_ms = 12;
    d.jitter_ms = 1.8f;
    d.loss_pct = 1.7f;
    memcpy(d.hist, HIST, sizeof(HIST));
    d.n_hist = 4;
    d.since_s = 187200;
    d.has_drop = true;
    d.drop_ago_s = 187200;
    d.drop_for_s = 95;
    d.today_mb = 8420.5f;
    d.month_mb = 213400;
    d.has_speed = true;
    d.down_mbps = 486.2f;
    d.up_mbps = 52.7f;
    d.ping_ms = 9.8f;
    d.speed_age_s = 5400;
}

static void view(int since, int act) { ui_internet_view(&d, since, act, &v); }

static void test_typical(void)
{
    typical();
    view(0, ACT_NONE);
    CHECK(!v.stale && v.status_tone == UI_NET_TONE_OK && v.latency_tone == UI_NET_TONE_TEXT && v.loss_tone == UI_NET_TONE_TEXT);
    CHECK_STR(v.status, "Online");
    CHECK_STR(v.since, "for 2 d 4 h");
    CHECK_STR(v.drop, "2 d 4 h ago");
    CHECK_STR(v.drop_for, "lasted 1 min");
    CHECK_STR(v.latency.value, "12");
    CHECK_STR(v.latency.unit, "ms");
    CHECK_STR(v.jitter, "1.8 ms");
    CHECK_STR(v.loss, "1.7 %");
    CHECK_STR(v.peak, "peak 41 ms");
    CHECK(v.scale == 50);
    CHECK_STR(v.down.value, "486");
    CHECK_STR(v.down.unit, "Mb/s");
    CHECK_STR(v.up.value, "52.7");
    CHECK_STR(v.ping.value, "9.8");
    CHECK_STR(v.tested, "1 h ago");
    CHECK_STR(v.today, "8.4 GB");
    CHECK_STR(v.month, "213 GB");
    CHECK(v.can_test);
    CHECK_STR(v.button, "Run test");
}

// Nothing known is a dash everywhere, never a 0.
static void test_unknown(void)
{
    unknown();
    view(0, ACT_NONE);
    CHECK(v.status_tone == UI_NET_TONE_QUIET && v.latency_tone == UI_NET_TONE_QUIET && v.loss_tone == UI_NET_TONE_QUIET);
    const char *const dashes[] = {v.status, v.drop, v.latency.value, v.jitter, v.loss, v.down.value, v.up.value, v.ping.value, v.today, v.month};
    for (unsigned i = 0; i < sizeof(dashes) / sizeof(dashes[0]); i++) CHECK_STR(dashes[i], DASH);
    const char *const empty[] = {v.since, v.drop_for, v.peak, v.tested, v.latency.unit, v.down.unit};
    for (unsigned i = 0; i < sizeof(empty) / sizeof(empty[0]); i++) CHECK_STR(empty[i], "");
    d.online = 1;
    d.has_drop = true;  // it dropped, but nobody knows when
    view(0, ACT_NONE);
    CHECK_STR(v.drop, DASH);
    d.has_drop = false;
    view(0, ACT_NONE);
    CHECK_STR(v.drop, "None seen");
    d.today_mb = 0;  // a known nothing is a number
    view(0, ACT_NONE);
    CHECK_STR(v.today, "0 MB");
}

static void test_ages_and_staleness(void)
{
    typical();
    d.since_s = 50;
    view(20, ACT_NONE);
    CHECK_STR(v.since, "for 1 min");
    CHECK(!v.stale && v.can_test);
    view(UI_NET_STALE_S, ACT_NONE);
    CHECK(v.stale && !v.can_test && v.status_tone == UI_NET_TONE_QUIET && v.latency_tone == UI_NET_TONE_QUIET);
}

static void test_bad_connection(void)
{
    typical();
    d.latency_ms = 100;
    d.loss_pct = 3;
    d.hist[0] = 900;
    view(0, ACT_NONE);
    CHECK(v.latency_tone == UI_NET_TONE_WARN && v.loss_tone == UI_NET_TONE_WARN && v.scale == 900);
    d.latency_ms = 250;
    d.loss_pct = 10;
    view(0, ACT_NONE);
    CHECK(v.latency_tone == UI_NET_TONE_HOT && v.loss_tone == UI_NET_TONE_HOT);
    d.online = 0;
    view(0, ACT_NONE);
    CHECK_STR(v.status, "Offline");
    CHECK(v.status_tone == UI_NET_TONE_HOT && !v.can_test);
}

static void test_speed_test(void)
{
    typical();
    view(0, ACT_PENDING);
    CHECK_STR(v.button, "Starting...");
    CHECK(!v.can_test);
    view(0, ACT_DONE);  // started: busy until the message says so
    CHECK_STR(v.button, "Starting...");
    CHECK(!v.can_test);
    d.test = UI_NET_TEST_RUNNING;
    view(0, ACT_NONE);
    CHECK_STR(v.button, "Testing...");
    CHECK(!v.can_test);
    d.test = UI_NET_TEST_FAILED;
    view(0, ACT_NONE);
    CHECK(v.can_test && v.note_tone == UI_NET_TONE_WARN);
    CHECK_STR(v.note, "The last test failed");
    view(0, ACT_PENDING);  // a new one: the old failure is past
    CHECK(v.note_tone == UI_NET_TONE_QUIET);
    d.test = UI_NET_TEST_NONE;
    view(0, ACT_REFUSED);
    CHECK(v.can_test);
}

static void test_units(void)
{
    static const struct { float mb; const char *text; } DATA[] = {
        {999.4f, "999 MB"}, {999.6f, "1.0 GB"}, {99940, "99.9 GB"}, {99960, "100 GB"}, {999400, "999 GB"}, {999600, "1.0 TB"}, {1e9f, "1000 TB"}};
    typical();
    for (unsigned i = 0; i < sizeof(DATA) / sizeof(DATA[0]); i++) {
        d.month_mb = DATA[i].mb;
        view(0, ACT_NONE);
        CHECK_STR(v.month, DATA[i].text);
    }
    d.down_mbps = 999.4f;
    d.up_mbps = 2340;
    d.ping_ms = NAN;
    view(0, ACT_NONE);
    CHECK_STR(v.down.value, "999");
    CHECK_STR(v.up.value, "2.3");
    CHECK_STR(v.up.unit, "Gb/s");
    CHECK_STR(v.ping.value, DASH);
}

// "No internet" on "All apps": only when the computer announced the capability and said so.
static void test_offline(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    g_ui.internet.online = 0;
    CHECK(!ui_internet_offline(&g_ui));  // not announced
    g_ui.caps = CAP_INTERNET;
    CHECK(!ui_internet_offline(&g_ui));  // announced, nothing sent
    g_ui.internet_tick = 1;
    CHECK(ui_internet_offline(&g_ui));
    g_ui.internet.online = -1;           // sent, but it can't tell
    CHECK(!ui_internet_offline(&g_ui));
    g_ui.internet.online = 1;
    CHECK(!ui_internet_offline(&g_ui));
}

int main(void)
{
    test_typical();
    test_unknown();
    test_ages_and_staleness();
    test_bad_connection();
    test_speed_test();
    test_units();
    test_offline();
    printf("internet view tests passed (%d checks)\n", checks);
    return 0;
}
