// Tests for the hub session (main/hub_session.c): sign-in, the pause after a wrong token,
// pairing, which of two companions keeps the board, and that nothing queued for one session
// reaches another. Frames go in as JSON text, the way the board gets them, and what the
// session would send comes out of an in-memory transport: this file stands in for
// hub_server.c at the transport seam (hub_port_*), for pair.c (around the real pairing book), for display.c's
// lock and for the LVGL side of the UI. Run by build.sh.
#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_session.h"
#include "pair.h"
#include "ui.h"
#include "ui_held.h"
#include "ui_model.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the transport, in memory ---------------------------------------------------------------
#define MAX_Q 32
#define MAX_FD 16
typedef struct {
    int fd;
    char *json;
    bool close_after, companion;
    uint32_t session;
    uint64_t conn_gen;
} out_t;

static uint32_t s_now;
static bool s_tls[MAX_FD];
static uint64_t s_conn_gen[MAX_FD], s_conn_seq;
static uint32_t s_peer[MAX_FD];     // address per socket
static out_t s_queue[MAX_Q];        // sends queued, not yet written
static int s_queued;
static bool s_closing[MAX_FD];      // hang-ups asked for, not yet done
static bool s_revalidate;           // hub_port_revalidate_soon() was called
static int s_trusted[MAX_FD];

// What reached each socket once the "web server task" ran, oldest first.
static cJSON *s_got[MAX_FD][8];
static int s_n_got[MAX_FD];
static bool s_closed[MAX_FD];

static bool s_on_trial;
bool hub_port_firmware_on_trial(void) { return s_on_trial; }
bool hub_port_is_tls(int fd) { return s_tls[fd]; }
uint64_t hub_port_conn_gen(int fd) { return s_conn_gen[fd]; }
uint32_t hub_port_now_ms(void) { return s_now; }
uint32_t hub_port_peer(int fd) { return fd >= 0 && fd < MAX_FD ? s_peer[fd] : 0; }
static int s_queue_full;  // this many frames can't be queued
bool hub_port_send(int fd, const char *json, size_t len, bool close_after, bool companion, uint32_t session)
{
    if (s_queue_full && s_queue_full--) return false;
    CHECK(fd >= 0 && fd < MAX_FD && s_queued < MAX_Q && json && strlen(json) == len);
    s_queue[s_queued++] = (out_t){fd, strdup(json), close_after, companion, session, s_conn_gen[fd]};
    return true;
}
void hub_port_close(int fd) { s_closing[fd] = true; }
void hub_port_trust(int fd) { s_trusted[fd]++; }
void hub_port_revalidate_soon(void) { s_revalidate = true; }

static void sock_close(int fd)
{
    s_closed[fd] = true;
    s_conn_gen[fd] = 0;
    hub_session_closed(fd);
}

// The web server task gets to its queue: writes what is still wanted, then hangs up.
static void run(void)
{
    while (s_queued || s_revalidate || memchr(s_closing, true, sizeof(s_closing))) {
        if (s_queued) {
            out_t o = s_queue[0];
            memmove(s_queue, s_queue + 1, (size_t)(--s_queued) * sizeof(s_queue[0]));
            if (!s_closed[o.fd] && hub_session_send_ok(o.fd, o.conn_gen, o.companion, o.session)) {
                CHECK(s_n_got[o.fd] < 8);
                s_got[o.fd][s_n_got[o.fd]++] = cJSON_Parse(o.json);
                if (o.close_after) sock_close(o.fd);
            }
            free(o.json);
        }
        for (int fd = 0; fd < MAX_FD; fd++) {
            if (s_closing[fd]) {
                s_closing[fd] = false;
                sock_close(fd);
            }
        }
        if (s_revalidate) {
            s_revalidate = false;
            hub_session_revalidate();
        }
    }
}

// A socket number is free again (a new connection may get it).
static void sock_reopen(int fd)
{
    for (int i = 0; i < s_n_got[fd]; i++) cJSON_Delete(s_got[fd][i]);
    s_n_got[fd] = 0;
    s_closed[fd] = false;
    s_tls[fd] = true;
    s_conn_gen[fd] = ++s_conn_seq;
}

// ---- pairing: the real book (pair_book.c), with its flash in memory ----------------------------
static pair_book_t s_book;
static int s_tokens;
static bool s_storage_fails;  // the flash refuses the write
static bool flash_save(const pair_list_t *l) { (void)l; return !s_storage_fails; }
uint32_t pair_cred_epoch(void) { return pair_book_epoch(&s_book); }
bool pair_token_ok(const char *token) { return pair_book_token_ok(&s_book, token); }
pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1])
{
    uint8_t raw[PAIR_TOKEN_BYTES];
    memset(raw, 0x11 + s_tokens, sizeof(raw));
    pair_result_t r = pair_book_attempt(&s_book, code, name, raw, s_now, token_out);
    if (r == PAIR_OK) s_tokens++;
    return r;
}

// ---- the UI, without LVGL -------------------------------------------------------------------
static int s_lock, s_caps_sets, s_art_sets, s_art_w, s_art_h;
static uint32_t s_caps;
static bool s_unlocked_ui_call;
static int s_other_computer;
static bool s_tap_before_lock;
static bool s_sleeps_before_lock;  // the UI task had the display lock and put the screen to sleep
void display_lock(void)
{
    s_lock++;
    if (s_tap_before_lock) {
        s_tap_before_lock = false;
        hub_session_send_action("shortcut", "editor");
    }
    if (!s_sleeps_before_lock) return;
    s_sleeps_before_lock = false;
    hub_session_set_screen(false);
}
void display_unlock(void) { s_lock--; }
uint32_t ui_model_now(void) { return s_now; }
void ui_model_stored(int kind) { (void)kind; if (!s_lock) s_unlocked_ui_call = true; }
void ui_set_capabilities(uint32_t caps) { s_caps = caps; s_caps_sets++; if (!s_lock) s_unlocked_ui_call = true; }
void ui_other_computer(void) { s_other_computer++; if (!s_lock) s_unlocked_ui_call = true; }
void ui_set_album_art(const uint8_t *rgb565, int w, int h)
{
    (void)rgb565;
    s_art_sets++;
    s_art_w = w;
    s_art_h = h;
    if (!s_lock) s_unlocked_ui_call = true;
}

// ---- helpers ----------------------------------------------------------------------------------
static const hub_session_config_t CFG = {.token = "secret-token", .hostname = "bureau", .firmware = "9.9.9"};

