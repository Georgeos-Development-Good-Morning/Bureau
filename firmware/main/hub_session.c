// The hub session. See hub_session.h. No ESP-IDF in here apart from the log lines: this file
// is also built by firmware/tests (test_session.c, with HUB_HOST_TEST).
#include "hub_session.h"

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_messages.h"
#include "pair.h"
#include "ui.h"

#ifdef HUB_HOST_TEST
#define LOGI(...) ((void)0)
#define LOGW(...) ((void)0)
#else
#include "esp_log.h"
static const char *TAG = "hub";
#define LOGI(...) ESP_LOGI(TAG, __VA_ARGS__)
#define LOGW(...) ESP_LOGW(TAG, __VA_ARGS__)
#endif

// display.h, which needs ESP-IDF headers; the host tests supply their own.
void display_lock(void);
void display_unlock(void);

#define PROTOCOL_VERSION   1
#define MAX_FRAME          (16 * 1024)
#define PREAUTH_MAX        2048      // a hello is small; don't buffer more before auth
#define ONLINE_TIMEOUT_MS  5000

static hub_session_config_t s_cfg = {"", "", ""};  // until hub_session_init(): no token signs in
static _Atomic int s_client = -1;   // the signed-in companion's socket; set by the web server task only
static _Atomic uint32_t s_session;  // goes up on sign-in or disconnect (same task)
static _Atomic uint32_t s_dropped;  // the session whose data the board dropped, not yet told (0: none)
static char s_client_computer[HUB_COMPUTER_LEN];  // its `hello`'s computer name; web server task only
// The last one's name, kept when it goes: what the screen shows is its (web server task only).
static char s_last_computer[HUB_COMPUTER_LEN];
static bool s_had_computer;
// What it signed in with, so forgetting a paired computer can end its session (web server task
// only): the menuconfig token, or a paired token (kept to look it up again; never logged).
static bool s_client_kconfig;
static char s_client_token[PAIR_TOKEN_HEX + 1];
static uint32_t s_client_epoch;
static _Atomic uint32_t s_last_rx_ms;
// Both under the display lock. `s_welcomed` is the session whose `welcome` is queued: the screen's
// changes go to that one only, so the companion never hears `screen` before `welcome`.
static bool s_screen_on = true;
static uint32_t s_welcomed;
static hub_auth_t s_auth;            // who is paused after a wrong token; web server task only

#define DIAG_EVERY_MS (60 * 1000)
static uint32_t s_diag_session;  // the session that had the last one (0: none yet)
static uint32_t s_diag_ms;

void hub_session_init(const hub_session_config_t *cfg)
{
    s_cfg = *cfg;
    s_client = -1;
    s_session = 0;
    s_dropped = 0;
    s_client_computer[0] = 0;
    s_client_kconfig = false;
    hub_memzero(s_client_token, sizeof(s_client_token));
    s_last_rx_ms = 0;
    s_screen_on = true;
    s_welcomed = 0;
    memset(&s_auth, 0, sizeof(s_auth));
    s_diag_session = 0;
    s_last_computer[0] = 0;
    s_had_computer = false;
    s_diag_ms = 0;
}

// ---- sending -----------------------------------------------------------------
// Every send is queued through the transport: sockets are written by the web server task.

// False: the frame could not be queued (no memory, a full queue) and is lost.
static bool queue_send(int fd, cJSON *msg, bool close_after, bool companion, uint32_t session)
{
    char *json = cJSON_PrintUnformatted(msg);
    cJSON *token = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(msg, "data"), "token");
    if (cJSON_IsString(token)) hub_memzero(token->valuestring, strlen(token->valuestring));
    cJSON_Delete(msg);
    size_t len = json ? strlen(json) : 0;
    bool queued = fd >= 0 && hub_port_send(fd, json, len, close_after, companion, session);
    hub_memzero(json, len);
    free(json);
    return queued;
}

// An answer to the socket a message just came from, signed in or not (`error`, `paired`).
static void send_to(int fd, cJSON *msg, bool close_after)
{
    queue_send(fd, msg, close_after, false, 0);
}

