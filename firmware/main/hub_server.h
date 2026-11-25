#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "ui.h"

// WebSocket server at ws://<hostname>.local/ws for the PC companion.
// Implements PROTOCOL.md v1.
void hub_server_start(void);

// True once the web server (WebSocket, shopping page, POST /update) is up.
bool hub_server_running(void);

// True while an authenticated companion has sent something in the last 5 s.
bool hub_server_pc_online(void);

// True if `token` is the companion token (compared in constant time). Failed
// checks are rate limited: within a second of a failure every check fails.
// Call from the web server task only.
bool hub_server_token_ok(const char *token);

// True if the companion token is empty or still the default "change-me".
bool hub_server_token_is_default(void);

// Send an `action` to the companion (kind: "shortcut" | "media" | "alert"). Safe from any task.
void hub_server_send_action(const char *kind, const char *id);

// ---- pure helpers -------------------------------------------------------------------
// No ESP-IDF dependencies: firmware/tests builds them on the host (HUB_HOST_TEST).
struct cJSON;

// Longest strings kept from the companion (bytes, including the final 0).
#define HUB_MEDIA_TEXT_LEN 160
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

// False if the JSON text nests arrays/objects deeper than max_depth.
bool hub_json_depth_ok(const char *text, size_t len, int max_depth);

// Album-art frame header check. See "Binary frames" in PROTOCOL.md.
typedef enum {
    HUB_ART_IGNORE,  // malformed, or a kind / format this firmware doesn't know
    HUB_ART_CLEAR,   // 0 x 0: remove the cover
    HUB_ART_SET,     // *w x *h RGB565 pixels follow the 8-byte header
} hub_art_t;
#define HUB_ART_MAX_SIDE 240
#define HUB_ART_HEADER   8
#define HUB_ART_MAX_FRAME (HUB_ART_HEADER + HUB_ART_MAX_SIDE * HUB_ART_MAX_SIDE * 2)
hub_art_t hub_art_check(const uint8_t *buf, size_t len, int *w, int *h);

// "#RRGGBB" -> 0xRRGGBB. False (and *out untouched) for anything else.
bool hub_parse_accent(const struct cJSON *v, uint32_t *out);

// True if a browser's Origin header names the same host as the Host header
// (or there is no Origin, as with curl). Used against cross-site POSTs.
bool hub_same_origin(const char *origin, const char *host);

// Message parsers: `data` may be NULL or of the wrong type; missing or
// invalid fields get the "unknown" defaults documented in ui.h.
uint32_t hub_parse_caps(const struct cJSON *arr);
void hub_parse_stats(const struct cJSON *data, ui_stats_t *s);
// title / artist point into the caller's buffers (HUB_MEDIA_TEXT_LEN each).
void hub_parse_media(const struct cJSON *data, ui_media_t *m, char *title, char *artist);
void hub_parse_transit(const struct cJSON *data, ui_transit_t *t);
void hub_parse_github(const struct cJSON *data, ui_github_t *g);
int hub_parse_lights(const struct cJSON *data, ui_light_t *lights);           // UI_MAX_LIGHTS
int hub_parse_countdowns(const struct cJSON *data, ui_countdown_t *events);   // UI_MAX_COUNTDOWNS
int hub_parse_sites(const struct cJSON *data, ui_site_t *sites);              // UI_MAX_SITES
int hub_parse_shortcuts(const struct cJSON *data, ui_shortcut_t *items);      // UI_MAX_SHORTCUTS
// Missing usage windows stay unknown (never 0 %); sessions with an unknown state are skipped.
void hub_parse_claude(const struct cJSON *data, ui_claude_t *c);
