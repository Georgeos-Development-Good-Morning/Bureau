// Host tests for the security pieces: the DNS-rebinding Host check and the
// per-peer pause after a wrong token (hub_host_allowed and hub_auth_* in
// main/hub_proto.c), the pairing book (main/pair_book.c: the code on the
// screen, who may sign in and what a failed save leaves), and the saved Wi-Fi networks (main/wifi_store.c). Built by
// build.sh with ASan/UBSan.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hub_proto.h"
#include "pair_book.h"
#include "wifi_store.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static void test_host(void)
{
    const char *h = "bureau", *ip = "192.168.1.42";
    // Allowed: no Host (curl -0, the companion's tools), the mDNS name, the bare name, the IP.
    CHECK(hub_host_allowed(NULL, h, ip));
    CHECK(hub_host_allowed("", h, ip));
    CHECK(hub_host_allowed("bureau.local", h, ip));
    CHECK(hub_host_allowed("BUREAU.Local", h, ip));
    CHECK(hub_host_allowed("bureau.local.", h, ip));
    CHECK(hub_host_allowed("bureau.local:80", h, ip));
    CHECK(hub_host_allowed("bureau.local:8080", h, ip));
    CHECK(hub_host_allowed("bureau.local.:80", h, ip));
    CHECK(hub_host_allowed("bureau", h, ip));
    CHECK(hub_host_allowed("bureau:80", h, ip));
    CHECK(hub_host_allowed("192.168.1.42", h, ip));
    CHECK(hub_host_allowed("192.168.1.42:80", h, ip));
    // Another configured hostname.
    CHECK(hub_host_allowed("desk-2.local", "desk-2", ip));
    CHECK(!hub_host_allowed("bureau.local", "desk-2", ip));
    // Refused: anything an attacker's page could be served from.
    CHECK(!hub_host_allowed("evil.example", h, ip));
    CHECK(!hub_host_allowed("evil.example:80", h, ip));
    CHECK(!hub_host_allowed("bureau.local.evil.example", h, ip));
    CHECK(!hub_host_allowed("bureau.evil.example", h, ip));
    CHECK(!hub_host_allowed("xbureau.local", h, ip));
    CHECK(!hub_host_allowed("bureaux.local", h, ip));
    CHECK(!hub_host_allowed("bureau.localx", h, ip));
    CHECK(!hub_host_allowed("bureau.lan", h, ip));
    CHECK(!hub_host_allowed(".local", h, ip));
    CHECK(!hub_host_allowed("local", h, ip));
    CHECK(!hub_host_allowed("192.168.1.4", h, ip));
    CHECK(!hub_host_allowed("192.168.1.420", h, ip));
    CHECK(!hub_host_allowed("192.168.1.42.nip.io", h, ip));
    CHECK(!hub_host_allowed("[::1]", h, ip));
    CHECK(!hub_host_allowed("[fe80::1]:80", h, ip));
    CHECK(!hub_host_allowed("localhost", h, ip));
    CHECK(!hub_host_allowed("127.0.0.1", h, ip));
    // Malformed ports and separators.
    CHECK(!hub_host_allowed("bureau.local:", h, ip));
    CHECK(!hub_host_allowed("bureau.local:80a", h, ip));
    CHECK(!hub_host_allowed("bureau.local:123456", h, ip));
    CHECK(!hub_host_allowed("bureau.local:80:80", h, ip));
    CHECK(!hub_host_allowed(":80", h, ip));
    CHECK(!hub_host_allowed(".", h, ip));
    CHECK(!hub_host_allowed("bureau.local ", h, ip));
    CHECK(!hub_host_allowed("bureau.local\t", h, ip));
    // No IP yet (or 0.0.0.0): only the names.
    CHECK(hub_host_allowed("bureau.local", h, ""));
    CHECK(!hub_host_allowed("0.0.0.0", h, "0.0.0.0"));
    CHECK(hub_host_allowed("", NULL, NULL));
    CHECK(!hub_host_allowed("bureau.local", NULL, NULL));
    CHECK(!hub_host_allowed("bureau.local", "", ""));
    // Very long values.
    char big[400];
    memset(big, 'a', sizeof(big) - 1);
    big[sizeof(big) - 1] = 0;
    CHECK(!hub_host_allowed(big, h, ip));
    // Fuzz: random bytes never crash and only exact matches pass.
    srand(7);
    for (int n = 0; n < 200000; n++) {
        char s[24];
        int len = rand() % (int)sizeof(s);
        for (int i = 0; i < len; i++) s[i] = (char)("bureau.locl:0123456789.-[]ABx"[rand() % 29]);
        s[len] = 0;
        bool ok = hub_host_allowed(s, h, ip);
        if (ok && len > 0) {  // "" is "no Host header": allowed
            // Whatever passed must be one of the allowed shapes.
            char name[24];
            strcpy(name, s);
            char *colon = strchr(name, ':');
            if (colon) *colon = 0;
            size_t k = strlen(name);
            if (k && name[k - 1] == '.') name[k - 1] = 0;
            for (char *p = name; *p; p++) *p = (char)(*p >= 'A' && *p <= 'Z' ? *p + 32 : *p);
            CHECK(!strcmp(name, "bureau") || !strcmp(name, "bureau.local") || !strcmp(name, ip));
        }
        checks++;
    }
}