static void reset_with(const hub_session_config_t *cfg)
{
    for (int i = 0; i < s_queued; i++) free(s_queue[i].json);
    s_queued = 0;
    for (int fd = 0; fd < MAX_FD; fd++) {
        sock_reopen(fd);
        s_peer[fd] = 0x0A000000u + (uint32_t)fd;  // every socket from its own address, unless a test says otherwise
        s_closing[fd] = false;
        s_trusted[fd] = 0;
    }
    s_revalidate = false;
    s_on_trial = false;
    s_now = 100000;
    pair_book_init(&s_book, NULL, flash_save);
    s_tokens = 0;
    s_storage_fails = false;
    memset(&g_ui, 0, sizeof(g_ui));
    s_caps = 0;
    s_caps_sets = s_art_sets = 0;
    s_unlocked_ui_call = s_sleeps_before_lock = false;
    hub_session_init(cfg);
}
static void reset(void) { reset_with(&CFG); }

// A text frame from `fd`, as the web server hands it over. What it queues is not written yet.
static void frame_only(int fd, const char *json)
{
    CHECK(hub_session_frame_ok(fd, false, strlen(json)));
    hub_session_text(fd, json, strlen(json));
    CHECK(s_lock == 0);
}

// The same, and then the web server task runs its queue.
static void frame(int fd, const char *json)
{
    frame_only(fd, json);
    run();
}

static void hello_as(int fd, const char *token, const char *computer, bool yield)
{
    char buf[512];
    snprintf(buf, sizeof(buf),
             "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":\"%s\",\"capabilities\":[\"stats.cpu\",\"media\"],"
             "\"companion\":{\"os\":\"test\",\"computer\":\"%s\"}%s}}",
             token, computer, yield ? ",\"yield\":true" : "");
    frame(fd, buf);
}
static void hello(int fd) { hello_as(fd, "secret-token", "desk", false); }

// The i-th message that reached `fd`: its type, and a string from its data.
static const char *type_of(int fd, int i)
{
    if (i >= s_n_got[fd]) return "";
    const cJSON *t = cJSON_GetObjectItemCaseSensitive(s_got[fd][i], "type");
    return cJSON_IsString(t) ? t->valuestring : "";
}
static const char *data_str(int fd, int i, const char *key)
{
    if (i >= s_n_got[fd]) return "";
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(s_got[fd][i], "data"), key);
    return cJSON_IsString(v) ? v->valuestring : "";
}
static bool got_error(int fd, int i, const char *code)
{
    return strcmp(type_of(fd, i), "error") == 0 && strcmp(data_str(fd, i, "code"), code) == 0;
}

// ---- sign-in ----------------------------------------------------------------------------------
static void test_hello_signs_in(void)
{
    reset();
    CHECK(!hub_session_online() && !hub_session_signed_in());
    // Anything before `hello` is refused and the socket closed.
    frame(4, "{\"v\":1,\"type\":\"stats\",\"data\":{\"cpu\":{\"load\":50}}}");
    CHECK(s_n_got[4] == 1 && got_error(4, 0, "hello_required") && s_closed[4]);
    CHECK(!g_ui.have_stats && !hub_session_signed_in());

    hello(5);
    CHECK(s_n_got[5] == 1 && strcmp(type_of(5, 0), "welcome") == 0 && !s_closed[5]);
    CHECK(strcmp(data_str(5, 0, "firmware"), "9.9.9") == 0);
    const cJSON *wd = cJSON_GetObjectItemCaseSensitive(s_got[5][0], "data");
    CHECK(cJSON_GetObjectItemCaseSensitive(wd, "art_max")->valueint == HUB_ART_MAX_SIDE);
    CHECK(cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(wd, "screen"), "w")->valueint == 800);
    CHECK(hub_session_online() && hub_session_signed_in());
    CHECK(s_caps == (CAP_STATS_CPU | CAP_MEDIA) && s_caps_sets == 1);
    CHECK(s_trusted[5] == 1);  // signed in: the long receive timeout

    // Now its messages reach the model, under the display lock.
    frame(5, "{\"v\":1,\"type\":\"stats\",\"data\":{\"cpu\":{\"load\":50}}}");
    CHECK(g_ui.have_stats && g_ui.stats.cpu_load == 50 && s_n_got[5] == 1);
    CHECK(!s_unlocked_ui_call);
    // Unknown types and broken frames are ignored without an answer.
    frame(5, "{\"v\":1,\"type\":\"from_the_future\",\"data\":{}}");
    frame(5, "not json");
    frame(5, "{\"v\":1,\"type\":7}");
    frame(5, "[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]");  // nested too deep: not even parsed
    CHECK(s_n_got[5] == 1 && !s_closed[5]);
}

static void test_wrong_token_pauses_its_sender_only(void)
{
    reset();
    hello_as(5, "guess", "x", false);
    CHECK(got_error(5, 0, "bad_token") && s_closed[5] && !hub_session_signed_in());

    // The same address again within the pause, now with the right token: hung up on without
    // an answer, so a guesser learns nothing.
    s_now += HUB_AUTH_PAUSE_MS - 1;
    s_peer[6] = s_peer[5];
    hello(6);
    CHECK(s_n_got[6] == 0 && s_closed[6] && !hub_session_signed_in());

    // Another computer is not kept out by that.
    hello(7);
    CHECK(strcmp(type_of(7, 0), "welcome") == 0 && hub_session_signed_in());

    // And the first one gets in once its pause is over.
    s_now += HUB_AUTH_PAUSE_MS;
    s_peer[8] = s_peer[5];
    hello(8);
    CHECK(strcmp(type_of(8, 0), "welcome") == 0);
}

static void test_no_token_is_a_wrong_token(void)
{
    reset();
    frame(5, "{\"v\":1,\"type\":\"hello\",\"data\":{}}");
    CHECK(got_error(5, 0, "bad_token") && s_closed[5]);
    // It started the pause like any wrong guess.
    s_peer[6] = s_peer[5];
    hello(6);
    CHECK(s_n_got[6] == 0 && s_closed[6]);
    // A token that isn't a string, from someone else.
    frame(7, "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":12345}}");
    CHECK(got_error(7, 0, "bad_token"));
    frame(9, "{\"v\":1,\"type\":\"hello\"}");
    CHECK(got_error(9, 0, "bad_token"));
    CHECK(!hub_session_signed_in());
}