// To the signed-in companion: `fd` and `session` are s_client and s_session as the caller
// read them. Dropped if the companion has gone or changed by the time it would be sent.
static bool send_to_companion(int fd, uint32_t session, cJSON *msg)
{
    return queue_send(fd, msg, false, true, session);
}

bool hub_session_send_ok(int fd, uint64_t conn_gen, bool companion, uint32_t session)
{
    // A socket number can be reused by another WebSocket, which may not have signed in: what
    // was queued for the companion goes out only if that session is still the one signed in.
    // (The web server task is the one that changes s_client and s_session, so they hold
    // while it asks.)
    hub_session_revalidate();
    return conn_gen && hub_port_conn_gen(fd) == conn_gen &&
           (!companion || hub_session_current(fd, session, s_client, s_session));
}

int hub_session_client_fd(void)
{
    return s_client;
}

static cJSON *envelope(const char *type, cJSON **data_out)
{
    cJSON *msg = cJSON_CreateObject();
    cJSON_AddNumberToObject(msg, "v", PROTOCOL_VERSION);
    cJSON_AddStringToObject(msg, "type", type);
    *data_out = cJSON_AddObjectToObject(msg, "data");
    return msg;
}

// `replaced` / `busy` also name the other computer (`by`), when its companion said. `busy` also says
// which firmware this is and whether it is kept yet, so a companion following an update can tell.
static void send_error_by(int fd, const char *code, const char *by)
{
    cJSON *data;
    cJSON *msg = envelope("error", &data);
    cJSON_AddStringToObject(data, "code", code);
    if (by && by[0]) cJSON_AddStringToObject(data, "by", by);
    if (strcmp(code, "busy") == 0) {
        cJSON_AddStringToObject(data, "firmware", s_cfg.firmware);
        cJSON_AddBoolToObject(data, "trial", hub_port_firmware_on_trial());
    }
    send_to(fd, msg, true);
}

static void send_error(int fd, const char *code) { send_error_by(fd, code, NULL); }

void hub_session_send_action(const char *kind, const char *id)
{
    // Under the display lock, the controls still belong to the last welcomed session.
    // A replacement may already own the socket while waiting to reset those controls.
    uint32_t session = s_welcomed;
    int fd = s_client;
    if (fd < 0 || session != s_session) return;
    cJSON *data;
    cJSON *msg = envelope("action", &data);
    cJSON_AddStringToObject(data, "kind", kind);
    cJSON_AddStringToObject(data, "id", id);
    send_to_companion(fd, session, msg);
}

// `screen`, to the companion that has had its `welcome`. The display lock is held.
static void send_screen(void)
{
    uint32_t session = s_session;
    int fd = s_client;
    if (fd < 0 || session != s_welcomed) return;  // its `welcome` will say
    cJSON *data;
    cJSON *msg = envelope("screen", &data);
    cJSON_AddBoolToObject(data, "on", s_screen_on);
    send_to_companion(fd, session, msg);
}

uint32_t hub_session_number(void)
{
    return s_session;
}

void hub_session_dropped(uint32_t session)
{
    // Only a companion that has had its `welcome` is told: a new session starts from nothing on
    // both sides. (`session` is what the caller read before it looked at the clock.)
    if (s_client >= 0 && session == s_session && session == s_welcomed) s_dropped = session;
}

// The first message of the session the board dropped its data in: `forgot`, once. One that could
// not be queued goes with the next message: nothing else would tell the companion, whose feeds
// that send only changes would stay empty here.
static void send_forgot_if_dropped(void)
{
    uint32_t session = s_session;
    if (!s_dropped) return;
    uint32_t dropped = atomic_exchange(&s_dropped, 0);
    if (dropped != session || s_client < 0) return;
    cJSON *data;
    cJSON *msg = envelope("forgot", &data);
    uint32_t none = 0;  // (a drop noted meanwhile is kept)
    if (!send_to_companion(s_client, session, msg)) atomic_compare_exchange_strong(&s_dropped, &none, dropped);
}

void hub_session_set_screen(bool on)
{
    if (on == s_screen_on) return;
    s_screen_on = on;
    send_screen();
}