// The pause after a wrong token belongs to the peer that sent it (hub_auth_* in hub_proto.c).
static void test_auth(void)
{
    hub_auth_t a;
    const uint32_t companion = 0x0A00000Au, guesser = 0x0A000063u;
    const uint32_t t = 5000, pause = HUB_AUTH_PAUSE_MS;
    const int slots = HUB_AUTH_PEERS;

    // A right token signs in; a wrong one is refused and starts its sender's pause.
    memset(&a, 0, sizeof(a));
    CHECK(hub_auth_attempt(&a, companion, t, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, guesser, t, false) == HUB_TOKEN_BAD);
    // During the pause the guesser gets no other guess, right or wrong, and can't prolong it...
    CHECK(hub_auth_attempt(&a, guesser, t + 1, false) == HUB_TOKEN_PAUSED);
    CHECK(hub_auth_attempt(&a, guesser, t + 500, true) == HUB_TOKEN_PAUSED);
    CHECK(hub_auth_attempt(&a, guesser, t + pause - 1, false) == HUB_TOKEN_PAUSED);
    // ...while everybody else signs in as usual. (This used to be one pause for all: a host
    // sending wrong tokens in a loop kept the real companion, pairing and updates out.)
    CHECK(!hub_auth_paused(&a, companion, t + 1));
    CHECK(hub_auth_attempt(&a, companion, t + 1, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, companion, t + pause - 1, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, guesser, t + pause, true) == HUB_TOKEN_OK);  // over, on time

    // A host guessing every millisecond for a minute: one guess a second is looked at, and
    // the companion (and a check that can't tell its peer, address 0) is never refused.
    memset(&a, 0, sizeof(a));
    int looked_at = 0;
    for (uint32_t ms = 0; ms < 60000; ms++) {
        if (hub_auth_attempt(&a, guesser, t + ms, false) == HUB_TOKEN_BAD) looked_at++;
        if (ms % 7 == 0) CHECK(hub_auth_attempt(&a, companion, t + ms, true) == HUB_TOKEN_OK);
        if (ms % 13 == 0) CHECK(!hub_auth_paused(&a, 0, t + ms));
    }
    CHECK(looked_at == 60);

    // Peers whose address isn't known (0) share one pause, apart from everyone else's.
    memset(&a, 0, sizeof(a));
    CHECK(hub_auth_attempt(&a, 0, t, false) == HUB_TOKEN_BAD);
    CHECK(hub_auth_attempt(&a, 0, t + 10, true) == HUB_TOKEN_PAUSED);
    CHECK(hub_auth_attempt(&a, companion, t + 10, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, 0, t + pause, true) == HUB_TOKEN_OK);

    // A wrong pairing code is noted directly; noted again during a pause, the pause restarts.
    memset(&a, 0, sizeof(a));
    hub_auth_note_bad(&a, guesser, t);
    CHECK(hub_auth_paused(&a, guesser, t) && hub_auth_paused(&a, guesser, t + pause - 1));
    CHECK(!hub_auth_paused(&a, guesser, t + pause));
    hub_auth_note_bad(&a, guesser, t + 2000);
    hub_auth_note_bad(&a, guesser, t + 2600);
    CHECK(hub_auth_paused(&a, guesser, t + 2600 + pause - 1) && !hub_auth_paused(&a, guesser, t + 2600 + pause));
    CHECK(!hub_auth_paused(&a, companion, t + 2601));

    // The millisecond clock wrapping around changes nothing.
    memset(&a, 0, sizeof(a));
    uint32_t w = 0xFFFFFF00u;
    CHECK(hub_auth_attempt(&a, guesser, w, false) == HUB_TOKEN_BAD);
    CHECK(hub_auth_attempt(&a, guesser, w + pause - 1, true) == HUB_TOKEN_PAUSED);  // wraps
    CHECK(hub_auth_attempt(&a, companion, w + pause - 1, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, guesser, w + pause, true) == HUB_TOKEN_OK);

    // As many guessers as there are slots: each has its own pause, nobody else is affected.
    memset(&a, 0, sizeof(a));
    for (int i = 0; i < slots; i++) CHECK(hub_auth_attempt(&a, 100 + (uint32_t)i, t + (uint32_t)i, false) == HUB_TOKEN_BAD);
    for (int i = 0; i < slots; i++) CHECK(hub_auth_paused(&a, 100 + (uint32_t)i, t + 10));
    CHECK(hub_auth_attempt(&a, companion, t + 10, true) == HUB_TOKEN_OK);
    // One guesser more: its guess is looked at, then everybody waits, as with one shared
    // pause, so that many addresses don't buy many guesses.
    CHECK(hub_auth_attempt(&a, 200, t + 20, false) == HUB_TOKEN_BAD);
    CHECK(hub_auth_attempt(&a, companion, t + 21, true) == HUB_TOKEN_PAUSED);
    CHECK(hub_auth_attempt(&a, 201, t + 21, false) == HUB_TOKEN_PAUSED);  // an address never seen
    CHECK(hub_auth_paused(&a, 0, t + 500) && hub_auth_paused(&a, 100, t + 500));
    CHECK(hub_auth_paused(&a, companion, t + 20 + pause - 1));
    CHECK(hub_auth_attempt(&a, companion, t + 20 + pause, true) == HUB_TOKEN_OK);
    CHECK(hub_auth_attempt(&a, 201, t + 20 + pause, true) == HUB_TOKEN_OK);

    // Slots come back when their pauses are over: the next eight guessers fit again.
    memset(&a, 0, sizeof(a));
    for (int i = 0; i < slots; i++) CHECK(hub_auth_attempt(&a, 100 + (uint32_t)i, t, false) == HUB_TOKEN_BAD);
    for (int i = 0; i < slots; i++) CHECK(hub_auth_attempt(&a, 300 + (uint32_t)i, t + pause, false) == HUB_TOKEN_BAD);
    CHECK(hub_auth_attempt(&a, companion, t + pause + 1, true) == HUB_TOKEN_OK);
    // And one peer guessing again and again only ever holds one of them.
    memset(&a, 0, sizeof(a));
    for (uint32_t k = 0; k < 50; k++) CHECK(hub_auth_attempt(&a, guesser, t + k * pause, false) == HUB_TOKEN_BAD);
    for (int i = 0; i < slots - 1; i++) CHECK(hub_auth_attempt(&a, 100 + (uint32_t)i, t + 49 * pause + 1, false) == HUB_TOKEN_BAD);
    CHECK(hub_auth_attempt(&a, companion, t + 49 * pause + 2, true) == HUB_TOKEN_OK);

    // A guesser with hundreds of addresses, four tries every millisecond for half a minute:
    // slots + 1 guesses a second are looked at in all, however it spreads them.
    memset(&a, 0, sizeof(a));
    srand(5);
    looked_at = 0;
    for (uint32_t ms = 0; ms < 30000; ms++) {
        for (int k = 0; k < 4; k++) {
            if (hub_auth_attempt(&a, 1000 + (uint32_t)(rand() % 500), t + ms, false) == HUB_TOKEN_BAD) looked_at++;
        }
    }
    CHECK(looked_at > 30 && looked_at <= (slots + 1) * 30);

    // Random peers, times and tokens (starting just before the clock wraps). Whatever
    // happens: no address gets a second guess within its pause, slot or no slot; and a peer
    // is refused only for its own wrong guess, or when more addresses than there are slots
    // guessed wrong within the last two pauses.
    enum { PEERS = 12 };
    uint32_t last_bad[PEERS] = {0};
    bool had_bad[PEERS] = {false};
    memset(&a, 0, sizeof(a));
    uint32_t now = 0xFFFF0000u;
    int refused = 0, everybody = 0;
    for (int n = 0; n < 400000; n++) {
        now += (uint32_t)(rand() % 3 ? rand() % 40 : rand() % 1500);
        int p = rand() % (n % 5000 < 2500 ? PEERS : 4);  // crowded, then calm
        bool own = had_bad[p] && (uint32_t)(now - last_bad[p]) < pause;
        hub_token_result_t r = hub_auth_attempt(&a, 50 + (uint32_t)p, now, rand() % 4 == 0);
        if (own) CHECK(r == HUB_TOKEN_PAUSED);
        if (r == HUB_TOKEN_PAUSED) {
            refused++;
            int recent = 0;
            for (int k = 0; k < PEERS; k++) recent += had_bad[k] && (uint32_t)(now - last_bad[k]) < 2 * pause;
            if (!own) {
                CHECK(recent > slots);
                everybody++;
            }
        } else if (r == HUB_TOKEN_BAD) {
            had_bad[p] = true;
            last_bad[p] = now;
        }
    }
    CHECK(refused > 1000 && everybody > 100 && everybody < refused);
}