static void test_guessable_tokens_sign_nobody_in(void)
{
    static const hub_session_config_t EMPTY = {.token = "", .hostname = "bureau", .firmware = "1"};
    static const hub_session_config_t DEFAULT = {.token = "change-me", .hostname = "bureau", .firmware = "1"};
    reset_with(&EMPTY);
    hello_as(5, "", "x", false);
    CHECK(got_error(5, 0, "bad_token") && !hub_session_signed_in());
    CHECK(!hub_session_token_ok(0x01020304, ""));
    reset_with(&DEFAULT);
    hello_as(5, "change-me", "x", false);
    CHECK(got_error(5, 0, "bad_token") && !hub_session_signed_in());
}

static void test_other_protocol_versions_are_refused(void)
{
    reset();
    frame(5, "{\"v\":2,\"type\":\"hello\",\"data\":{\"token\":\"secret-token\"}}");
    CHECK(got_error(5, 0, "bad_version") && s_closed[5] && !hub_session_signed_in());
    frame(6, "{\"v\":2,\"type\":\"pair\",\"data\":{\"code\":\"123456\"}}");
    CHECK(got_error(6, 0, "bad_version"));
    // No `v` at all means version 1 (as older companions sent it).
    frame(7, "{\"type\":\"hello\",\"data\":{\"token\":\"secret-token\"}}");
    CHECK(strcmp(type_of(7, 0), "welcome") == 0);
}

// ---- two companions ---------------------------------------------------------------------------
static void test_newest_companion_takes_over(void)
{
    reset();
    hello_as(5, "secret-token", "desk", false);
    hello_as(6, "secret-token", "laptop", false);
    // The newcomer is in; the one in place is told who replaced it, and hung up on.
    CHECK(strcmp(type_of(6, 0), "welcome") == 0 && s_trusted[6] == 1);
    CHECK(s_n_got[5] == 2 && got_error(5, 1, "replaced") && strcmp(data_str(5, 1, "by"), "laptop") == 0 && s_closed[5]);
    CHECK(hub_session_signed_in() && hub_session_online());

    // The replaced one comes back offering to wait: it is told the board is busy, and with
    // whom, while the one in place is still talking...
    sock_reopen(5);
    s_now += 2000;
    frame(6, "{\"v\":1,\"type\":\"stats\",\"data\":{}}");
    hello_as(5, "secret-token", "desk", true);
    CHECK(s_n_got[5] == 1 && got_error(5, 0, "busy") && strcmp(data_str(5, 0, "by"), "laptop") == 0 && s_closed[5]);
    CHECK(s_n_got[6] == 1 && !s_closed[6]);  // the one in place heard nothing of it

    // ...and takes over once that one has gone quiet (a dead socket after a sleep or a crash).
    sock_reopen(5);
    s_now += 5000;
    CHECK(!hub_session_online());
    hello_as(5, "secret-token", "desk", true);
    CHECK(strcmp(type_of(5, 0), "welcome") == 0 && got_error(6, 1, "replaced") && strcmp(data_str(6, 1, "by"), "desk") == 0);
}

static void test_hello_again_on_the_same_socket(void)
{
    reset();
    hello(5);
    frame(5, "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":\"secret-token\",\"capabilities\":[\"lights\"],\"yield\":true}}");
    // Not replaced by itself, not kept waiting for itself: welcomed again with its new list.
    CHECK(s_n_got[5] == 2 && strcmp(type_of(5, 1), "welcome") == 0 && !s_closed[5]);
    CHECK(s_caps == CAP_LIGHTS && s_caps_sets == 2);
    // A wrong token on a signed-in socket does not sign it out, but is answered and closes it.
    frame(5, "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":\"nope\"}}");
    CHECK(got_error(5, 2, "bad_token") && s_closed[5] && !hub_session_signed_in());
}

static bool bool_in(const cJSON *msg, const char *key, bool *out)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(msg, "data"), key);
    if (!cJSON_IsBool(v)) return false;
    *out = cJSON_IsTrue(v);
    return true;
}

#define STATS "{\"v\":1,\"type\":\"stats\",\"data\":{\"cpu\":{\"load\":50}}}"

// After 5 s of quiet the UI task drops what it was told (hub_session_dropped); the first message
// after that, in the same session, is answered with `forgot`: once for each drop.
static int forgots(int fd)
{
    int n = 0;
    for (int i = 0; i < s_n_got[fd]; i++) n += strcmp(type_of(fd, i), "forgot") == 0;
    return n;
}

static void test_forgot_after_a_drop_in_the_same_session(void)
{
    reset();
    // Nobody is signed in: nothing to tell, and nothing waits for the next one.
    hub_session_dropped(hub_session_number());
    hello(5);
    frame(5, STATS);
    CHECK(forgots(5) == 0);

    // Quiet for 6 s, the UI task notices and drops: the next message is answered, once.
    s_now += 6000;
    CHECK(!hub_session_online());
    hub_session_dropped(hub_session_number());
    CHECK(forgots(5) == 0);  // nothing is sent until the connection carries on
    frame(5, STATS);
    CHECK(g_ui.have_stats && forgots(5) == 1 && strcmp(type_of(5, s_n_got[5] - 1), "forgot") == 0);
    CHECK(cJSON_GetObjectItemCaseSensitive(s_got[5][s_n_got[5] - 1], "data") != NULL);
    frame(5, STATS);
    frame(5, STATS);
    CHECK(forgots(5) == 1);
    // And again for the next drop.
    s_now += 6000;
    hub_session_dropped(hub_session_number());
    frame(5, STATS);
    CHECK(forgots(5) == 2);

    // A frame that came before the UI task noticed the quiet: nothing was dropped, nothing to say.
    s_now += 6000;
    frame(5, STATS);
    CHECK(hub_session_online() && forgots(5) == 2);
    CHECK(forgots(5) == 2);
}

// A `forgot` that can't be queued is not lost: it goes with the next message that can, once.
static void test_forgot_waits_for_room_in_the_queue(void)
{
    reset();
    hello(5);
    s_now += 6000;
    hub_session_dropped(hub_session_number());
    s_queue_full = 2;
    frame(5, STATS);
    frame(5, STATS);
    CHECK(s_queue_full == 0 && forgots(5) == 0);
    frame(5, STATS);
    CHECK(forgots(5) == 1);
    frame(5, STATS);
    CHECK(forgots(5) == 1);
    // A new sign-in says everything again: what was still owed goes with the old session.
    s_now += 6000;
    hub_session_dropped(hub_session_number());
    s_queue_full = 1;
    frame(5, STATS);
    hello(5);
    frame(5, STATS);
    CHECK(s_queue_full == 0 && forgots(5) == 1);
}