// ---- receiving -----------------------------------------------------------------

// Two kinds of token sign in: the one set in menuconfig (unless it is empty or
// "change-me", which anyone could guess) and those handed out by pairing.
// Both are always checked, each in constant time. After a wrong one, the peer that
// sent it is paused: see hub_auth_attempt().
// Runs in a web server task (WebSocket hello and the /update and /debug tokens; `pair` uses the
// same pauses). There are two (HTTP and HTTPS): s_auth relies on session_lock in hub_server.c.
static hub_token_result_t check_token(uint32_t peer, const char *got)
{
    if (!got) got = "";  // no token is a wrong token
    bool matches_kconfig = hub_token_equal(got, s_cfg.token);
    bool ok = matches_kconfig && !hub_token_is_default(s_cfg.token);
    ok |= pair_token_ok(got);
    return hub_auth_attempt(&s_auth, peer, hub_port_now_ms(), ok);
}

bool hub_session_token_ok(uint32_t peer, const char *token)
{
    return check_token(peer, token) == HUB_TOKEN_OK;
}

// `pair`: a computer sends the code shown on the screen and gets a token of its
// own back in `paired`. See PROTOCOL.md and pair.h. The socket closes either
// way; the companion then signs in with `hello` as usual.
static void on_pair(int fd, int v, const cJSON *data)
{
    if (!hub_port_is_tls(fd)) {
        send_error(fd, "tls_required");
        return;
    }
    if (v != PROTOCOL_VERSION) {
        send_error(fd, "bad_version");
        return;
    }
    uint32_t peer = hub_port_peer(fd);
    if (hub_auth_paused(&s_auth, peer, hub_port_now_ms())) {
        hub_port_close(fd);  // as for a wrong token: no answer
        return;
    }
    char code[PAIR_CODE_LEN + 2], name[PAIR_NAME_LEN];
    hub_utf8_copy(code, sizeof(code), hub_json_str(data, "code"));
    hub_utf8_copy(name, sizeof(name), hub_json_str(cJSON_GetObjectItemCaseSensitive(data, "companion"), "name"));
    char token[PAIR_TOKEN_HEX + 1] = "";
    pair_result_t r = pair_attempt(code, name, token);
    hub_memzero(code, sizeof(code));
    if (r != PAIR_OK) {
        if (r == PAIR_WRONG || r == PAIR_LOCKED) hub_auth_note_bad(&s_auth, peer, hub_port_now_ms());
        hub_memzero(token, sizeof(token));
        send_error(fd, r == PAIR_WRONG ? "bad_code" : r == PAIR_LOCKED ? "pair_locked" :
                       r == PAIR_STORAGE ? "pair_storage" : "pair_closed");
        return;
    }
    cJSON *pdata;
    cJSON *msg = envelope("paired", &pdata);
    cJSON_AddStringToObject(pdata, "token", token);
    cJSON *board = cJSON_AddObjectToObject(pdata, "board");
    cJSON_AddStringToObject(board, "name", s_cfg.hostname);
    send_to(fd, msg, true);
    hub_memzero(token, sizeof(token));
    // A pairing under a name already on the list, or a fifth computer, pushes an older entry
    // off it: if that computer is signed in now, it is signed out, as Unpair does.
    hub_port_revalidate_soon();
}

