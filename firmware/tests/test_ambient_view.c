// The ambient view (main/ui_ambient_view.c): Standby's words and numbers from the model and the
// time. The date lines, the hands, the complications, the morning cards, the rows they sit in
// and the alert line. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "ui_ambient_view.h"
#include "ui_model.h"
#include "ui_text.h"
#include "ui_transit_view.h"

// ui_text.c reads its settings (the temperature unit) from the model.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

// ---- the seam: a shopping list held here --------------------------------------------------------
static shop_item_t s_items[SHOP_MAX_ITEMS];
static const shop_item_t *item(int i) { return &s_items[i]; }

static void shop(int n, const char *const texts[], const bool done[])
{
    memset(s_items, 0, sizeof(s_items));
    for (int i = 0; i < n; i++) {
        snprintf(s_items[i].text, sizeof(s_items[i].text), "%s", texts[i]);
        s_items[i].done = done[i];
    }
}

static ui_ambient_in_t base(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    settings_defaults(&g_ui.set);
    g_ui.online = true;
    ui_ambient_in_t in = {.m = &g_ui, .agenda = true, .transit = true, .shopping = true, .shop_item = item};
    return in;
}

static struct tm wed(int hour, int min, int sec)  // Wednesday 25 November 2026
{
    struct tm tm = {.tm_year = 126, .tm_mon = 10, .tm_mday = 25, .tm_wday = 3, .tm_hour = hour, .tm_min = min,
                    .tm_sec = sec};
    return tm;
}

// ---- the clock --------------------------------------------------------------------------------
static void test_date(void)
{
    ui_ambient_in_t in = base();
    struct tm tm = wed(10, 41, 0);
    struct {
        bool analog, morning;
        const char *focus, *line1, *line2;
    } rows[] = {
        {false, false, "", "Wednesday, November 25", ""},
        {false, true, "", "Good morning · Wednesday, November 25", ""},
        {false, true, "Focus · 18 min left", "Focus · 18 min left · Wednesday, November 25", ""},
        {false, false, "Focus · 18 min left", "Focus · 18 min left · Wednesday, November 25", ""},
        {true, false, "", "Wednesday", "November 25"},
        {true, false, "Focus · 18 min", "Focus · 18 min", "November 25"},
        {true, true, "", "Good morning", "Wednesday, November 25"},
        {true, true, "Focus · 18 min", "Focus · 18 min", "Wednesday, November 25"},
    };
    char l1[96], l2[96];
    for (size_t i = 0; i < sizeof(rows) / sizeof(rows[0]); i++) {
        in.analog = rows[i].analog;
        in.morning = rows[i].morning;
        ui_ambient_date(&in, &tm, rows[i].focus, l1, sizeof(l1), l2, sizeof(l2));
        CHECK_STR(l1, rows[i].line1);
        CHECK_STR(l2, rows[i].line2);
    }
    // The clock not set yet.
    struct tm unset = {.tm_year = 70};
    for (int a = 0; a < 2; a++) {
        in.analog = a;
        ui_ambient_date(&in, &unset, "", l1, sizeof(l1), l2, sizeof(l2));
        CHECK_STR(l1, "Setting the clock...");
        CHECK_STR(l2, "");
    }
    // Hands: degrees from 12, the hour hand creeping with the minutes.
    int h, m, s;
    struct tm t = wed(10, 41, 30);
    ui_ambient_hands(&t, &h, &m, &s);
    CHECK(h == 10 * 30 + 20 && m == 41 * 6 && s == 180);
    t = wed(0, 0, 0);
    ui_ambient_hands(&t, &h, &m, &s);
    CHECK(h == 0 && m == 0 && s == 0);
    t = wed(23, 59, 59);
    ui_ambient_hands(&t, &h, &m, &s);
    CHECK(h == 11 * 30 + 29 && m == 354 && s == 354);
}