static void test_forgot_is_for_the_session_that_dropped_only(void)
{
    reset();
    hello(5);
    s_now += 6000;
    uint32_t before = hub_session_number();
    hub_session_dropped(before);
    // The computer reconnects before it said anything: a new session, a new `welcome`, no `forgot`.
    sock_close(5);
    sock_reopen(5);
    hello(5);
    CHECK(hub_session_number() != before);
    frame(5, STATS);
    CHECK(forgots(5) == 0);
    // A drop noted for a session that has ended since is not recorded.
    s_now += 6000;
    hub_session_dropped(before);
    frame(5, STATS);
    CHECK(forgots(5) == 0);
    // A new `hello` on the same socket is `welcome` again: it says everything, so no `forgot`.
    hub_session_dropped(hub_session_number());
    hello(5);
    frame(5, STATS);
    CHECK(forgots(5) == 0);
}

// `welcome` always says whether the firmware is kept yet; `busy` says it too, and which firmware;
// `replaced` says neither. It follows the image's confirmation from one `hello` to the next.
static void test_trial_is_told_in_welcome_and_busy(void)
{
    bool trial = false;
    reset();
    s_on_trial = true;
    hello(5);
    CHECK(bool_in(s_got[5][0], "trial", &trial) && trial);
    // Confirmed in between: the next welcome says so.
    s_on_trial = false;
    hello(5);
    CHECK(bool_in(s_got[5][1], "trial", &trial) && !trial);

    // A computer asked to wait hears the board's firmware and whether it is kept.
    s_on_trial = true;
    s_now += 1000;
    hello_as(6, "secret-token", "laptop", true);
    CHECK(got_error(6, 0, "busy") && strcmp(data_str(6, 0, "firmware"), "9.9.9") == 0);
    CHECK(bool_in(s_got[6][0], "trial", &trial) && trial);
    sock_reopen(6);
    s_on_trial = false;
    hello_as(6, "secret-token", "laptop", true);
    CHECK(got_error(6, 0, "busy") && bool_in(s_got[6][0], "trial", &trial) && !trial);

    // A wrong token learns nothing of it, and `replaced` carries neither field.
    sock_reopen(7);
    hello_as(7, "guess", "x", true);
    CHECK(got_error(7, 0, "bad_token") && !bool_in(s_got[7][0], "trial", &trial));
    s_now += 5000;
    hello_as(8, "secret-token", "desk", false);
    CHECK(got_error(5, 2, "replaced") && !bool_in(s_got[5][2], "trial", &trial));
    CHECK(strcmp(data_str(5, 2, "firmware"), "") == 0);
}

// ---- what is queued for one session never reaches another -----------------------------------
static void test_queued_sends_go_only_to_their_session(void)
{
    reset();
    hello(5);
    CHECK(s_n_got[5] == 1);
    // A tap on the board: delivered to the companion.
    hub_session_send_action("shortcut", "vscode");
    run();
    CHECK(s_n_got[5] == 2 && strcmp(type_of(5, 1), "action") == 0 && strcmp(data_str(5, 1, "id"), "vscode") == 0);

    // A tap queued, then the companion drops and another one signs in on the same socket
    // number before the web server task gets to the queue: not its action.
    hub_session_send_action("light", "desk:toggle");
    sock_close(5);
    sock_reopen(5);
    frame_only(5, "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":\"secret-token\"}}");
    run();
    CHECK(s_n_got[5] == 1 && strcmp(type_of(5, 0), "welcome") == 0);

    // The same socket number taken by someone who has not signed in: nothing either.
    hub_session_send_action("media", "next");
    sock_close(5);
    sock_reopen(5);
    run();
    CHECK(s_n_got[5] == 0);

    // Tapped while nobody is signed in: nothing is queued at all.
    hub_session_send_action("media", "next");
    CHECK(s_queued == 0);

    // A `replaced` for the old socket still goes out although that session is over: it is an
    // answer to a socket, not a message for the companion.
    hello_as(5, "secret-token", "desk", false);
    hub_session_send_action("media", "play");  // queued for desk...
    frame_only(6, "{\"v\":1,\"type\":\"hello\",\"data\":{\"token\":\"secret-token\",\"companion\":{\"computer\":\"laptop\"}}}");
    run();                                      // ...which was replaced before it was written
    CHECK(s_n_got[5] == 2 && got_error(5, 1, "replaced"));
    CHECK(s_n_got[6] == 1 && strcmp(type_of(6, 0), "welcome") == 0);
    // Re-authentication on a live socket is also a new session.
    hub_session_send_action("shortcut", "editor");
    hello_as(6, "secret-token", "laptop", false);
    CHECK(s_n_got[6] == 2 && strcmp(type_of(6, 1), "welcome") == 0);
}

// ---- frames ---------------------------------------------------------------------------------
static void test_frame_limits(void)
{
    reset();
    // Before sign-in: small text frames only.
    CHECK(hub_session_frame_ok(5, false, 2048) && !hub_session_frame_ok(5, false, 2049));
    CHECK(!hub_session_frame_ok(5, true, 100));
    hello(5);
    CHECK(hub_session_frame_ok(5, false, 16 * 1024) && !hub_session_frame_ok(5, false, 16 * 1024 + 1));
    CHECK(hub_session_frame_ok(5, true, HUB_ART_MAX_FRAME) && !hub_session_frame_ok(5, true, HUB_ART_MAX_FRAME + 1));
    // Still nothing big from anyone else.
    CHECK(!hub_session_frame_ok(6, false, 2049) && !hub_session_frame_ok(6, true, 8));
}

