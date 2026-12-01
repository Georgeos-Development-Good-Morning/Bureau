// Bureau protocol v1: parsing and validation (hub_proto.c). See PROTOCOL.md.
//
// Pure helpers with no ESP-IDF dependencies: firmware/tests builds them on the host. Every
// incoming message is validated here before anything else sees it: finite numbers clamped,
// strings through hub_utf8_copy(), JSON depth limited.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "perf.h"
#include "ui.h"

struct cJSON;

// Longest strings kept from the companion (bytes, including the final 0).
#define HUB_MEDIA_TEXT_LEN 160
#define HUB_LYRIC_TEXT_LEN 160
// Deepest JSON nesting accepted. cJSON parses recursively and allows 1000
// levels, far more than the web server task's stack can hold.
#define HUB_JSON_MAX_DEPTH 16

// Constant-time string compare (time depends only on strlen(want)). An empty
// `want` never matches.
bool hub_token_equal(const char *got, const char *want);

// Copies UTF-8 text: invalid bytes become '?', control characters other than
// '\n' become spaces, and text that doesn't fit is cut between characters.
// Always 0-terminates when cap > 0. Returns the length written.
size_t hub_utf8_copy(char *dst, size_t cap, const char *src);

// False if the JSON text nests arrays/objects deeper than max_depth anywhere in its
// `len` bytes (a 0 byte doesn't end it: it doesn't end cJSON_ParseWithLength() either).
bool hub_json_depth_ok(const char *text, size_t len, int max_depth);

// True if version `got` is at least `want`. Both read as "MAJOR[.MINOR[.PATCH]]" (digits only,
// up to 5 per part, 32 bytes at most). False if either can't be read, so a version nobody can
// order (a git revision, say) never counts as new enough.
bool hub_version_not_older(const char *got, const char *want);

// Album-art frame header check. See "Binary frames" in PROTOCOL.md.
typedef enum {
    HUB_ART_IGNORE,  // malformed, or a kind / format this firmware doesn't know
    HUB_ART_CLEAR,   // 0 x 0: remove the cover
    HUB_ART_SET,     // *w x *h RGB565 pixels follow the 8-byte header
} hub_art_t;
// Largest cover side accepted, and advertised to the companion as `art_max` in `welcome`.
// 352 is the Music page's artwork size, so a cover that big is drawn 1:1 (247,808 bytes of
// pixels, received into PSRAM). Older firmware accepted 240.
#define HUB_ART_MAX_SIDE 352
#define HUB_ART_HEADER   8
#define HUB_ART_MAX_FRAME (HUB_ART_HEADER + HUB_ART_MAX_SIDE * HUB_ART_MAX_SIDE * 2)
hub_art_t hub_art_check(const uint8_t *buf, size_t len, int *w, int *h);

// "#RRGGBB" -> 0xRRGGBB. False (and *out untouched) for anything else.
bool hub_parse_accent(const struct cJSON *v, uint32_t *out);

// True if a browser's Origin header names the same host as the Host header
// (or there is no Origin, as with curl). Used against cross-site POSTs.
bool hub_same_origin(const char *origin, const char *host);

// DNS rebinding guard. True if a Host header names this board: "<hostname>.local",
// the bare "<hostname>", or `ip` (its current address), each with or without a
// trailing dot and a ":port"; or if there is no Host header at all (NULL or "").
// Anything else (an attacker's domain re-pointed at the board) is refused.
bool hub_host_allowed(const char *host, const char *hostname, const char *ip);

// ---- the pause after a wrong token -----------------------------------------------------
// A peer that sends a wrong token (or pairing code) is refused for HUB_AUTH_PAUSE_MS,
// whatever it sends next: one guess a second. The pause belongs to the peer's address, so
// a host that guesses in a loop doesn't keep the real companion out. Up to HUB_AUTH_PEERS
// peers can be paused at once; a wrong guess from one more pauses everybody, as a single
// shared pause would, so using many addresses buys at most HUB_AUTH_PEERS + 1 guesses a
// second in all.
#define HUB_AUTH_PAUSE_MS 1000
#define HUB_AUTH_PEERS    8