// ---- complications ----------------------------------------------------------------------------
static void test_comps(void)
{
    ui_ambient_in_t in = base();
    ui_ambient_comp_t c;
    for (int i = 0; i < UI_AMB_C_COUNT; i++) {
        ui_ambient_comp(&in, i, false, &c);
        CHECK(!c.shown);  // nothing to say
    }
    // Weather: needs a forecast and Home's weather switch.
    g_ui.weather.valid = true;
    g_ui.weather.temp = -3.2f;
    g_ui.weather.code = 71;
    g_ui.weather.is_day = true;
    ui_ambient_comp(&in, UI_AMB_C_WEATHER, false, &c);
    CHECK(c.shown && c.wx_kind == UI_WX_SNOW && c.wx_key == UI_WX_SNOW * 2 + 1);
    CHECK_STR(c.line1, "-3°");
    CHECK_STR(c.line2, "Snow");
    ui_ambient_comp(&in, UI_AMB_C_WEATHER, true, &c);
    CHECK(!c.shown);  // the morning cards take its place
    g_ui.weather.code = -1;  // conditions left out
    ui_ambient_comp(&in, UI_AMB_C_WEATHER, false, &c);
    CHECK(c.shown && c.wx_kind == -1 && c.wx_key == 99);
    CHECK_STR(c.line2, "\xE2\x80\x94");
    g_ui.set.on[SET_HOME_WEATHER] = false;
    ui_ambient_comp(&in, UI_AMB_C_WEATHER, false, &c);
    CHECK(!c.shown);

    // The next event: its day in words, today in the hot tone except at night.
    ui_countdown_t e = {.title = "Dentist", .days = 0};
    g_ui.n_countdowns = 1;
    in.next = &e;
    struct {
        int days;
        bool night;
        const char *line2;
        uint8_t tone;
    } days[] = {
        {0, false, "Today", UI_AMB_TONE_HOT},  {0, true, "Today", UI_AMB_TONE_FG2},
        {1, false, "Tomorrow", UI_AMB_TONE_FG2}, {9, false, "In 9 days", UI_AMB_TONE_FG2},
        {-1, false, "\xE2\x80\x94", UI_AMB_TONE_FG2},
    };
    for (size_t i = 0; i < sizeof(days) / sizeof(days[0]); i++) {
        e.days = days[i].days;
        in.night = days[i].night;
        ui_ambient_comp(&in, UI_AMB_C_AGENDA, false, &c);
        CHECK(c.shown);
        CHECK_STR(c.line1, "Dentist");
        CHECK_STR(c.line2, days[i].line2);
        CHECK(c.line2_tone == days[i].tone);
    }
    in.agenda = false;
    ui_ambient_comp(&in, UI_AMB_C_AGENDA, false, &c);
    CHECK(!c.shown);

    // Music: only while playing; the cover by day when one is loaded.
    snprintf(g_ui.media.title, sizeof(g_ui.media.title), "%s", "Midnight City");
    snprintf(g_ui.media.artist, sizeof(g_ui.media.artist), "%s", "M83");
    g_ui.media.has_track = true;
    ui_ambient_comp(&in, UI_AMB_C_MUSIC, false, &c);
    CHECK(!c.shown);
    g_ui.media.playing = true;
    in.night = false;
    in.art = true;
    ui_ambient_comp(&in, UI_AMB_C_MUSIC, false, &c);
    CHECK(c.shown && c.art);
    CHECK_STR(c.line1, "Midnight City");
    CHECK_STR(c.line2, "M83");
    in.night = true;
    ui_ambient_comp(&in, UI_AMB_C_MUSIC, false, &c);
    CHECK(c.shown && !c.art);

    // The row: natural widths when they fit, centred, 56 apart; shrunk alike when they don't.
    int x[UI_AMB_C_COUNT], w[UI_AMB_C_COUNT];
    int one[] = {200};
    ui_ambient_comp_row(one, 1, 800, x, w);
    CHECK(w[0] == 200 && x[0] == 300);
    int two[] = {200, 100};
    ui_ambient_comp_row(two, 2, 800, x, w);
    CHECK(w[0] == 200 && w[1] == 100 && x[0] == (800 - 300 - 56) / 2 && x[1] == x[0] + 200 + 56);
    int wide[] = {400, 400, 400};  // each capped at 320; 960 > 704 - 112: shrunk alike
    ui_ambient_comp_row(wide, 3, 800, x, w);
    CHECK(w[0] == 320 * 592 / 960 && w[1] == w[0] && w[2] == w[0]);
    CHECK(x[0] == (800 - 592 - 112) / 2 && x[2] == x[0] + 2 * (w[0] + 56));
    CHECK(ui_ambient_column_top(3, 480) == (480 - (118 + 3 * 92 - 20)) / 2);
    CHECK(ui_ambient_column_top(0, 480) == (480 - 98) / 2);
}