static void test_images_and_staying_online(void)
{
    reset();
    hello(5);
    static uint8_t art[HUB_ART_HEADER + 2 * 2 * 2] = {'B', 'A', 1, 1, 2, 0, 2, 0};
    s_now += 4000;
    CHECK(hub_session_frame_ok(5, true, sizeof(art)));
    hub_session_binary(5, art, sizeof(art));
    CHECK(s_art_sets == 1 && s_art_w == 2 && s_art_h == 2 && !s_unlocked_ui_call && s_lock == 0);
    // An image counts as a sign of life, like any message.
    s_now += 4000;
    CHECK(hub_session_online());
    s_now += 1000;
    CHECK(!hub_session_online() && hub_session_signed_in());  // quiet for 5 s: away, though still connected
    frame(5, "{\"v\":1,\"type\":\"stats\",\"data\":{}}");
    CHECK(hub_session_online());
    // 0 x 0 removes the cover; a frame that is not an image is ignored.
    static const uint8_t none[HUB_ART_HEADER] = {'B', 'A', 1, 1, 0, 0, 0, 0};
    hub_session_binary(5, none, sizeof(none));
    CHECK(s_art_sets == 2 && s_art_w == 0);
    static const uint8_t junk[HUB_ART_HEADER] = {'X', 'Y', 1, 1, 0, 0, 0, 0};
    hub_session_binary(5, junk, sizeof(junk));
    CHECK(s_art_sets == 2);
    // Never from a socket that is not the companion's.
    hub_session_binary(6, art, sizeof(art));
    CHECK(s_art_sets == 2);
}

// ---- pairing ----------------------------------------------------------------------------------
static const char *pair_frame(const char *code)
{
    static char buf[160];
    snprintf(buf, sizeof(buf), "{\"v\":1,\"type\":\"pair\",\"data\":{\"code\":\"%s\",\"companion\":{\"name\":\"Laptop\"}}}", code);
    return buf;
}

static void test_pairing(void)
{
    static const hub_session_config_t NO_TOKEN = {.token = "", .hostname = "bureau", .firmware = "1"};
    reset_with(&NO_TOKEN);
    // No code on the screen.
    frame(5, pair_frame("123456"));
    CHECK(got_error(5, 0, "pair_closed") && s_closed[5]);

    CHECK(pair_book_open(&s_book, "424242", s_now));
    // A wrong code is answered, and pauses its sender like a wrong token: the next try from
    // that address gets no answer at all.
    frame(6, pair_frame("000000"));
    CHECK(got_error(6, 0, "bad_code") && s_closed[6]);
    s_peer[7] = s_peer[6];
    frame(7, pair_frame("424242"));
    CHECK(s_n_got[7] == 0 && s_closed[7] && s_book.list.n == 0);

    // The right code from a computer that has not guessed: a token of its own, and goodbye.
    frame(8, pair_frame("424242"));
    CHECK(strcmp(type_of(8, 0), "paired") == 0 && s_closed[8] && s_book.list.n == 1);
    char token[PAIR_TOKEN_HEX + 1];
    snprintf(token, sizeof(token), "%s", data_str(8, 0, "token"));
    CHECK(strlen(token) == PAIR_TOKEN_HEX && strcmp(s_book.list.c[0].name, "Laptop") == 0);
    const cJSON *board = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(s_got[8][0], "data"), "board");
    CHECK(strcmp(cJSON_GetObjectItemCaseSensitive(board, "name")->valuestring, "bureau") == 0);
    // The code is used up.
    frame(9, pair_frame("424242"));
    CHECK(got_error(9, 0, "pair_closed"));

    // That token signs in.
    hello_as(10, token, "laptop", false);
    CHECK(strcmp(type_of(10, 0), "welcome") == 0 && hub_session_signed_in());

    // The computer is forgotten (Settings > Computer > Unpair): its session is told and ended.
    CHECK(pair_book_forget(&s_book, "Laptop"));
    // No async revalidation has run yet. The next frame still checks revocation.
    hub_session_send_action("media", "next");
    const char *stats = "{\"v\":1,\"type\":\"stats\",\"data\":{\"cpu\":{\"load\":50}}}";
    hub_session_text(10, stats, strlen(stats));
    CHECK(!g_ui.have_stats);
    CHECK(!hub_session_signed_in());
    run();
    CHECK(got_error(10, 1, "bad_token") && s_closed[10] && !hub_session_signed_in());
    // Nobody signed in: nothing to do.
    hub_session_revalidate();
    CHECK(s_queued == 0);
}

// The flash refuses the removal: the board says so, but the computer's session ends all the same.
static void test_forgetting_ends_the_session_even_unsaved(void)
{
    reset();
    CHECK(pair_book_open(&s_book, "424242", s_now));
    frame(5, pair_frame("424242"));
    char token[PAIR_TOKEN_HEX + 1];
    snprintf(token, sizeof(token), "%s", data_str(5, 0, "token"));
    hello_as(6, token, "Laptop", false);
    CHECK(hub_session_signed_in());
    s_storage_fails = true;
    CHECK(!pair_book_forget(&s_book, "Laptop"));
    hub_session_revalidate();
    run();
    CHECK(got_error(6, 1, "bad_token") && s_closed[6] && !hub_session_signed_in());
    hello_as(7, token, "Laptop", false);
    CHECK(got_error(7, 0, "bad_token") && !hub_session_signed_in());
}

static void test_queued_send_revalidates_credentials(void)
{
    reset();
    CHECK(pair_book_open(&s_book, "424242", s_now));
    frame(5, pair_frame("424242"));
    hello_as(6, data_str(5, 0, "token"), "Laptop", false);
    CHECK(hub_session_signed_in());
    hub_session_send_action("media", "next");
    CHECK(pair_book_forget(&s_book, "Laptop"));
    run();
    CHECK(s_n_got[6] == 2 && got_error(6, 1, "bad_token") && s_closed[6]);
    CHECK(!hub_session_signed_in());
}

static void test_pairing_requires_tls_and_does_not_leak_to_recycled_socket(void)
{
    reset();
    CHECK(pair_book_open(&s_book, "424242", s_now));
    s_tls[5] = false;
    frame(5, pair_frame("424242"));
    CHECK(got_error(5, 0, "tls_required") && s_closed[5]);
    CHECK(s_book.code.active && s_book.code.fails == 0 && s_book.list.n == 0);

    sock_reopen(5);
    CHECK(s_tls[5]);
    frame_only(5, pair_frame("424242"));
    CHECK(s_queued == 1 && s_queue[0].close_after && s_book.list.n == 1 && !s_book.code.active);
    sock_close(5);
    sock_reopen(5);
    run();
    CHECK(s_n_got[5] == 0 && !s_closed[5]);
}

