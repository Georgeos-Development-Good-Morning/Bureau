// Which Wi-Fi network to try next (main/wifi_plan.c): the rounds, the joins from the set-up screen,
// the waits, what a connection teaches and when set-up is offered. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "wifi_plan.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

#define AFTER 60000u  // set-up is offered after this long

static wifi_list_t list(void)
{
    wifi_list_t l = {.version = WIFI_STORE_VERSION};
    CHECK(wifi_list_put(&l, "Home", "homepass1") && wifi_list_put(&l, "Office", "officepw1"));
    CHECK(wifi_list_mark_ok(&l, "Home") && wifi_list_mark_ok(&l, "Office"));
    return l;
}

static bool is(const wifi_try_t *t, const char *ssid, const char *pass, int auth, bool pmf, wifi_from_t from)
{
    return !strcmp(t->ssid, ssid) && !strcmp(t->pass, pass) && t->authmode == auth && t->pmf_required == pmf && t->from == from;
}

static void test_round(void)
{
    wifi_plan_t p;
    wifi_try_t t;
    wifi_list_t l = list();
    l.net[0].authmode = WIFI_MIN_WPA3;
    l.net[0].pmf_required = true;
    wifi_plan_init(&p, "Factory", "factorypw", AFTER, 0);
    // In range first, then the others, then menuconfig's.
    wifi_seen_t seen[] = {{"Home", -50}, {"Stranger", -30}};
    wifi_plan_round(&p, &l, seen, 2);
    CHECK(wifi_plan_next(&p, &l, &t) && is(&t, "Home", "homepass1", WIFI_MIN_WPA3, true, WIFI_FROM_SAVED));
    CHECK(wifi_plan_next(&p, &l, &t) && is(&t, "Office", "officepw1", WIFI_MIN_WPA2, false, WIFI_FROM_SAVED));
    CHECK(wifi_plan_next(&p, &l, &t) && is(&t, "Factory", "factorypw", WIFI_MIN_WPA2, false, WIFI_FROM_MENUCONFIG));
    CHECK(!wifi_plan_next(&p, &l, &t) && !wifi_plan_next(&p, &l, &t));
    // One forgotten during the round is skipped.
    wifi_plan_round(&p, &l, seen, 2);
    CHECK(wifi_plan_next(&p, &l, &t) && wifi_list_forget(&l, "Office"));
    CHECK(wifi_plan_next(&p, &l, &t) && t.from == WIFI_FROM_MENUCONFIG);
    // One forgotten after it was tried moves the others up the list: none of them is skipped, nor
    // tried twice.
    wifi_list_t five = {.version = WIFI_STORE_VERSION};
    static const char *const N[] = {"A", "B", "C", "D", "E"};
    for (int i = 4; i >= 0; i--) CHECK(wifi_list_put(&five, N[i], "password1"));
    for (int i = 4; i >= 0; i--) CHECK(wifi_list_mark_ok(&five, N[i]));  // tried in the order A to E
    wifi_plan_init(&p, "", "", AFTER, 0);
    wifi_plan_round(&p, &five, NULL, 0);
    CHECK(wifi_plan_next(&p, &five, &t) && !strcmp(t.ssid, "A"));
    CHECK(wifi_plan_next(&p, &five, &t) && !strcmp(t.ssid, "B"));
    CHECK(wifi_list_forget(&five, "E") && wifi_list_forget(&five, "B"));
    CHECK(wifi_plan_next(&p, &five, &t) && !strcmp(t.ssid, "C"));
    CHECK(wifi_plan_next(&p, &five, &t) && !strcmp(t.ssid, "D"));
    CHECK(!wifi_plan_next(&p, &five, &t));
    // A short name and password leave nothing of a longer one behind them.
    wifi_plan_init(&p, "F", "abcde", AFTER, 0);
    wifi_list_t none = {.version = WIFI_STORE_VERSION};
    memset(&t, 'x', sizeof(t));
    wifi_plan_round(&p, &none, NULL, 0);
    CHECK(wifi_plan_next(&p, &none, &t) && is(&t, "F", "abcde", WIFI_MIN_WEP, false, WIFI_FROM_MENUCONFIG));
    for (size_t i = 5; i < sizeof(t.pass); i++) CHECK(t.pass[i] == 0);
    // Once saved, the menuconfig network is tried with the saved password only.
    wifi_plan_init(&p, "Home", "oldpass99", AFTER, 0);
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t) && is(&t, "Home", "homepass1", WIFI_MIN_WPA3, true, WIFI_FROM_SAVED));
    CHECK(!wifi_plan_next(&p, &l, &t));
    // Nothing at all.
    wifi_plan_init(&p, "", "", AFTER, 0);
    CHECK(wifi_plan_any(&p, &l) && !wifi_plan_any(&p, &none));
    wifi_plan_round(&p, &none, NULL, 0);
    CHECK(!wifi_plan_next(&p, &none, &t));
}