// What is queued for the companion (an `action` from the UI task, `welcome`, `diag`) is only
// sent while the session it was queued for is the one signed in. The check used to be "this
// socket number is some WebSocket", which a new, unauthenticated one could be by then.
static void test_session(void)
{
    // The companion is socket 54, session 3; the user taps a shortcut.
    CHECK(hub_session_current(54, 3, 54, 3));
    // It drops before the send runs (nobody signed in, the session number moved on): whoever
    // connects next and is given number 54 gets nothing.
    CHECK(!hub_session_current(54, 3, -1, 4));
    // A companion signs in on that very number meanwhile: not its action either.
    CHECK(!hub_session_current(54, 3, 54, 5));
    // Or on another number.
    CHECK(!hub_session_current(54, 3, 55, 5));
    // Tapped while nobody was signed in.
    CHECK(!hub_session_current(-1, 4, -1, 4));
    // The UI task read the two halves on either side of a change: an old socket with the
    // new session number, a new socket with the old one.
    CHECK(!hub_session_current(54, 4, -1, 4));
    CHECK(!hub_session_current(55, 3, 55, 5));
    CHECK(hub_session_current(55, 5, 55, 5));
    // The session number wrapping around.
    CHECK(hub_session_current(54, 0xFFFFFFFFu, 54, 0xFFFFFFFFu) && !hub_session_current(54, 0xFFFFFFFFu, 54, 0));
}

static void test_pair_sm(void)
{
    pair_sm_t s;
    memset(&s, 0, sizeof(s));
    uint32_t t = 1000;
    CHECK(pair_sm_try(&s, "123456", t) == PAIR_CLOSED);  // no code on screen
    CHECK(!pair_sm_open(&s, "12345", t));                  // not 6 digits
    CHECK(!pair_sm_open(&s, "12345a", t));
    CHECK(!pair_sm_open(&s, NULL, t));
    CHECK(pair_sm_open(&s, "123456", t));
    CHECK(pair_sm_code_left_s(&s, t) == 120);
    CHECK(pair_sm_code_left_s(&s, t + 119001) == 1);
    CHECK(pair_sm_try(&s, "654321", t + 10) == PAIR_WRONG);
    CHECK(pair_sm_try(&s, "", t + 10) == PAIR_WRONG);
    CHECK(pair_sm_try(&s, NULL, t + 10) == PAIR_WRONG);
    CHECK(pair_sm_try(&s, "1234567", t + 10) == PAIR_WRONG);  // a longer guess is wrong
    CHECK(pair_sm_try(&s, "123456", t + 20) == PAIR_OK);
    CHECK(pair_sm_try(&s, "123456", t + 30) == PAIR_CLOSED);  // single use
    CHECK(!s.active && s.code[0] == 0);                         // the code is wiped

    // Expiry after 2 minutes.
    CHECK(pair_sm_open(&s, "000042", t));
    CHECK(pair_sm_try(&s, "000042", t + PAIR_VALID_MS) == PAIR_CLOSED);
    CHECK(pair_sm_code_left_s(&s, t + PAIR_VALID_MS) == 0);
    CHECK(pair_sm_try(&s, "000042", t + PAIR_VALID_MS + 1) == PAIR_CLOSED);

    // Closing the screen ends the code.
    CHECK(pair_sm_open(&s, "999999", t));
    pair_sm_close(&s);
    CHECK(pair_sm_try(&s, "999999", t + 1) == PAIR_CLOSED);

    // Five wrong codes: burned and locked for a minute; reopening doesn't reset it.
    CHECK(pair_sm_open(&s, "111111", t));
    for (int i = 0; i < PAIR_MAX_FAILS - 1; i++) CHECK(pair_sm_try(&s, "222222", t + 100 + i) == PAIR_WRONG);
    CHECK(pair_sm_try(&s, "222222", t + 200) == PAIR_LOCKED);
    CHECK(pair_sm_try(&s, "111111", t + 300) == PAIR_LOCKED);  // even the right code now
    CHECK(!pair_sm_can_open(&s, t + 300));
    CHECK(!pair_sm_open(&s, "333333", t + 300));
    pair_sm_close(&s);
    CHECK(!pair_sm_can_open(&s, t + 200 + PAIR_LOCK_MS - 1));
    CHECK(pair_sm_lock_left_s(&s, t + 200) == PAIR_LOCK_MS / 1000);
    CHECK(pair_sm_lock_left_s(&s, t + 200 + PAIR_LOCK_MS) == 0);
    CHECK(pair_sm_try(&s, "111111", t + 200 + PAIR_LOCK_MS) == PAIR_CLOSED);  // lock over, old code gone
    CHECK(pair_sm_open(&s, "333333", t + 200 + PAIR_LOCK_MS));
    CHECK(s.fails == 0);
    CHECK(pair_sm_try(&s, "333333", t + 200 + PAIR_LOCK_MS + 5) == PAIR_OK);

    // Crossing the old 32-bit boundary still permits an unexpired code.
    uint64_t w = UINT32_MAX - 15;
    CHECK(pair_sm_open(&s, "424242", w));
    CHECK(pair_sm_try(&s, "424242", w + 100) == PAIR_OK);
    CHECK(pair_sm_open(&s, "424242", w));
    CHECK(pair_sm_code_left_s(&s, w + (1ULL << 32)) == 0);
    CHECK(!s.active && !s.code[0]);
    CHECK(pair_sm_try(&s, "424242", w + (1ULL << 32)) == PAIR_CLOSED);

    // A random guesser: 5 tries per code, then a minute's wait. Each code is
    // right with probability 5e-6, so a long run must essentially never win.
    srand(11);
    int wins = 0;
    uint32_t now = 5000;
    for (int round = 0; round < 2000; round++) {
        char code[7];
        while (!pair_code_from_random((uint32_t)rand() * 2654435761u, code)) {
        }
        CHECK(pair_sm_open(&s, code, now));
        pair_result_t r = PAIR_WRONG;
        for (int k = 0; k < 10 && r == PAIR_WRONG; k++) {
            char g[12];
            snprintf(g, sizeof(g), "%06d", rand() % 1000000);
            r = pair_sm_try(&s, g, now + (uint32_t)k);
            if (r == PAIR_OK) wins++;
        }
        CHECK(r == PAIR_LOCKED || r == PAIR_OK);
        now += PAIR_LOCK_MS + 10;
    }
    CHECK(wins <= 1);
}