static void test_pairing_again_signs_out_the_computer_it_pushes_off(void)
{
    reset();
    // Signed in with the menuconfig token: forgetting paired computers never ends that.
    hello(5);
    hub_session_revalidate();
    run();
    CHECK(s_n_got[5] == 1 && !s_closed[5]);

    // Signed in with a paired token; then the same computer name pairs again, which replaces
    // its entry: the session using the old token is ended once `paired` is on its way.
    CHECK(pair_book_open(&s_book, "111111", s_now));
    frame(6, pair_frame("111111"));
    char old_token[PAIR_TOKEN_HEX + 1];
    snprintf(old_token, sizeof(old_token), "%s", data_str(6, 0, "token"));
    hello_as(7, old_token, "laptop", false);
    CHECK(strcmp(type_of(7, 0), "welcome") == 0 && s_closed[5]);  // (it replaced the first one)
    CHECK(pair_book_open(&s_book, "222222", s_now));
    frame(8, pair_frame("222222"));
    CHECK(strcmp(type_of(8, 0), "paired") == 0 && strcmp(data_str(8, 0, "token"), old_token) != 0);
    CHECK(got_error(7, 1, "bad_token") && s_closed[7] && !hub_session_signed_in());
    // Signed in with an 81-byte menuconfig token (longer than the 80-byte fixed-format bound).
    char long_tok[82];
    memset(long_tok, 'k', 81);
    long_tok[81] = 0;
    hub_session_config_t long_cfg = {.token = long_tok, .hostname = "bureau", .firmware = "1"};
    reset_with(&long_cfg);
    hello_as(11, long_tok, "laptop", false);
    CHECK(strcmp(type_of(11, 0), "welcome") == 0 && hub_session_signed_in());
    char bad_long[82];
    memcpy(bad_long, long_tok, sizeof(long_tok));
    bad_long[80] = 'x';
    hello_as(12, bad_long, "laptop", false);
    CHECK(got_error(12, 0, "bad_token") && s_closed[12]);
}

// ---- POST /update's token ---------------------------------------------------------------------
static void test_request_tokens_pause_their_own_sender(void)
{
    reset();
    const uint32_t updater = 0x0A000050, other = 0x0A000051;
    CHECK(hub_session_token_ok(updater, "secret-token"));
    CHECK(!hub_session_token_ok(other, "wrong"));
    // The one that guessed is paused, even with the right token; the updater is not.
    CHECK(!hub_session_token_ok(other, "secret-token"));
    CHECK(hub_session_token_ok(updater, "secret-token"));
    CHECK(!hub_session_token_ok(updater, NULL));
    s_now += HUB_AUTH_PAUSE_MS;
    CHECK(hub_session_token_ok(other, "secret-token"));
    // And a companion at the paused address can't sign in over the WebSocket meanwhile.
    CHECK(!hub_session_token_ok(other, "wrong"));
    s_peer[5] = other;
    hello(5);
    CHECK(s_n_got[5] == 0 && s_closed[5]);
}

// What the screen shows is the last computer's: it goes when another signs in, also when the last one
// left only a moment ago (the board has not noticed yet), and stays for the same one coming back.
static void test_another_computers_data_goes(void)
{
    reset();
    s_other_computer = 0;
    hello_as(5, "secret-token", "desk", false);
    CHECK(s_other_computer == 0);  // the first since the start: nothing is shown
    const ui_shortcut_t key = {.id = "editor"};
    ui_held_t held;
    display_lock();
    ui_set_shortcuts(&key, 1);
    UI_HOLD_AT(&held, g_ui.shortcuts, g_ui.n_shortcuts, 0);
    display_unlock();
    sock_close(5);
    CHECK(g_ui.n_shortcuts == 1);  // still visible offline
    sock_reopen(5);
    s_tap_before_lock = true;
    hello_as(5, "secret-token", "desk", false);
    CHECK(s_n_got[5] == 1 && strcmp(type_of(5, 0), "welcome") == 0);
    CHECK(g_ui.n_shortcuts == 0);
    display_lock();
    ui_set_shortcuts(&key, 1);
    CHECK(UI_HELD_IN(&held, g_ui.shortcuts, g_ui.n_shortcuts) == -1);
    display_unlock();
    CHECK(s_other_computer == 0);
    hello_as(6, "secret-token", "laptop", false);
    CHECK(g_ui.n_shortcuts == 0);
    CHECK(s_other_computer == 1);
    sock_close(6);
    sock_reopen(5);
    hello_as(5, "secret-token", "desk", false);
    CHECK(s_other_computer == 2 && !s_unlocked_ui_call);
}

// ---- diag -------------------------------------------------------------------------------------
static void test_diag_once_a_minute(void)
{
    reset();
    CHECK(!hub_session_diag_due());
    hello(5);
    CHECK(hub_session_diag_due());   // soon after sign-in
    CHECK(!hub_session_diag_due());
    s_now += 59999;
    CHECK(!hub_session_diag_due());
    s_now += 1;
    CHECK(hub_session_diag_due());
    hub_diag_t d = {.firmware = "9.9.9", .uptime_s = 42, .lv_objects = -1, .stack_free = -1};
    hub_session_send_diag(&d);
    run();
    // With it the screen's state again, in case the message about its last change was lost.
    CHECK(s_n_got[5] == 3 && strcmp(type_of(5, 1), "screen") == 0);
    CHECK(strcmp(type_of(5, 2), "diag") == 0 && strcmp(data_str(5, 2, "firmware"), "9.9.9") == 0);
    // Another companion gets one straight away.
    hello_as(6, "secret-token", "laptop", false);
    CHECK(hub_session_diag_due() && !hub_session_diag_due());
    // Collected, then the companion left before it was written: dropped.
    hub_session_send_diag(&d);
    sock_close(6);
    run();
    CHECK(s_n_got[6] == 1 && !hub_session_diag_due());
    // Back at once, on the same socket number: a new session, so its first one is due straight away.
    sock_reopen(6);
    hello_as(6, "secret-token", "laptop", false);
    CHECK(hub_session_diag_due() && !hub_session_diag_due());
}


// ---- the screen going dark --------------------------------------------------------------------
static bool screen_on(const cJSON *obj)
{
    const cJSON *on = cJSON_GetObjectItemCaseSensitive(obj, "on");
    CHECK(cJSON_IsBool(on));
    return cJSON_IsTrue(on);
}
static const cJSON *data_of(int fd, int i) { return cJSON_GetObjectItemCaseSensitive(s_got[fd][i], "data"); }
static bool welcome_screen_on(int fd)
{
    CHECK(s_n_got[fd] > 0 && strcmp(type_of(fd, 0), "welcome") == 0);
    return screen_on(cJSON_GetObjectItemCaseSensitive(data_of(fd, 0), "screen"));
}