static void test_join(void)
{
    wifi_plan_t p;
    wifi_try_t t;
    wifi_list_t l = list();
    wifi_plan_init(&p, "Factory", "factorypw", AFTER, 0);
    wifi_plan_join(&p, &l, "Home", "typedpass", WIFI_MIN_WPA2, &t);
    CHECK(is(&t, "Home", "typedpass", WIFI_MIN_WPA2, false, WIFI_FROM_SETUP));
    // No password typed: the saved one, whatever the scan saw; an open network with that name must
    // not replace it.
    static const char *const NONE[] = {NULL, ""};
    for (int i = 0; i < 2; i++) {
        wifi_plan_join(&p, &l, "Home", NONE[i], WIFI_MIN_OPEN, &t);
        CHECK(is(&t, "Home", "homepass1", WIFI_MIN_WPA2, false, WIFI_FROM_SETUP));
        wifi_plan_join(&p, &l, "Factory", NONE[i], WIFI_MIN_WPA2, &t);
        CHECK(is(&t, "Factory", "factorypw", WIFI_MIN_WPA2, false, WIFI_FROM_SETUP));
        wifi_plan_join(&p, &l, "Cafe", NONE[i], WIFI_MIN_OPEN, &t);
        CHECK(is(&t, "Cafe", "", WIFI_MIN_OPEN, false, WIFI_FROM_SETUP));
    }
    wifi_plan_join(&p, &l, "Cafe", "cafepass1", WIFI_MIN_WPA3, &t);
    CHECK(is(&t, "Cafe", "cafepass1", WIFI_MIN_WPA3, true, WIFI_FROM_SETUP));
    // A raw 64-digit key and a 32-byte name fit whole.
    const char *ssid = "12345678901234567890123456789012";
    const char *psk = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    wifi_plan_join(&p, &l, ssid, psk, WIFI_MIN_WPA2, &t);
    CHECK(is(&t, ssid, psk, WIFI_MIN_WPA2, false, WIFI_FROM_SETUP));
}

static void test_connected(void)
{
    wifi_plan_t p;
    wifi_try_t t;
    wifi_list_t l = list();
    wifi_plan_init(&p, "Factory", "factorypw", AFTER, 0);
    // A round: the one that worked last needs no write; another one does.
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t) && !strcmp(t.ssid, "Office"));
    CHECK(wifi_plan_connected(&p, &l, &t, false) == WIFI_KEEP_AS_IS);
    // WPA3 seen: asked for from now on, saved once.
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_SAVE);
    CHECK(l.net[1].authmode == WIFI_MIN_WPA3 && l.net[1].pmf_required && wifi_list_valid(&l));
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t) && t.authmode == WIFI_MIN_WPA3 && t.pmf_required);
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_AS_IS);
    CHECK(wifi_plan_next(&p, &l, &t) && !strcmp(t.ssid, "Home"));
    CHECK(wifi_plan_connected(&p, &l, &t, false) == WIFI_KEEP_SAVE && l.net[0].last_ok == l.seq);
    // Menuconfig's is not copied into the list by a round; forgotten while it connected stays so.
    CHECK(wifi_plan_next(&p, &l, &t) && t.from == WIFI_FROM_MENUCONFIG);
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_AS_IS && l.n == 2);
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t) && wifi_list_forget(&l, t.ssid));
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_AS_IS && l.n == 1);

    // A join is always kept, with its password, as the first choice.
    wifi_plan_join(&p, &l, "Cafe", "cafepass1", WIFI_MIN_WPA2, &t);
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_SAVE);
    int i = wifi_list_find(&l, "Cafe");
    CHECK(i >= 0 && !strcmp(l.net[i].pass, "cafepass1") && l.net[i].authmode == WIFI_MIN_WPA3 && l.net[i].pmf_required);
    CHECK(l.net[i].last_ok == l.seq && wifi_list_valid(&l));
    // An open network has no WPA3 to learn (the list would be refused at the next start).
    wifi_plan_join(&p, &l, "Open", NULL, WIFI_MIN_OPEN, &t);
    CHECK(wifi_plan_connected(&p, &l, &t, true) == WIFI_KEEP_SAVE && wifi_list_valid(&l));
    // One the list can't hold.
    wifi_plan_join(&p, &l, "Cafe", "short", WIFI_MIN_WPA2, &t);
    strcpy(t.pass, "2short");
    CHECK(wifi_plan_connected(&p, &l, &t, false) == WIFI_KEEP_REFUSED);
}