static void test_pair_code(void)
{
    char c[7];
    CHECK(pair_code_from_random(0, c) && !strcmp(c, "000000"));
    CHECK(pair_code_from_random(42, c) && !strcmp(c, "000042"));
    CHECK(pair_code_from_random(1999999, c) && !strcmp(c, "999999"));
    CHECK(pair_code_from_random(4293999999u, c) && !strcmp(c, "999999"));
    CHECK(!pair_code_from_random(4294000000u, c));  // would favour low codes
    CHECK(!pair_code_from_random(0xFFFFFFFFu, c));
    // Every accepted value is 6 digits.
    for (uint32_t r = 0; r < 4294000000u; r += 7777777u) {
        CHECK(pair_code_from_random(r, c) && strlen(c) == 6);
    }
}

// The flash behind the book: what it last kept, and whether it takes the next write.
static pair_list_t s_flash;
static bool s_flash_fails;
static int s_saves;
static bool flash_save(const pair_list_t *l)
{
    s_saves++;
    if (s_flash_fails) return false;
    s_flash = *l;
    return true;
}

static void book_new(pair_book_t *b)
{
    memset(&s_flash, 0, sizeof(s_flash));
    s_flash_fails = false;
    s_saves = 0;
    pair_book_init(b, NULL, flash_save);
}

// The board restarts: the book is what the flash kept.
static void book_restart(pair_book_t *b)
{
    pair_list_t saved = s_flash;
    pair_book_init(b, &saved, flash_save);
}

// `name` types the right code. Its token is 32 bytes of `seed`.
static pair_result_t book_pair(pair_book_t *b, const char *name, int seed, char token[PAIR_TOKEN_HEX + 1])
{
    uint8_t raw[PAIR_TOKEN_BYTES];
    memset(raw, seed, sizeof(raw));
    CHECK(pair_book_open(b, "424242", 1000));
    return pair_book_attempt(b, "424242", name, raw, 1001, token);
}

static const char *book_name(const pair_book_t *b, int i)
{
    static char names[PAIR_MAX_COMPANIONS][PAIR_NAME_LEN];
    return i < pair_book_names(b, names, PAIR_MAX_COMPANIONS) ? names[i] : "";
}

static int book_count(const pair_book_t *b)
{
    char names[PAIR_MAX_COMPANIONS][PAIR_NAME_LEN];
    return pair_book_names(b, names, PAIR_MAX_COMPANIONS);
}

typedef char token_t[PAIR_TOKEN_HEX + 1];