static void test_the_companion_is_told_when_the_screen_goes_dark(void)
{
    reset();
    hello(5);
    CHECK(welcome_screen_on(5));
    hub_session_set_screen(false);
    run();
    CHECK(s_n_got[5] == 2 && strcmp(type_of(5, 1), "screen") == 0 && !screen_on(data_of(5, 1)));
    hub_session_set_screen(false);  // no change: nothing to say
    run();
    CHECK(s_n_got[5] == 2);
    hub_session_set_screen(true);
    run();
    CHECK(s_n_got[5] == 3 && strcmp(type_of(5, 2), "screen") == 0 && screen_on(data_of(5, 2)));
}

static void test_a_companion_signing_in_to_a_dark_board_is_told_in_welcome(void)
{
    reset();
    hub_session_set_screen(false);  // nobody to tell
    CHECK(s_queued == 0);
    hello(5);
    CHECK(s_n_got[5] == 1 && !welcome_screen_on(5));
    // The computer left, and the screen came on meanwhile.
    sock_close(5);
    hub_session_set_screen(true);
    CHECK(s_queued == 0);
    hello(6);
    CHECK(s_n_got[6] == 1 && welcome_screen_on(6));
}

// The companion must hear `welcome` first. The screen can go dark between the token being
// accepted and `welcome` being queued (the sign-in waits for the display lock there).
static void test_the_screen_going_dark_during_a_sign_in_is_in_its_welcome(void)
{
    reset();
    s_sleeps_before_lock = true;
    hello(5);
    CHECK(!s_sleeps_before_lock);
    CHECK(s_n_got[5] == 1 && !welcome_screen_on(5));
}

// ---- what the board sends, against protocol/fixtures/board/<type>/<case>.json ------------------
// Each example is built here by the real builders (hub_session.c's envelope and its senders,
// hub_proto.c's hub_diag_fill) from the example's own values, through the same scenario that makes
// the board send it, and must come out equal: same fields, same types, same values. The companion's
// tests parse the same files (bureau-core/tests/board_fixtures.rs) and the mock board checks them
// (bureau-mock-board/tests/board_fixtures.rs), so a field changed on one side fails the others.
#define BOARD_FIXTURES "../../protocol/fixtures/board"

static cJSON *read_json(const char *path)
{
    static char text[16 * 1024];
    FILE *f = fopen(path, "rb");
    CHECK(f != NULL);
    size_t n = fread(text, 1, sizeof(text) - 1, f);
    fclose(f);
    CHECK(n > 0 && n < sizeof(text) - 1);
    text[n] = 0;
    cJSON *v = cJSON_ParseWithLength(text, n);
    CHECK(v != NULL);
    return v;
}

static const char *str_in(const cJSON *obj, const char *key)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    return cJSON_IsString(v) ? v->valuestring : NULL;
}

static int int_in(const cJSON *obj, const char *key, int missing)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    return cJSON_IsNumber(v) ? v->valueint : missing;
}

// The last message that reached `fd`.
static const cJSON *last_got(int fd)
{
    CHECK(s_n_got[fd] > 0);
    return s_got[fd][s_n_got[fd] - 1];
}

// `error`: the scenario that makes the board send this code (and name `by`, for the two that do).
static const cJSON *board_error(const char *code, const cJSON *data)
{
    const char *by = str_in(data, "by");
    if (strcmp(code, "bad_token") == 0) {
        reset();
        hello_as(5, "guess", "x", false);
    } else if (strcmp(code, "bad_version") == 0) {
        reset();
        frame(5, "{\"v\":2,\"type\":\"hello\",\"data\":{\"token\":\"secret-token\"}}");
    } else if (strcmp(code, "hello_required") == 0) {
        reset();
        frame(5, "{\"v\":1,\"type\":\"stats\",\"data\":{}}");
    } else if (strcmp(code, "replaced") == 0) {
        CHECK(by != NULL);
        reset();
        hello_as(5, "secret-token", "desk", false);
        hello_as(6, "secret-token", by, false);
    } else if (strcmp(code, "busy") == 0) {
        static hub_session_config_t cfg;
        cfg = CFG;
        cfg.firmware = str_in(data, "firmware");
        CHECK(by != NULL && cfg.firmware != NULL);
        reset_with(&cfg);
        s_on_trial = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "trial"));
        hello_as(6, "secret-token", by, false);
        hello_as(5, "secret-token", "laptop", true);
    } else if (strcmp(code, "tls_required") == 0) {
        reset();
        CHECK(pair_book_open(&s_book, "424242", s_now));
        s_tls[5] = false;
        frame(5, pair_frame("424242"));
    } else if (strcmp(code, "bad_code") == 0) {
        reset();
        CHECK(pair_book_open(&s_book, "424242", s_now));
        frame(5, pair_frame("000000"));
    } else if (strcmp(code, "pair_closed") == 0) {
        reset();
        frame(5, pair_frame("424242"));
    } else if (strcmp(code, "pair_locked") == 0) {
        reset();
        CHECK(pair_book_open(&s_book, "424242", s_now));
        for (int fd = 6; fd < 6 + PAIR_MAX_FAILS - 1; fd++) frame(fd, pair_frame("000000"));  // each from its own address
        frame(5, pair_frame("000000"));
    } else if (strcmp(code, "pair_storage") == 0) {
        reset();
        CHECK(pair_book_open(&s_book, "424242", s_now));
        s_storage_fails = true;
        frame(5, pair_frame("424242"));
    } else {
        CHECK(!"an error code with no scenario here: add one");
    }
    CHECK(s_closed[5]);  // after an error the board hangs up
    return last_got(5);
}

