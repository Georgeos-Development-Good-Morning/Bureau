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
#include "ui_types.h"

struct cJSON;

// Longest strings kept from the companion (bytes, including the final 0).
#define HUB_MEDIA_TEXT_LEN 160
#define HUB_LYRIC_TEXT_LEN 160
// Deepest JSON nesting accepted. cJSON parses recursively and allows 1000
// levels, far more than the web server task's stack can hold.
#define HUB_JSON_MAX_DEPTH 16

void hub_memzero(void *p, size_t n);

// Fixed-bound comparison of credentials up to 80 bytes.
// An empty credential never matches.
bool hub_token_equal(const char *got, const char *want);
// The menuconfig token when nobody set one: empty or "change-me". It signs nobody in.
bool hub_token_is_default(const char *token);

// Copies UTF-8 text: invalid bytes become '?', control characters other than
// '\n' become spaces, and text that doesn't fit is cut between characters.
// Always 0-terminates when cap > 0. Returns the length written.
size_t hub_utf8_copy(char *dst, size_t cap, const char *src);
// The same for text that is one line (a name, a shopping item): '\n' becomes a space too.
size_t hub_utf8_line(char *dst, size_t cap, const char *src);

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
bool hub_same_origin(const char *origin, const char *host, bool tls);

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
// `all` of a `lights` message: fills `entries` (UI_MAX_LIGHT_ENTRIES, zeroed first) and returns how
// many were kept: the first 16 whose id the board can send back (the others are skipped, not
// counted; ids are 1-23 bytes). Returns -1 when `all` is missing or not an array: that companion takes no hide/show.
// An empty `all` returns 0: a companion that does, with nothing to list (the Edit button shows).
int hub_parse_light_entries(const struct cJSON *data, ui_light_entry_t *entries);
int hub_parse_countdowns(const struct cJSON *data, ui_countdown_t *events);   // UI_MAX_COUNTDOWNS
// `state` ("up" | "down" | "error") wins; without it, `up` decides between up and down.
int hub_parse_sites(const struct cJSON *data, ui_site_t *sites);              // UI_MAX_SITES
int hub_parse_shortcuts(const struct cJSON *data, ui_shortcut_t *items);      // UI_MAX_SHORTCUTS
// Missing usage windows stay unknown (never 0 %); sessions with an unknown state are skipped.
void hub_parse_claude(const struct cJSON *data, ui_claude_t *c);
// `mic`: a UI_MIC_*; unknown unless `muted` is true or false.
int hub_parse_mic(const struct cJSON *data);
// `display`: false (nothing to store) unless `on` is true or false.
bool hub_parse_display(const struct cJSON *data, bool *on);
// `internet`: what is missing or not a number is unknown (-1), never 0.
void hub_parse_internet(const struct cJSON *data, ui_internet_t *n);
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

// ---- who may call a route (docs/adr/0004) ------------------------------------------------
// Every route of the web server is of one kind, and one function decides whether a request
// may have it. hub_server.c reads the headers, calls this, and sends the refusal.
typedef enum {
    HUB_ROUTE_WS,         // /ws: a browser page only from the board's own site; the token is the session's
    HUB_ROUTE_UPDATE,     // /update, /update/request, /update/status: never a web page; board's own Host; paired; token
    HUB_ROUTE_DEBUG,      // /debug/*: switched on; board's own Host; own-site pages only; paired; token
    HUB_ROUTE_PAGE,       // the shopping page and its list: the board's own Host
    HUB_ROUTE_PAGE_POST,  // the shopping page's commands: the board's own Host and a page of its own site
} hub_route_kind_t;

typedef struct {
    hub_route_kind_t kind;
    bool tls;             // the request came in on the HTTPS listener
    bool sec_fetch;  // browser fetch metadata was present
    bool plain_ok;        // the route table lets the plain (port 80) listener serve it
    const char *origin;   // Origin header; NULL or "" when there is none
    const char *host;     // Host header; NULL when there is none
    bool host_ok;         // hub_host_allowed() for the Host header (true when there is none)
    bool paired;          // a computer is paired (otherwise the menuconfig token is public knowledge)
    bool enabled;         // the setting behind the route is on (true for routes with no setting)
} hub_gate_in_t;

// The result: status 0 lets the request go on; otherwise the HTTP status to answer with
// (401, 403, 421) and the sentence to say.
typedef struct {
    int status;
    const char *why;
} hub_gate_t;

// Called only once everything else has passed, and only for kinds that carry a token here
// (a wrong token pauses its sender, so it must not be spent on a request refused anyway).
typedef bool (*hub_token_check_fn)(void *ctx);

hub_gate_t hub_route_gate(const hub_gate_in_t *in, hub_token_check_fn token_ok, void *ctx);

// A token bucket: `burst` at most, one more every `period_us`. Starts full (HUB_RATE_INIT).
typedef struct {
    int64_t last_us;
    int tokens;
} hub_rate_t;
#define HUB_RATE_INIT(burst) {0, (burst)}
bool hub_rate_take(hub_rate_t *r, int64_t now_us, int burst, int64_t period_us);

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