static void test_book_pairing(void)
{
    pair_book_t b;
    token_t t[6];
    book_new(&b);
    CHECK(pair_book_empty(&b) && !pair_book_token_ok(&b, "") && !pair_book_token_ok(&b, NULL));

    // A wrong code changes nothing; the right one hands out a token that works.
    uint8_t raw[PAIR_TOKEN_BYTES] = {0};
    CHECK(pair_book_attempt(&b, "424242", "laptop", raw, 900, t[0]) == PAIR_CLOSED);
    CHECK(pair_book_open(&b, "111111", 900));
    CHECK(pair_book_attempt(&b, "424242", "laptop", raw, 900, t[0]) == PAIR_WRONG);
    CHECK(s_saves == 0 && pair_book_epoch(&b) == 0 && pair_book_empty(&b));
    CHECK(book_pair(&b, "laptop", 0xA0, t[0]) == PAIR_OK);
    CHECK(strlen(t[0]) == PAIR_TOKEN_HEX && !strncmp(t[0], "a0a0", 4) && pair_book_token_ok(&b, t[0]));
    CHECK(pair_book_epoch(&b) == 1 && !pair_book_empty(&b) && s_saves == 1);
    CHECK(!pair_book_token_ok(&b, "") && !pair_book_token_ok(&b, NULL));  // empty slots never match
    token_t part;
    memcpy(part, t[0], sizeof(part));
    part[PAIR_TOKEN_HEX - 1] = 0;
    CHECK(!pair_book_token_ok(&b, part));  // a prefix is not the token

    // The screen says who paired, until the next code is shown.
    pair_status_t st;
    pair_book_status(&b, 1002, &st);
    CHECK(st.just_paired && !strcmp(st.paired_name, "laptop") && !st.active && st.code_left_s == 0 && !st.locked);
    CHECK(pair_book_open(&b, "424242", 2000));
    pair_book_status(&b, 2000, &st);
    CHECK(!st.just_paired && st.active && st.code_left_s == 120);
    pair_book_close(&b);
    pair_book_status(&b, 2001, &st);
    CHECK(!st.active);

    // The same name again replaces its token, in memory and in the flash.
    CHECK(book_pair(&b, "laptop", 1, t[1]) == PAIR_OK);
    CHECK(book_count(&b) == 1 && s_flash.n == 1 && !pair_book_token_ok(&b, t[0]) && pair_book_token_ok(&b, t[1]));
    CHECK(pair_book_epoch(&b) == 2);
    // So does a name too long to keep whole; one without a name is "computer".
    const char *LONG = "a-very-long-computer-name-that-goes-on-and-on";
    CHECK(book_pair(&b, LONG, 2, t[2]) == PAIR_OK && book_pair(&b, LONG, 3, t[3]) == PAIR_OK);
    CHECK(book_count(&b) == 2 && strlen(book_name(&b, 1)) == PAIR_NAME_LEN - 1);
    CHECK(!pair_book_token_ok(&b, t[2]) && pair_book_token_ok(&b, t[3]));
    CHECK(book_pair(&b, NULL, 4, t[4]) == PAIR_OK && !strcmp(book_name(&b, 2), "computer"));

    // A computer beyond the maximum: the oldest goes, also after a restart.
    CHECK(book_pair(&b, "fourth", 5, t[5]) == PAIR_OK && book_count(&b) == PAIR_MAX_COMPANIONS);
    CHECK(book_pair(&b, "fifth", 6, t[0]) == PAIR_OK && book_count(&b) == PAIR_MAX_COMPANIONS);
    CHECK(!pair_book_token_ok(&b, t[1]) && pair_book_token_ok(&b, t[0]) && pair_book_token_ok(&b, t[3]));
    CHECK(!strcmp(book_name(&b, 3), "fifth"));
    book_restart(&b);
    CHECK(book_count(&b) == PAIR_MAX_COMPANIONS && !pair_book_token_ok(&b, t[1]) && pair_book_token_ok(&b, t[0]));

    // The flash refuses the new computer: no token, nobody pushed off, no session ended.
    uint32_t epoch = pair_book_epoch(&b);
    token_t none;
    s_flash_fails = true;
    CHECK(book_pair(&b, "sixth", 7, none) == PAIR_STORAGE);
    for (size_t i = 0; i < sizeof(none); i++) CHECK(none[i] == 0);
    CHECK(pair_book_epoch(&b) == epoch && book_count(&b) == PAIR_MAX_COMPANIONS);
    CHECK(pair_book_token_ok(&b, t[3]) && pair_book_token_ok(&b, t[0]));
    pair_book_status(&b, 1002, &st);
    CHECK(!st.just_paired);
    // Nor does a computer pairing again lose the token it has.
    CHECK(book_pair(&b, "fifth", 8, none) == PAIR_STORAGE && pair_book_token_ok(&b, t[0]));
}

static void test_book_forget(void)
{
    pair_book_t b;
    token_t a, c, d;
    book_new(&b);
    CHECK(book_pair(&b, "a", 1, a) == PAIR_OK && book_pair(&b, "c", 2, c) == PAIR_OK);
    uint32_t epoch = pair_book_epoch(&b);
    CHECK(!pair_book_forget(&b, "nobody") && pair_book_epoch(&b) == epoch && s_saves == 2);

    // The flash refuses: the computer is denied at once all the same, and stays listed.
    s_flash_fails = true;
    CHECK(!pair_book_forget(&b, "a"));
    CHECK(!pair_book_token_ok(&b, a) && pair_book_token_ok(&b, c) && pair_book_epoch(&b) == epoch + 1);
    CHECK(book_count(&b) == 2 && !strcmp(book_name(&b, 0), "a") && s_flash.n == 2);
    // Again, still refused: who may sign in has not changed a second time.
    CHECK(!pair_book_forget(&b, "a") && pair_book_epoch(&b) == epoch + 1);
    // Again, and it works: gone for good.
    s_flash_fails = false;
    CHECK(pair_book_forget(&b, "a") && pair_book_epoch(&b) == epoch + 1);
    CHECK(book_count(&b) == 1 && s_flash.n == 1 && !strcmp(book_name(&b, 0), "c") && pair_book_token_ok(&b, c));
    // Nothing of the forgotten token is left behind, in memory or in the flash.
    for (size_t i = 0; i < sizeof(s_flash.c[1]); i++) {
        CHECK(((const char *)&s_flash.c[1])[i] == 0 && ((const char *)&b.list.c[1])[i] == 0);
    }

    // A computer pairs while a removal is still unsaved: its save is also the removal's. The
    // forgotten one must not come back with it, now or after a restart.
    CHECK(book_pair(&b, "a", 1, a) == PAIR_OK);
    s_flash_fails = true;
    CHECK(!pair_book_forget(&b, "c") && !pair_book_token_ok(&b, c));
    CHECK(book_pair(&b, "d", 3, d) == PAIR_STORAGE);  // and a failed pairing doesn't bring it back
    CHECK(!pair_book_token_ok(&b, c) && pair_book_token_ok(&b, a));
    s_flash_fails = false;
    CHECK(book_pair(&b, "d", 3, d) == PAIR_OK);
    CHECK(book_count(&b) == 2 && !pair_book_token_ok(&b, c) && pair_book_token_ok(&b, a) && pair_book_token_ok(&b, d));
    book_restart(&b);
    CHECK(book_count(&b) == 2 && !pair_book_token_ok(&b, c) && pair_book_token_ok(&b, a) && pair_book_token_ok(&b, d));
    // The forgotten computer itself pairs again under its name, its removal still unsaved.
    s_flash_fails = true;
    CHECK(!pair_book_forget(&b, "d"));
    s_flash_fails = false;
    CHECK(book_pair(&b, "d", 4, c) == PAIR_OK && book_count(&b) == 2);
    CHECK(pair_book_token_ok(&b, c) && !pair_book_token_ok(&b, d));
}