static void test_waits(void)
{
    wifi_plan_t p;
    wifi_list_t l = list();
    wifi_plan_init(&p, "", "", AFTER, 0);
    static const uint32_t S[] = {1, 2, 4, 8, 16, 30, 30, 30};
    for (int i = 0; i < 8; i++) CHECK(wifi_plan_wait_ms(&p) == S[i] * 1000);
    wifi_plan_lost(&p);
    CHECK(wifi_plan_wait_ms(&p) == 1000 && wifi_plan_wait_ms(&p) == 2000);
    wifi_try_t t;
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t));
    wifi_plan_connected(&p, &l, &t, false);
    CHECK(wifi_plan_wait_ms(&p) == 1000);
}

// Asked the way net.c does when the screen can open: offered, and the one offer is used.
static bool offer(wifi_plan_t *p, const wifi_list_t *l, uint32_t now)
{
    if (!wifi_plan_offer_due(p, l, now)) return false;
    wifi_plan_offered(p);
    return true;
}

static void test_offer(uint32_t t0)
{
    wifi_plan_t p;
    wifi_try_t t;
    wifi_list_t l = list(), none = {.version = WIFI_STORE_VERSION};
    // No network: at once, once.
    wifi_plan_init(&p, "", "", AFTER, t0);
    CHECK(offer(&p, &none, t0) && !offer(&p, &none, t0 + 1));
    // Networks that don't answer: after the delay, once.
    wifi_plan_init(&p, "", "", AFTER, t0);
    CHECK(!offer(&p, &l, t0 + AFTER - 1));
    CHECK(offer(&p, &l, t0 + AFTER) && !offer(&p, &l, t0 + 2 * AFTER));
    wifi_plan_init(&p, "Factory", "factorypw", AFTER, t0);
    CHECK(!offer(&p, &none, t0) && offer(&p, &none, t0 + AFTER));
    // The screen could not open (pairing was up): still due, until it did.
    wifi_plan_init(&p, "", "", AFTER, t0);
    for (int i = 0; i < 5; i++) CHECK(wifi_plan_offer_due(&p, &l, t0 + AFTER + i * 10000u));
    CHECK(offer(&p, &l, t0 + 2 * AFTER) && !wifi_plan_offer_due(&p, &l, t0 + 3 * AFTER));
    // Once one has worked, a failed round later is an outage, not a board to set up: however it
    // connected, by itself or from the set-up screen.
    for (int from_setup = 0; from_setup < 2; from_setup++) {
        wifi_plan_init(&p, "", "", AFTER, t0);
        wifi_plan_round(&p, &l, NULL, 0);
        if (from_setup) wifi_plan_join(&p, &l, "Cafe", "cafepass1", WIFI_MIN_WPA2, &t);
        else CHECK(wifi_plan_next(&p, &l, &t));
        CHECK(wifi_plan_connected(&p, &l, &t, false) != WIFI_KEEP_REFUSED);
        wifi_plan_lost(&p);
        CHECK(!offer(&p, &l, t0 + 100 * AFTER));
    }
    // One that connected but could not be kept is gone with the connection: set-up is still offered.
    wifi_plan_init(&p, "", "", AFTER, t0);
    wifi_plan_join(&p, &l, "Cafe", "cafepass1", WIFI_MIN_WPA2, &t);
    t.ssid[0] = 0;  // a name the list refuses
    CHECK(wifi_plan_connected(&p, &l, &t, false) == WIFI_KEEP_REFUSED);
    wifi_plan_lost(&p);
    CHECK(offer(&p, &l, t0 + AFTER));
}