typedef struct {
    struct {
        bool used;         // paused, when last looked at
        uint32_t addr;     // the peer's IPv4 address, only ever compared; 0 = unknown
        uint32_t bad_ms;   // when its last wrong token came
    } peer[HUB_AUTH_PEERS];
    bool all;              // everybody is paused...
    uint32_t all_ms;       // ...since then
} hub_auth_t;              // all zero: nobody is paused

// Times come from a millisecond clock that may wrap around.
// True while `addr` is paused. (Also forgets the pauses that are over.)
bool hub_auth_paused(hub_auth_t *a, uint32_t addr, uint32_t now_ms);
// A wrong token or pairing code came from `addr`: its pause starts (or starts again).
void hub_auth_note_bad(hub_auth_t *a, uint32_t addr, uint32_t now_ms);

typedef enum { HUB_TOKEN_OK, HUB_TOKEN_BAD, HUB_TOKEN_PAUSED } hub_token_result_t;
// One sign-in attempt from `addr`, with a token that was right (`ok`) or not. A paused
// peer gets PAUSED even with the right token, and the attempt changes nothing; otherwise a
// wrong token gets BAD and starts the peer's pause.
hub_token_result_t hub_auth_attempt(hub_auth_t *a, uint32_t addr, uint32_t now_ms, bool ok);

// The token of a `hello` (its `data`): "" when there is none or it isn't a string. "" signs
// nobody in, so such a hello goes the way of one with a wrong token, pause included.
const char *hub_hello_token(const struct cJSON *data);

// Sends to the companion are queued for the web server task with the socket and the
// session number they were meant for; the session number goes up each time the signed-in
// socket changes (a companion signs in, or leaves). True if a queued send may still go
// out: `fd` is the signed-in socket (`client_fd`, -1 for none) and the session is the same.
// So it never reaches a socket that merely got the old one's number, signed in or not.
bool hub_session_current(int fd, uint32_t session, int client_fd, uint32_t client_session);

// A string member of a JSON object (NULL when missing or not a string), and a number member
// clamped to lo..hi (`fallback` when missing, not a number or not finite).
const char *hub_json_str(const struct cJSON *obj, const char *key);
int hub_json_int(const struct cJSON *obj, const char *key, int fallback, int lo, int hi);

// Message parsers: `data` may be NULL or of the wrong type; missing or
// invalid fields get the "unknown" defaults documented in ui.h.
// Lights and shortcuts are named back to the companion by id (`action`), so one whose id
// can't be kept byte for byte (24 bytes or more, not UTF-8, control characters) is left
// out rather than shown with an id the companion wouldn't know. Text that is only shown
// (names, labels, titles) is cut to fit.
uint32_t hub_parse_caps(const struct cJSON *arr);
void hub_parse_stats(const struct cJSON *data, ui_stats_t *s);
// title / artist point into the caller's buffers (HUB_MEDIA_TEXT_LEN each).
void hub_parse_media(const struct cJSON *data, ui_media_t *m, char *title, char *artist);
// `lyrics`: line / next point into the caller's buffers (HUB_LYRIC_TEXT_LEN each); both are
// "" when missing or not strings.
void hub_parse_lyrics(const struct cJSON *data, ui_lyrics_t *l, char *line, char *next);
void hub_parse_transit(const struct cJSON *data, ui_transit_t *t);
void hub_parse_github(const struct cJSON *data, ui_github_t *g);
int hub_parse_lights(const struct cJSON *data, ui_light_t *lights);           // UI_MAX_LIGHTS
int hub_parse_countdowns(const struct cJSON *data, ui_countdown_t *events);   // UI_MAX_COUNTDOWNS
// `state` ("up" | "down" | "error") wins; without it, `up` decides between up and down.
int hub_parse_sites(const struct cJSON *data, ui_site_t *sites);              // UI_MAX_SITES
int hub_parse_shortcuts(const struct cJSON *data, ui_shortcut_t *items);      // UI_MAX_SHORTCUTS
// Missing usage windows stay unknown (never 0 %); sessions with an unknown state are skipped.
void hub_parse_claude(const struct cJSON *data, ui_claude_t *c);
// `action_result`: false (and *r zeroed) without a string id, a boolean ok and a known kind.
bool hub_parse_action_result(const struct cJSON *data, ui_action_result_t *r);