// A removal the flash refused is undone by a restart, so it is written again without anyone
// asking: after 2 s, then less and less often, and at once before a restart.
static void test_book_retry(void)
{
    pair_book_t b;
    token_t a, c;
    book_new(&b);
    CHECK(pair_book_retry(&b, 0) == -1 && pair_book_flush(&b) && s_saves == 0);  // nothing to save
    CHECK(book_pair(&b, "a", 1, a) == PAIR_OK && book_pair(&b, "c", 2, c) == PAIR_OK);
    CHECK(pair_book_retry(&b, 0) == -1 && s_saves == 2);

    uint32_t t = UINT32_MAX - 3000;  // the clock wraps while it waits
    s_flash_fails = true;
    CHECK(!pair_book_forget(&b, "a") && s_saves == 3);
    CHECK(pair_book_retry(&b, t) == 2000 && s_saves == 3);
    CHECK(pair_book_retry(&b, t + 500) == 1500 && s_saves == 3);  // not due: not written
    static const int WAITS[] = {4000, 8000, 16000, 32000, 60000, 60000};
    t += 2000;
    for (int i = 0; i < 6; i++) {
        CHECK(pair_book_retry(&b, t) == WAITS[i] && s_saves == 4 + i);
        t += (uint32_t)WAITS[i];
    }
    uint32_t epoch = pair_book_epoch(&b);
    s_flash_fails = false;
    CHECK(pair_book_retry(&b, t) == -1 && s_saves == 10);
    CHECK(book_count(&b) == 1 && s_flash.n == 1 && pair_book_epoch(&b) == epoch);
    book_restart(&b);
    CHECK(!pair_book_token_ok(&b, a) && pair_book_token_ok(&b, c));

    // The next one starts from 2 s again. A restart doesn't wait for it.
    s_flash_fails = true;
    CHECK(!pair_book_forget_all(&b) && pair_book_retry(&b, t) == 2000);
    CHECK(!pair_book_flush(&b) && s_flash.n == 1);
    s_flash_fails = false;
    CHECK(pair_book_flush(&b) && s_flash.n == 0 && pair_book_retry(&b, t) == -1);
    book_restart(&b);
    CHECK(pair_book_empty(&b));

    // A pairing's save is also the removal's: nothing is left to try.
    CHECK(book_pair(&b, "a", 1, a) == PAIR_OK);
    s_flash_fails = true;
    CHECK(!pair_book_forget(&b, "a") && pair_book_retry(&b, t) == 2000);
    CHECK(book_pair(&b, "c", 2, c) == PAIR_STORAGE);  // a refused pairing is not tried again
    s_flash_fails = false;
    CHECK(book_pair(&b, "c", 2, c) == PAIR_OK);
    int before = s_saves;
    CHECK(pair_book_retry(&b, t + 5000) == -1 && s_saves == before && s_flash.n == 1);
}

static void test_book_forget_all(void)
{
    pair_book_t b;
    token_t a, c;
    book_new(&b);
    CHECK(pair_book_forget_all(&b) && pair_book_epoch(&b) == 0);  // nobody to forget
    CHECK(book_pair(&b, "a", 1, a) == PAIR_OK && book_pair(&b, "c", 2, c) == PAIR_OK);
    uint32_t epoch = pair_book_epoch(&b);
    CHECK(pair_book_open(&b, "424242", 5000));

    // The flash refuses: all denied at once, the code on the screen gone, and it can be retried.
    s_flash_fails = true;
    CHECK(!pair_book_forget_all(&b));
    CHECK(!pair_book_token_ok(&b, a) && !pair_book_token_ok(&b, c) && pair_book_empty(&b));
    CHECK(pair_book_epoch(&b) == epoch + 1 && book_count(&b) == 2 && s_flash.n == 2);
    uint8_t raw[PAIR_TOKEN_BYTES] = {0};
    token_t none;
    CHECK(pair_book_attempt(&b, "424242", "x", raw, 5001, none) == PAIR_CLOSED);
    s_flash_fails = false;
    CHECK(pair_book_forget_all(&b) && pair_book_epoch(&b) == epoch + 1 && book_count(&b) == 0 && s_flash.n == 0);
    for (size_t i = 0; i < sizeof(b.list); i++) CHECK(((const char *)&b.list)[i] == 0);
    book_restart(&b);
    CHECK(pair_book_empty(&b) && !pair_book_token_ok(&b, a));
}

// Lists read back from flash: a corrupt one counts as no list at all.
static void test_book_saved_list(void)
{
    pair_book_t b;
    token_t t;
    book_new(&b);
    for (int i = 0; i < 3; i++) {
        char name[2] = {(char)('a' + i), 0};
        CHECK(book_pair(&b, name, 0x3C + i, t) == PAIR_OK);
    }
    const pair_list_t good = s_flash;
    CHECK(pair_list_valid(&good) && !pair_list_valid(NULL));
    pair_list_t bad = good;
    bad.n = 9;
    CHECK(!pair_list_valid(&bad));
    pair_book_init(&b, &bad, flash_save);
    CHECK(pair_book_empty(&b) && book_count(&b) == 0);
    bad = good;
    bad.n = -1;
    CHECK(!pair_list_valid(&bad));
    bad = good;
    bad.c[0].token[3] = 'G';
    CHECK(!pair_list_valid(&bad));
    bad = good;
    memset(bad.c[0].name, 'x', sizeof(bad.c[0].name));
    CHECK(!pair_list_valid(&bad));
    bad = good;
    bad.c[1].token[PAIR_TOKEN_HEX] = 'a';
    CHECK(!pair_list_valid(&bad));
}