static void on_hello(int fd, int v, const cJSON *data)
{
    if (v != PROTOCOL_VERSION) {
        send_error(fd, "bad_version");
        return;
    }
    // A hello with no token, or one that isn't a string, is a wrong guess like any other:
    // it starts its sender's pause, and gets no answer during one.
    // A change concurrent with authentication must still be seen on the next frame.
    uint32_t epoch = pair_cred_epoch();
    hub_token_result_t r = check_token(hub_port_peer(fd), hub_hello_token(data));
    if (r == HUB_TOKEN_PAUSED) {
        // This computer guessed wrong a moment ago. Hang up without an answer, so a
        // guesser learns nothing; a companion just reconnects.
        hub_port_close(fd);
        return;
    }
    if (r != HUB_TOKEN_OK) {
        LOGW("hello with bad token from fd %d", fd);
        send_error(fd, "bad_token");
        return;
    }

    // Two companions (say autostart plus one started by hand) would otherwise
    // keep replacing each other. The replaced one is told so, and comes back
    // with `yield`; it then waits until the one in place goes quiet.
    static hub_hello_t hello;  // web server task only
    hub_parse_hello(data, &hello);
    int old = s_client;
    if (hub_hello_must_wait(&hello, old == fd, hub_session_online())) {
        send_error_by(fd, "busy", s_client_computer);
        return;
    }
    // A fresh hello can change credentials even on the same socket. Nothing queued or
    // pressed before this sign-in belongs to the new session.
    s_client = fd;
    s_session = s_session + 1;
    s_last_rx_ms = hub_port_now_ms();
    if (old >= 0 && old != fd) send_error_by(old, "replaced", hello.computer);
    memcpy(s_client_computer, hello.computer, sizeof(s_client_computer));
    const char *tok = hub_hello_token(data);
    s_client_kconfig = !hub_token_is_default(s_cfg.token) && hub_token_equal(tok ? tok : "", s_cfg.token);
    s_client_epoch = epoch;
    s_dropped = 0;  // its `welcome` says everything again
    hub_memzero(s_client_token, sizeof(s_client_token));
    hub_utf8_copy(s_client_token, sizeof(s_client_token), s_client_kconfig || !tok ? "" : tok);
    hub_port_trust(fd);  // signed in: big frames may take longer over weak Wi-Fi

    char os[24];
    hub_utf8_copy(os, sizeof(os), hub_json_str(cJSON_GetObjectItemCaseSensitive(data, "companion"), "os"));
    LOGI("companion connected (%s)", os[0] ? os : "?");

    uint32_t caps = hub_parse_caps(cJSON_GetObjectItemCaseSensitive(data, "capabilities"));
    // Another computer than the last: what that one sent isn't this one's, and what this one doesn't
    // offer would stay on the screen. The same one, back after a moment, keeps it until it says more.
    bool other = s_had_computer && strcmp(s_last_computer, hello.computer) != 0;
    memcpy(s_last_computer, hello.computer, sizeof(s_last_computer));
    s_had_computer = true;
    display_lock();
    ui_new_session();
    if (other) ui_other_computer();
    ui_set_capabilities(caps);
    // `welcome` is built and queued under the same lock: see s_welcomed.
    cJSON *wdata;
    cJSON *msg = envelope("welcome", &wdata);
    cJSON_AddStringToObject(wdata, "firmware", s_cfg.firmware);
    cJSON_AddBoolToObject(wdata, "trial", hub_port_firmware_on_trial());
    cJSON *screen = cJSON_AddObjectToObject(wdata, "screen");
    cJSON_AddNumberToObject(screen, "w", 800);
    cJSON_AddNumberToObject(screen, "h", 480);
    cJSON_AddBoolToObject(screen, "on", s_screen_on);
    cJSON_AddNumberToObject(wdata, "art_max", HUB_ART_MAX_SIDE);  // covers up to this side are drawn 1:1
    send_to_companion(fd, s_session, msg);
    s_welcomed = s_session;
    display_unlock();
}

bool hub_session_frame_ok(int fd, bool binary, size_t len)
{
    hub_session_revalidate();
    if (binary && fd != s_client) return false;  // images only from the signed-in companion
    if (len > (binary ? HUB_ART_MAX_FRAME : MAX_FRAME)) return false;
    if (fd != s_client && len > PREAUTH_MAX) return false;
    return true;
}

// Binary frames carry images. See "Binary frames" in PROTOCOL.md.
void hub_session_binary(int fd, const uint8_t *buf, size_t len)
{
    hub_session_revalidate();
    if (fd != s_client) return;
    s_last_rx_ms = hub_port_now_ms();
    int w, h;
    hub_art_t what = hub_art_check(buf, len, &w, &h);
    if (what == HUB_ART_IGNORE) return;
    display_lock();
    if (what == HUB_ART_SET) ui_set_album_art(buf + HUB_ART_HEADER, w, h);
    else ui_set_album_art(NULL, 0, 0);
    display_unlock();
}