// The parts of `hello` used to decide between two companions (the token is checked
// separately). `computer` is "" when not sent (older companions).
#define HUB_COMPUTER_LEN 32
typedef struct {
    char computer[HUB_COMPUTER_LEN];
    bool yield;  // "I was just replaced: don't take over from a companion that is still talking"
} hub_hello_t;
void hub_parse_hello(const struct cJSON *data, hub_hello_t *h);
// True: answer `busy` and keep the companion in place.
bool hub_hello_must_wait(const hub_hello_t *h, bool same_socket, bool other_online);

// Board diagnostics, sent as `diag` every 60 s while a companion is connected.
// Unknown values: lv_objects < 0, rssi == 0, stack_free < 0; those fields are left out.
typedef struct {
    const char *firmware;
    uint32_t uptime_s;
    uint32_t internal_free, internal_min_free, internal_largest;  // bytes, internal RAM
    uint32_t psram_free, psram_min_free;                          // bytes
    int lv_objects;     // LVGL objects on screen
    int rssi;           // dBm of the access point
    int reset_reason;   // esp_reset_reason_t
    int stack_free;     // bytes never used on the web server task's stack (high-water mark)
} hub_diag_t;
// Name of an esp_reset_reason_t value ("poweron", "panic", ...); "unknown" for anything else.
const char *hub_reset_reason_name(int reason);
// Fills a `diag` message's data object.
void hub_diag_fill(struct cJSON *data, const hub_diag_t *d);

// ---- the debug pages (GET /debug/screenshot, GET /debug/perf) ---------------------------
// What a request to them is told, decided in this order: switched off, not this board's own
// Host / a browser page of another site, no paired computer, then the token (checked by the
// caller, and only when this says HUB_DEBUG_CHECK_TOKEN: a wrong token pauses the sender).
typedef enum {
    HUB_DEBUG_OFF,          // the "Debug pages" setting is off
    HUB_DEBUG_FOREIGN,      // Host isn't the board's, or Origin isn't Host
    HUB_DEBUG_UNPAIRED,     // no computer is paired: nobody has a token worth trusting
    HUB_DEBUG_CHECK_TOKEN,  // go on to the token
} hub_debug_gate_t;
hub_debug_gate_t hub_debug_gate(bool enabled, bool host_ok, const char *origin, const char *host,
                                bool paired);

// The screenshot as a BMP: 16-bit RGB565 (BI_BITFIELDS), top-down rows (negative height, so the
// frame buffer can be streamed as it is), HUB_BMP_HEADER bytes of header and then w * h * 2
// bytes of pixels. Returns the header size; 0 when `cap` is too
// small, or w is odd (rows must be a multiple of 4 bytes), or w / h aren't in 2..4096.
#define HUB_BMP_HEADER 66
size_t hub_bmp_header(uint8_t *out, size_t cap, int w, int h);

// The body of GET /debug/perf: the `diag` numbers (uptime, heap, ...) plus frame timing and
// touch counters. `lvgl_stack_free` < 0: unknown.
struct cJSON;
void hub_perf_fill(struct cJSON *root, const hub_diag_t *d, const perf_snapshot_t *p, int lvgl_stack_free);