static void test_wifi(void)
{
    CHECK(wifi_ssid_valid("Home"));
    CHECK(wifi_ssid_valid("12345678901234567890123456789012"));   // 32 bytes
    CHECK(!wifi_ssid_valid("123456789012345678901234567890123")); // 33
    CHECK(!wifi_ssid_valid(""));
    CHECK(!wifi_ssid_valid(NULL));
    CHECK(!wifi_ssid_valid("bad\nname"));
    CHECK(wifi_ssid_valid("Café Olimpico"));
    CHECK(wifi_pass_valid(""));
    CHECK(wifi_pass_valid("12345678"));
    CHECK(wifi_pass_valid("abcde"));           // WEP-40
    CHECK(!wifi_pass_valid("abcdef"));         // too short for WPA
    CHECK(!wifi_pass_valid("pass\x01word"));
    CHECK(wifi_pass_valid("012345678901234567890123456789012345678901234567890123456789012"));   // 63
    CHECK(wifi_pass_valid("0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF"));  // 64 hex
    CHECK(!wifi_pass_valid("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg"));
    CHECK(!wifi_pass_valid("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0"));
    CHECK(!wifi_pass_valid(NULL));

    wifi_list_t l;
    memset(&l, 0, sizeof(l));
    l.version = WIFI_STORE_VERSION;
    CHECK(!wifi_list_put(&l, "", "12345678"));
    CHECK(!wifi_list_put(&l, "Home", "shortpw"));  // 7: neither WEP nor WPA
    CHECK(wifi_list_put(&l, "Home", "password1"));
    CHECK(wifi_list_put(&l, "Office", "password2"));
    CHECK(wifi_list_put(&l, "Cafe", ""));
    wifi_list_t legacy = l;
    legacy.version = 1;
    for (int i = 0; i < legacy.n; i++) {
        legacy.net[i].authmode = 255;  // v1 alignment bytes had no meaning
        legacy.net[i].pmf_required = 255;
    }
    CHECK(wifi_list_upgrade(&legacy) && legacy.version == WIFI_STORE_VERSION);
    CHECK(legacy.net[0].authmode == WIFI_MIN_WPA2 && !legacy.net[0].pmf_required);
    CHECK(legacy.net[2].authmode == WIFI_MIN_OPEN && !legacy.net[2].pmf_required);
    CHECK(strcmp(legacy.net[0].pass, "password1") == 0);
    legacy.net[0].authmode = WIFI_MIN_WPA3;
    CHECK(!wifi_list_valid(&legacy));
    legacy.net[0].pmf_required = true;
    CHECK(wifi_list_valid(&legacy));
    CHECK(wifi_default_auth("abcde") == WIFI_MIN_WEP && wifi_default_auth("1234567890123") == WIFI_MIN_WPA2);
    // Explicit join auth policy: WEP AP allows 13-byte key; saved networks never silently downgrade.
    bool pmf = false;
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WEP, false, WIFI_MIN_OPEN, false, false, &pmf) == WIFI_MIN_WEP && !pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WEP, true, WIFI_MIN_WPA2, false, false, &pmf) == WIFI_MIN_WEP && !pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WEP, true, WIFI_MIN_WPA2, false, true, &pmf) == WIFI_MIN_WPA2 && !pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WPA2, false, WIFI_MIN_OPEN, false, false, &pmf) == WIFI_MIN_WPA2 && !pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WPA3, false, WIFI_MIN_OPEN, false, false, &pmf) == WIFI_MIN_WPA3 && pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WPA2, true, WIFI_MIN_WPA3, true, true, &pmf) == WIFI_MIN_WPA3 && pmf);
    CHECK(wifi_auth_for_join("1234567890123", WIFI_MIN_WPA3, true, WIFI_MIN_WPA2, false, true, &pmf) == WIFI_MIN_WPA3 && pmf);
    CHECK(wifi_auth_for_join("", WIFI_MIN_OPEN, false, WIFI_MIN_OPEN, false, false, &pmf) == WIFI_MIN_OPEN && !pmf);

    // A hidden network: no scan saw it, so the password alone says how strong it must be.
    CHECK(wifi_auth_for_join("password9", WIFI_MIN_OPEN, false, WIFI_MIN_OPEN, false, false, &pmf) == WIFI_MIN_WPA2 && !pmf);
    // No password typed: the saved one, so a secured network is never joined, or saved again, as open.
    CHECK(wifi_join_uses_saved(NULL) && wifi_join_uses_saved("") && !wifi_join_uses_saved("password9"));

    CHECK(l.n == 3 && wifi_list_find(&l, "Office") == 1);
    CHECK(wifi_list_put(&l, "Home", "newpassword"));  // update, no duplicate
    CHECK(l.n == 3 && !strcmp(l.net[0].pass, "newpassword"));
    CHECK(wifi_list_valid(&l));

    // mark_ok only reports a change when another network becomes the most recent.
    CHECK(wifi_list_mark_ok(&l, "Office"));
    CHECK(!wifi_list_mark_ok(&l, "Office"));
    CHECK(wifi_list_mark_ok(&l, "Home"));
    CHECK(!wifi_list_mark_ok(&l, "Home"));
    CHECK(!wifi_list_mark_ok(&l, "Nowhere"));

    // Order: in range first, most recent first, then by signal; then out of range.
    int order[WIFI_STORE_MAX];
    wifi_seen_t seen[] = {{"Cafe", -40}, {"Office", -80}, {"Home", -70}, {"Stranger", -30}, {"Home", -50}};
    int n = wifi_list_order(&l, seen, 5, order);
    CHECK(n == 3);
    CHECK(order[0] == 0 && order[1] == 1 && order[2] == 2);  // Home (latest), Office, Cafe (never)
    wifi_seen_t only_cafe[] = {{"Cafe", -90}};
    n = wifi_list_order(&l, only_cafe, 1, order);
    CHECK(order[0] == 2 && order[1] == 0 && order[2] == 1);  // Cafe in range, then Home, Office
    // Never-connected networks in range: the strongest first.
    wifi_list_put(&l, "Weak", "password3");
    wifi_list_put(&l, "Strong", "password4");
    wifi_seen_t two[] = {{"Weak", -85}, {"Strong", -45}};
    n = wifi_list_order(&l, two, 2, order);
    CHECK(n == 5 && order[0] == 4 && order[1] == 3);
    CHECK(wifi_list_order(&l, NULL, 0, order) == 5 && order[0] == 0);  // no scan: most recent first

    // Full: the least recently connected makes room (never-connected first).
    CHECK(l.n == WIFI_STORE_MAX);
    CHECK(wifi_list_put(&l, "Sixth", "password5"));
    CHECK(l.n == WIFI_STORE_MAX && wifi_list_find(&l, "Sixth") >= 0);
    CHECK(wifi_list_find(&l, "Home") >= 0 && wifi_list_find(&l, "Office") >= 0);
    CHECK(wifi_list_find(&l, "Cafe") < 0);  // the first never-connected one went

    // Forget wipes the slot.
    int before = l.n;
    CHECK(wifi_list_forget(&l, "Home"));
    CHECK(l.n == before - 1 && wifi_list_find(&l, "Home") < 0);
    CHECK(!wifi_list_forget(&l, "Home"));
    for (size_t i = 0; i < sizeof(l.net[l.n]); i++) CHECK(((const unsigned char *)&l.net[l.n])[i] == 0);
    CHECK(wifi_list_valid(&l));

    // Corrupt blobs from flash are refused.
    wifi_list_t bad = l;
    bad.version = 99;
    CHECK(!wifi_list_valid(&bad));
    bad = l;
    bad.n = 6;
    CHECK(!wifi_list_valid(&bad));
    bad = l;
    memset(bad.net[0].ssid, 'A', sizeof(bad.net[0].ssid));
    CHECK(!wifi_list_valid(&bad));
    bad = l;
    bad.net[0].last_ok = bad.seq + 1;
    CHECK(!wifi_list_valid(&bad));
    bad = l;
    strcpy(bad.net[0].pass, "abc");
    CHECK(!wifi_list_valid(&bad));
    // Random bytes as a blob: never crash, rarely valid.
    srand(3);
    for (int k = 0; k < 20000; k++) {
        unsigned char *p = (unsigned char *)&bad;
        for (size_t i = 0; i < sizeof(bad); i++) p[i] = (unsigned char)rand();
        if (k & 1) bad.version = WIFI_STORE_VERSION, bad.n = (uint8_t)(k % 6);
        if (wifi_list_valid(&bad)) {
            int o[WIFI_STORE_MAX];
            CHECK(wifi_list_order(&bad, NULL, 0, o) == bad.n);
        }
        checks++;
    }
}