// The router starts slower than the board after a power cut: the board offers set-up, and the
// saved network, once it answers, is joined without anyone closing that screen.
static void test_slow_router(uint32_t t0)
{
    wifi_plan_t p;
    wifi_try_t t;
    wifi_list_t l = list();
    wifi_plan_init(&p, "", "", AFTER, t0);
    uint32_t now = t0;
    bool offered = false;
    for (int round = 0; round < 20; round++) {
        CHECK(wifi_plan_hold_ms(&p, now) == 0);  // never held: nobody is there
        wifi_plan_round(&p, &l, NULL, 0);
        while (wifi_plan_next(&p, &l, &t)) now += 5000;  // none answers
        if (offer(&p, &l, now)) {
            CHECK(!offered);
            offered = true;
            wifi_plan_setup_opened(&p, true, now);
        }
        now += wifi_plan_wait_ms(&p);
    }
    CHECK(offered);
    // The router is back.
    wifi_plan_round(&p, &l, NULL, 0);
    CHECK(wifi_plan_next(&p, &l, &t) && wifi_plan_connected(&p, &l, &t, false) != WIFI_KEEP_REFUSED);
    CHECK(wifi_plan_setup_done(&p));
    wifi_plan_setup_closed(&p);
    CHECK(!wifi_plan_setup_done(&p) && wifi_plan_hold_ms(&p, now) == 0);
    // Lost again: the rounds go on, with no screen.
    wifi_plan_lost(&p);
    CHECK(wifi_plan_hold_ms(&p, now) == 0 && !offer(&p, &l, now + 100 * AFTER));
}

// Someone using the screen, whoever opened it, holds the rounds until a minute after the last touch.
static void test_setup_in_use(uint32_t t0)
{
    for (int by_itself = 0; by_itself < 2; by_itself++) {
        wifi_plan_t p;
        wifi_plan_init(&p, "", "", AFTER, t0);
        uint32_t now = t0 + AFTER;
        wifi_plan_setup_opened(&p, by_itself, now);
        // Opening it by hand is already a touch.
        CHECK(wifi_plan_hold_ms(&p, now) == (by_itself ? 0 : WIFI_SETUP_HOLD_MS));
        CHECK(wifi_plan_setup_done(&p) == (bool)by_itself);
        now += 10000;
        wifi_plan_setup_touched(&p, now);
        CHECK(wifi_plan_hold_ms(&p, now) == WIFI_SETUP_HOLD_MS);
        now += 50000;
        CHECK(wifi_plan_hold_ms(&p, now) == WIFI_SETUP_HOLD_MS - 50000);
        wifi_plan_setup_touched(&p, now);  // each touch starts the minute again
        CHECK(wifi_plan_hold_ms(&p, now + WIFI_SETUP_HOLD_MS - 1) == 1);
        // They left it open: the rounds go on, and the screen stays to show what came of them.
        now += WIFI_SETUP_HOLD_MS;
        CHECK(!wifi_plan_setup_done(&p));
        CHECK(wifi_plan_hold_ms(&p, now) == 0);
        // One touch doesn't keep a screen the board opened for good; one somebody opened stays.
        CHECK(wifi_plan_setup_done(&p) == (bool)by_itself);
        // 49.7 days later, when the clock has come round to that touch.
        CHECK(wifi_plan_hold_ms(&p, now - WIFI_SETUP_HOLD_MS + 5) == 0);
        wifi_plan_setup_touched(&p, now);
        CHECK(wifi_plan_hold_ms(&p, now) == WIFI_SETUP_HOLD_MS);
        wifi_plan_setup_closed(&p);
        CHECK(wifi_plan_hold_ms(&p, now) == 0 && !wifi_plan_setup_done(&p));
        // Opened by the board later: the earlier use doesn't count.
        wifi_plan_setup_opened(&p, true, now);
        CHECK(wifi_plan_hold_ms(&p, now) == 0 && wifi_plan_setup_done(&p));
    }
}

int main(void)
{
    test_round();
    test_join();
    test_connected();
    test_waits();
    // The second start: the clock wraps on the way.
    for (int i = 0; i < 2; i++) {
        uint32_t t0 = i ? 0xFFFFFF00u : 0;
        test_offer(t0);
        test_slow_router(t0);
        test_setup_in_use(t0);
    }
    test_slow_router(0u - AFTER - 10000);
    test_setup_in_use(0u - AFTER - 70000);
    printf("test_wifi_plan: %d checks passed\n", checks);
    return 0;
}