void hub_session_text(int fd, const char *text, size_t len)
{
    bool was_client = fd == s_client;
    hub_session_revalidate();
    if (was_client && fd != s_client) return;
    if (!hub_json_depth_ok(text, len, HUB_JSON_MAX_DEPTH)) {
        LOGW("JSON nested too deep from fd %d", fd);
        return;
    }
    cJSON *msg = cJSON_ParseWithLength(text, len);
    if (!msg) {
        LOGW("bad JSON from fd %d", fd);
        return;
    }
    const cJSON *type = cJSON_GetObjectItemCaseSensitive(msg, "type");
    const cJSON *data = cJSON_GetObjectItemCaseSensitive(msg, "data");
    int v = hub_json_int(msg, "v", PROTOCOL_VERSION, -1, 1000);

    if (!cJSON_IsString(type)) {
        // ignore
    } else if (fd != s_client) {
        if (strcmp(type->valuestring, "hello") == 0) on_hello(fd, v, data);
        else if (strcmp(type->valuestring, "pair") == 0) on_pair(fd, v, data);
        else send_error(fd, "hello_required");
    } else {
        s_last_rx_ms = hub_port_now_ms();
        // A new `hello` signs in again; the rest is one row each in hub_messages.c. Unknown
        // types are ignored on purpose (forward compatibility).
        if (strcmp(type->valuestring, "hello") == 0) {
            on_hello(fd, v, data);
        } else {
            hub_message_apply(type->valuestring, data);
            send_forgot_if_dropped();
        }
    }
    if (cJSON_IsString(type)) {
        const char *key = strcmp(type->valuestring, "hello") == 0 ? "token" :
                          strcmp(type->valuestring, "pair") == 0 ? "code" : NULL;
        cJSON *secret = key ? cJSON_GetObjectItemCaseSensitive(data, key) : NULL;
        if (cJSON_IsString(secret)) hub_memzero(secret->valuestring, strlen(secret->valuestring));
    }
    cJSON_Delete(msg);
}

void hub_session_closed(int fd)
{
    if (fd != s_client) return;
    s_client = -1;
    s_client_computer[0] = 0;
    s_client_kconfig = false;
    hub_memzero(s_client_token, sizeof(s_client_token));
    s_session = s_session + 1;  // nothing queued for it goes to whoever gets this socket number next
    LOGI("companion disconnected");
}

void hub_session_revalidate(void)
{
    int fd = s_client;
    if (fd < 0 || s_client_kconfig) return;
    uint32_t epoch = pair_cred_epoch();
    if (epoch == s_client_epoch) return;
    s_client_epoch = epoch;
    if (pair_token_ok(s_client_token)) return;
    LOGI("signed-in computer was forgotten: closing its session");
    hub_session_closed(fd);
    send_error(fd, "bad_token");
}

// ---- diagnostics -------------------------------------------------------------------
// `diag` to the companion a few seconds after it signs in, then every minute.
bool hub_session_signed_in(void) { return s_client >= 0; }

bool hub_session_diag_due(void)
{
    if (s_client < 0) return false;
    uint32_t now = hub_port_now_ms();
    if (s_session == s_diag_session && (uint32_t)(now - s_diag_ms) < DIAG_EVERY_MS) return false;
    s_diag_session = s_session;
    s_diag_ms = now;
    return true;
}

void hub_session_send_diag(const hub_diag_t *d)
{
    // Queueing a frame can fail (no memory) and nothing says so. A lost "on" would leave the
    // companion holding covers back, so the state goes out again with every `diag`.
    display_lock();
    send_screen();
    display_unlock();
    cJSON *data;
    cJSON *msg = envelope("diag", &data);
    hub_diag_fill(data, d);
    send_to_companion(s_client, s_session, msg);
}

bool hub_session_online(void)
{
    return s_client >= 0 && (uint32_t)(hub_port_now_ms() - s_last_rx_ms) < ONLINE_TIMEOUT_MS;
}