// ---- the morning summary ------------------------------------------------------------------------
static void test_cards(void)
{
    ui_ambient_in_t in = base();
    ui_ambient_card_t c;
    for (int i = 0; i < UI_AMB_M_COUNT; i++) {
        ui_ambient_card(&in, i, &c);
        CHECK(!c.on);  // nothing to say: left out
    }

    // Weather.
    g_ui.weather.valid = true;
    g_ui.weather.temp = 21.6f;
    g_ui.weather.code = 2;
    g_ui.weather.high = 24.0f;
    g_ui.weather.low = UI_WX_NONE;
    ui_ambient_card(&in, UI_AMB_M_WEATHER, &c);
    CHECK(c.on && c.wx_kind == UI_WX_PARTLY);
    CHECK_STR(c.cap, "WEATHER");
    CHECK_STR(c.main, "22°");
    CHECK_STR(c.sub, "Partly cloudy");
    CHECK_STR(c.sub2, "High 24° · Low \xE2\x80\x94");
    CHECK(c.sub_tone == UI_AMB_TONE_FG && c.sub2_tone == UI_AMB_TONE_FG2);
    in.analog = true;
    ui_ambient_card(&in, UI_AMB_M_WEATHER, &c);
    CHECK_STR(c.main, "22° · Partly cloudy");
    CHECK_STR(c.sub, "High 24° · Low \xE2\x80\x94");
    CHECK(c.sub_tone == UI_AMB_TONE_FG2);
    g_ui.set.on[SET_FAHRENHEIT] = true;
    ui_ambient_card(&in, UI_AMB_M_WEATHER, &c);
    CHECK_STR(c.main, "71° · Partly cloudy");
    g_ui.set.on[SET_FAHRENHEIT] = false;
    in.analog = false;

    // Agenda: today's, then tomorrow's, at most three; unknown days are neither.
    const struct {
        const char *title;
        int days;
    } evs[] = {{"Later", 3}, {"Dentist", 1}, {"Invoice due", 0}, {"Unknown", -1}, {"Call", 0}, {"Gym", 1}};
    g_ui.n_countdowns = 6;
    for (int i = 0; i < 6; i++) {
        snprintf(g_ui.countdowns[i].title, sizeof(g_ui.countdowns[i].title), "%s", evs[i].title);
        g_ui.countdowns[i].days = evs[i].days;
    }
    ui_ambient_card(&in, UI_AMB_M_AGENDA, &c);
    CHECK(c.on && c.n_rows == 3);
    CHECK_STR(c.cap, "TODAY");
    CHECK(c.cap_tone == UI_AMB_TONE_HOT);
    CHECK_STR(c.row[0].title, "Invoice due");
    CHECK_STR(c.row[1].title, "Call");
    CHECK_STR(c.row[2].title, "Dentist");
    // Digital: one heading over the first of tomorrow's.
    CHECK(!c.row[0].when_shown && !c.row[1].when_shown && c.row[2].when_shown);
    CHECK_STR(c.row[2].when, "TOMORROW");
    CHECK(c.row[0].when == NULL);
    in.analog = true;
    ui_ambient_card(&in, UI_AMB_M_AGENDA, &c);
    for (int k = 0; k < 3; k++) CHECK(c.row[k].when_shown);
    CHECK_STR(c.row[0].when, "Today");
    CHECK(c.row[0].when_tone == UI_AMB_TONE_HOT);
    CHECK_STR(c.row[2].when, "Tomorrow");
    CHECK(c.row[2].when_tone == UI_AMB_TONE_FG2);
    in.analog = false;
    // Only tomorrow's: the heading says so.
    g_ui.countdowns[2].days = 2;
    g_ui.countdowns[4].days = 2;
    ui_ambient_card(&in, UI_AMB_M_AGENDA, &c);
    CHECK(c.n_rows == 2);
    CHECK_STR(c.cap, "TOMORROW");
    CHECK(c.cap_tone == UI_AMB_TONE_FG2 && !c.row[1].when_shown);
    in.agenda = false;
    ui_ambient_card(&in, UI_AMB_M_AGENDA, &c);
    CHECK(!c.on);

    // The bus: the soonest departure, "then" the next; old times grey with their age.
    g_ui.transit.n_deps = 2;
    ui_transit_dep_t a = {.route = "105", .label = "Du Parc N", .minutes = {9, 21}, .n_minutes = 2};
    ui_transit_dep_t b = {.route = "80", .label = "Ave du Parc", .minutes = {4, 14}, .n_minutes = 2};
    g_ui.transit.deps[0] = a;
    g_ui.transit.deps[1] = b;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK(c.on);
    CHECK_STR(c.cap, "BUS 80");
    CHECK_STR(c.main, "4");
    CHECK_STR(c.unit, "min");
    CHECK_STR(c.sub, "Ave du Parc");
    CHECK_STR(c.sub2, "then 14 min");
    CHECK(c.main_tone == UI_AMB_TONE_FG && c.sub2_tone == UI_AMB_TONE_FG2);
    in.transit_age_s = UI_TRANSIT_STALE_S + 30;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK_STR(c.sub2, "3 min old");
    CHECK(c.main_tone == UI_AMB_TONE_FG3 && c.sub2_tone == UI_AMB_TONE_ALERT);
    in.transit_age_s = 0;
    g_ui.transit.deps[1].minutes[0] = 0;
    g_ui.transit.deps[1].n_minutes = 1;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK_STR(c.main, "Now");
    CHECK_STR(c.unit, "");
    CHECK_STR(c.sub2, "");
    in.analog = true;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK_STR(c.main, "80 · Now");
    CHECK_STR(c.sub, "Ave du Parc");
    g_ui.transit.deps[1].minutes[0] = 4;
    g_ui.transit.deps[1].n_minutes = 2;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK_STR(c.main, "80 · 4 min");
    CHECK_STR(c.sub, "Ave du Parc · then 14 min");
    in.analog = false;
    // Gone with the computer, the app or the switch.
    g_ui.online = false;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK(!c.on);
    g_ui.online = true;
    g_ui.set.on[SET_TRANSIT_BUSES] = false;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK(!c.on);
    g_ui.set.on[SET_TRANSIT_BUSES] = true;
    in.transit = false;
    ui_ambient_card(&in, UI_AMB_M_BUS, &c);
    CHECK(!c.on);

    // Shopping: how many are left and a peek at the first three.
    const char *texts[] = {"Milk", "Eggs", "Bread", "Coffee", "Rice"};
    const bool done[] = {false, true, false, false, false};
    shop(5, texts, done);
    in.shop_count = 5;
    in.shop_left = 4;  // shopping_left()
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(c.on);
    CHECK_STR(c.cap, "SHOPPING");
    CHECK_STR(c.main, "4");
    CHECK_STR(c.sub, "to buy");
    CHECK(c.sub_tone == UI_AMB_TONE_FG2);
    CHECK_STR(c.sub2, "Milk, Bread, Coffee");
    in.analog = true;
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK_STR(c.main, "4 to buy");
    CHECK_STR(c.sub, "Milk, Bread, Coffee");
    // Long items: the peek is cut, never overflows.
    char longest[SHOP_TEXT_LEN];
    memset(longest, 'x', sizeof(longest) - 1);
    longest[sizeof(longest) - 1] = 0;
    const char *big[] = {longest, longest, longest, longest};
    const bool open[] = {false, false, false, false};
    shop(4, big, open);
    in.shop_count = in.shop_left = 4;
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(strlen(c.sub) == 143);  // 47 + ", " + 47 + ", " + 45: the 144-byte peek, cut
    // ...and the cut falls between characters: here it would land inside the third item's 23rd "é".
    char accents[SHOP_TEXT_LEN] = "";
    for (int i = 0; i < 23; i++) strcat(accents, "é");
    const char *utf8[] = {longest, longest, accents};
    shop(3, utf8, open);
    in.shop_count = in.shop_left = 3;
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(strlen(c.sub) == 98 + 44 && strcmp(c.sub + strlen(c.sub) - 2, "é") == 0);
    in.analog = false;
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(strlen(c.sub2) == 98 + 44 && strcmp(c.sub2 + strlen(c.sub2) - 2, "é") == 0);
    in.analog = true;
    in.shop_count = 4;
    // All done: nothing to say.
    const bool all[] = {true, true, true, true};
    shop(4, big, all);
    in.shop_left = 0;
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(!c.on);
    in.shopping = false;
    shop(4, big, open);
    ui_ambient_card(&in, UI_AMB_M_SHOP, &c);
    CHECK(!c.on);

    // The row of cards: by weight, at most 300 each, 12 apart, centred.
    int x[UI_AMB_M_COUNT], w[UI_AMB_M_COUNT];
    int all4[] = {UI_AMB_M_WEATHER, UI_AMB_M_AGENDA, UI_AMB_M_BUS, UI_AMB_M_SHOP};
    ui_ambient_card_row(all4, 4, 800, x, w);
    int room = 800 - 48 - 36;
    CHECK(w[0] == room * 11 / 42 && w[1] == room * 13 / 42 && w[2] == room * 10 / 42 && w[3] == room * 8 / 42);
    CHECK(x[0] == (800 - (w[0] + w[1] + w[2] + w[3]) - 36) / 2 && x[1] == x[0] + w[0] + 12);
    int solo[] = {UI_AMB_M_BUS};
    ui_ambient_card_row(solo, 1, 800, x, w);
    CHECK(w[0] == 300 && x[0] == 250);
    int pair[] = {UI_AMB_M_AGENDA, UI_AMB_M_SHOP};
    ui_ambient_card_row(pair, 2, 800, x, w);
    CHECK(w[0] == 300 && w[1] == 740 * 8 / 21 && x[0] == (800 - 300 - w[1] - 12) / 2);
}

static void test_alert(void)
{
    CHECK(ui_ambient_alert(true, true, false, 2) == 2);
    CHECK(ui_ambient_alert(true, true, false, -1) == -1);
    CHECK(ui_ambient_alert(false, true, false, 2) == -1);
    CHECK(ui_ambient_alert(true, false, false, 2) == -1);
    CHECK(ui_ambient_alert(true, true, true, 2) == -1);  // do not disturb: the moon instead
}

int main(void)
{
    test_date();
    test_comps();
    test_cards();
    test_alert();
    printf("test_ambient_view: %d checks passed\n", checks);
    return 0;
}