static const cJSON *board_built(const char *type, const cJSON *data)
{
    if (strcmp(type, "welcome") == 0) {
        static hub_session_config_t cfg;
        cfg = CFG;
        cfg.firmware = str_in(data, "firmware");
        CHECK(cfg.firmware != NULL);
        reset_with(&cfg);
        s_on_trial = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "trial"));
        hub_session_set_screen(screen_on(cJSON_GetObjectItemCaseSensitive(data, "screen")));
        hello(5);
        return last_got(5);
    }
    if (strcmp(type, "screen") == 0) {
        reset();
        hub_session_set_screen(!screen_on(data));
        hello(5);
        hub_session_set_screen(screen_on(data));
        run();
        return last_got(5);
    }
    if (strcmp(type, "paired") == 0) {
        static hub_session_config_t cfg;
        cfg = CFG;
        cfg.hostname = str_in(cJSON_GetObjectItemCaseSensitive(data, "board"), "name");
        CHECK(cfg.hostname != NULL);
        reset_with(&cfg);
        CHECK(pair_book_open(&s_book, "424242", s_now));
        frame(5, pair_frame("424242"));  // the first token here is 32 bytes of 0x11
        return last_got(5);
    }
    if (strcmp(type, "error") == 0) {
        const char *code = str_in(data, "code");
        CHECK(code != NULL);
        return board_error(code, data);
    }
    if (strcmp(type, "action") == 0) {
        const char *kind = str_in(data, "kind"), *id = str_in(data, "id");
        CHECK(kind && id);
        reset();
        hello(5);
        hub_session_send_action(kind, id);
        run();
        return last_got(5);
    }
    if (strcmp(type, "forgot") == 0) {
        reset();
        hello(5);
        s_now += 6000;
        hub_session_dropped(hub_session_number());
        frame(5, STATS);
        return last_got(5);
    }
    if (strcmp(type, "diag") == 0) {
        const cJSON *heap = cJSON_GetObjectItemCaseSensitive(data, "heap");
        hub_diag_t d = {
            .firmware = str_in(data, "firmware"),
            .uptime_s = (uint32_t)int_in(data, "uptime_s", 0),
            .internal_free = (uint32_t)int_in(heap, "internal_free", 0),
            .internal_min_free = (uint32_t)int_in(heap, "internal_min_free", 0),
            .internal_largest = (uint32_t)int_in(heap, "internal_largest", 0),
            .psram_free = (uint32_t)int_in(heap, "psram_free", 0),
            .psram_min_free = (uint32_t)int_in(heap, "psram_min_free", 0),
            .lv_objects = int_in(data, "lv_objects", -1),
            .rssi = int_in(data, "rssi", 0),
            .stack_free = int_in(data, "httpd_stack_free", -1),
            .reset_reason = -1,
        };
        const char *reason = str_in(data, "reset_reason");
        CHECK(reason != NULL);
        for (int r = 0; r < 64 && d.reset_reason < 0; r++) {
            if (strcmp(hub_reset_reason_name(r), reason) == 0) d.reset_reason = r;
        }
        CHECK(d.reset_reason >= 0);  // a reason the board names
        reset();
        hello(5);
        hub_session_send_diag(&d);
        run();
        return last_got(5);
    }
    CHECK(!"a board message type with no builder here: add it");
    return NULL;
}

static void test_board_fixtures(void)
{
    static const char *const TYPES[] = {"welcome", "paired", "error", "action", "diag", "screen", "forgot"};
    enum { N_TYPES = sizeof(TYPES) / sizeof(TYPES[0]) };
    int seen[N_TYPES] = {0}, files = 0;
    DIR *root = opendir(BOARD_FIXTURES);
    CHECK(root != NULL);
    struct dirent *e;
    while ((e = readdir(root)) != NULL) {
        if (e->d_name[0] == '.') continue;
        int t = -1;
        for (int i = 0; i < N_TYPES; i++) {
            if (strcmp(e->d_name, TYPES[i]) == 0) t = i;
        }
        if (t < 0) fprintf(stderr, "board fixture folder %s: a type the board does not send\n", e->d_name);
        CHECK(t >= 0);
        char dir[64];
        snprintf(dir, sizeof(dir), BOARD_FIXTURES "/%s", TYPES[t]);
        DIR *d = opendir(dir);
        CHECK(d != NULL);
        struct dirent *f;
        while ((f = readdir(d)) != NULL) {
            size_t len = strlen(f->d_name);
            if (len < 6 || strcmp(f->d_name + len - 5, ".json") != 0) continue;
            char path[sizeof(dir) + sizeof(f->d_name) + 1];
            snprintf(path, sizeof(path), "%s/%s", dir, f->d_name);
            cJSON *want = read_json(path);
            CHECK(strcmp(str_in(want, "type") ? str_in(want, "type") : "", TYPES[t]) == 0);
            const cJSON *got = board_built(TYPES[t], cJSON_GetObjectItemCaseSensitive(want, "data"));
            if (!cJSON_Compare(got, want, true)) {
                char *g = cJSON_PrintUnformatted(got);
                fprintf(stderr, "%s: the board builds %s\n", path, g);
                free(g);
            }
            CHECK(cJSON_Compare(got, want, true));
            cJSON_Delete(want);
            seen[t]++;
            files++;
        }
        closedir(d);
    }
    closedir(root);
    for (int i = 0; i < N_TYPES; i++) CHECK(seen[i] > 0);  // every message the board sends has an example
    CHECK(files >= 15);
}

int main(void)
{
    test_hello_signs_in();
    test_wrong_token_pauses_its_sender_only();
    test_no_token_is_a_wrong_token();
    test_guessable_tokens_sign_nobody_in();
    test_other_protocol_versions_are_refused();
    test_newest_companion_takes_over();
    test_hello_again_on_the_same_socket();
    test_trial_is_told_in_welcome_and_busy();
    test_forgot_after_a_drop_in_the_same_session();
    test_forgot_waits_for_room_in_the_queue();
    test_forgot_is_for_the_session_that_dropped_only();
    test_queued_sends_go_only_to_their_session();
    test_frame_limits();
    test_images_and_staying_online();
    test_pairing();
    test_forgetting_ends_the_session_even_unsaved();
    test_pairing_requires_tls_and_does_not_leak_to_recycled_socket();
    test_queued_send_revalidates_credentials();
    test_pairing_again_signs_out_the_computer_it_pushes_off();
    test_request_tokens_pause_their_own_sender();
    test_another_computers_data_goes();
    test_diag_once_a_minute();
    test_the_companion_is_told_when_the_screen_goes_dark();
    test_a_companion_signing_in_to_a_dark_board_is_told_in_welcome();
    test_the_screen_going_dark_during_a_sign_in_is_in_its_welcome();
    test_board_fixtures();
    reset();  // frees what the last test left queued or received
    printf("session tests passed (%d checks)\n", checks);
    return 0;
}