static void test_version(void)
{
    CHECK(hub_version_not_older("0.1.0", "0.1.0"));
    CHECK(hub_version_not_older("0.2.0", "0.1.9"));
    CHECK(hub_version_not_older("1.0", "0.9.9"));
    CHECK(hub_version_not_older("0.1.10", "0.1.9"));      // numeric, not text
    CHECK(!hub_version_not_older("0.0.9", "0.1.0"));
    CHECK(!hub_version_not_older("0.1", "0.1.1"));
    CHECK(!hub_version_not_older("0.1.0", "0.1.0.1"));    // four parts
    CHECK(!hub_version_not_older("0.1.0.", "0.1.0"));
    CHECK(!hub_version_not_older(".1.0", "0.1.0"));
    CHECK(!hub_version_not_older("v0.2.0", "0.1.0"));
    CHECK(!hub_version_not_older("1.0.0-dirty", "0.1.0")); // git-describe style: can't be ordered
    CHECK(!hub_version_not_older("100000.0.0", "0.1.0")); // more than 5 digits in a part
    // Versions as version.cmake makes them: the third part is hours since 2026-01-01 at the
    // commit. The first of those is newer than the last hand-numbered firmware (0.2.1), a
    // later commit beats an earlier one, and the largest it can give (99999) still parses.
    CHECK(hub_version_not_older("0.2.8005", "0.2.1"));
    CHECK(hub_version_not_older("0.2.8006", "0.2.8005"));
    CHECK(!hub_version_not_older("0.2.8004", "0.2.8005"));
    CHECK(hub_version_not_older("0.3.8005", "0.2.99999"));
    CHECK(!hub_version_not_older("0.2.100000", "0.2.8005"));
    CHECK(!hub_version_not_older("0.2.0", "0.2.8005"));    // a source archive's build 0
    CHECK(!hub_version_not_older("", "0.1.0"));
    CHECK(!hub_version_not_older(NULL, "0.1.0"));
    CHECK(!hub_version_not_older("0.1.0", "x"));
}

static void test_token_equal(void)
{
    CHECK(!hub_token_equal(NULL, "secret"));
    CHECK(!hub_token_equal("secret", NULL));
    CHECK(!hub_token_equal("", ""));
    CHECK(hub_token_equal("secret", "secret"));
    CHECK(!hub_token_equal("secret", "secreT"));
    // Configured tokens longer than 80 bytes must still compare across their full length.
    char long_tok[82], long_diff[82], long_short[81], long_extra[83];
    memset(long_tok, 'a', 81);
    long_tok[81] = 0;
    memcpy(long_diff, long_tok, sizeof(long_tok));
    long_diff[80] = 'b';
    memcpy(long_short, long_tok, 80);
    long_short[80] = 0;
    memcpy(long_extra, long_tok, 81);
    long_extra[81] = 'c';
    long_extra[82] = 0;
    CHECK(hub_token_equal(long_tok, long_tok));
    CHECK(!hub_token_equal(long_diff, long_tok));
    CHECK(!hub_token_equal(long_short, long_tok));
    CHECK(!hub_token_equal(long_extra, long_tok));
}

int main(void)
{
    test_host();
    test_auth();
    test_token_equal();
    test_session();
    test_pair_sm();
    test_pair_code();
    test_book_pairing();
    test_book_forget();
    test_book_forget_all();
    test_book_retry();
    test_book_saved_list();
    test_wifi();
    test_version();
    printf("security tests: %d checks passed\n", checks);
    return 0;
}
