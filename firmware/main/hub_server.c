// Bureau protocol v1 over WebSocket. See PROTOCOL.md at the repo root.
//
// One companion at a time. A socket must send a valid `hello` before anything
// else; after that its `stats`, `media` and `config` messages update the UI.
//
// The first half of this file (parsing and validation) has no ESP-IDF
// dependencies and is also built on the host by firmware/tests (HUB_HOST_TEST).
#include "hub_server.h"

#include <ctype.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"

// ---- pure helpers ---------------------------------------------------------------

bool hub_token_equal(const char *got, const char *want)
{
    if (!got || !want) return false;
    size_t a = strlen(got), b = strlen(want);
    // Walk the whole of `want` whatever `got` is, so the time taken says
    // nothing about how much of the guess was right, or how long it was.
    unsigned diff = (a != b) | (b == 0);
    for (size_t i = 0; i < b; i++) {
        unsigned char g = i < a ? (unsigned char)got[i] : 0;
        diff |= g ^ (unsigned char)want[i];
    }
    return diff == 0;
}

// ---- the pause after a wrong token ----------------------------------------------------
// See hub_server.h. A slot is in use only while its peer is paused.

bool hub_auth_paused(hub_auth_t *a, uint32_t addr, uint32_t now_ms)
{
    if (a->all && (uint32_t)(now_ms - a->all_ms) >= HUB_AUTH_PAUSE_MS) a->all = false;
    bool paused = a->all;
    for (int i = 0; i < HUB_AUTH_PEERS; i++) {
        if (!a->peer[i].used) continue;
        if ((uint32_t)(now_ms - a->peer[i].bad_ms) >= HUB_AUTH_PAUSE_MS) a->peer[i].used = false;  // served
        else if (a->peer[i].addr == addr) paused = true;
    }
    return paused;
}

void hub_auth_note_bad(hub_auth_t *a, uint32_t addr, uint32_t now_ms)
{
    hub_auth_paused(a, addr, now_ms);  // frees the slots of pauses that are over
    int slot = -1;
    for (int i = 0; i < HUB_AUTH_PEERS && slot < 0; i++) {
        if (a->peer[i].used && a->peer[i].addr == addr) slot = i;  // already paused: starts again
    }
    for (int i = 0; i < HUB_AUTH_PEERS && slot < 0; i++) {
        if (!a->peer[i].used) slot = i;
    }
    if (slot < 0) {
        // Every slot holds another peer that is paused right now: more guessers than
        // slots. Pause everybody, as a single shared pause would, so that a guesser
        // gains nothing by using many addresses; this one replaces the oldest.
        a->all = true;
        a->all_ms = now_ms;
        slot = 0;
        for (int i = 1; i < HUB_AUTH_PEERS; i++) {
            if ((uint32_t)(now_ms - a->peer[i].bad_ms) > (uint32_t)(now_ms - a->peer[slot].bad_ms)) slot = i;
        }
    }
    a->peer[slot].used = true;
    a->peer[slot].addr = addr;
    a->peer[slot].bad_ms = now_ms;
}

hub_token_result_t hub_auth_attempt(hub_auth_t *a, uint32_t addr, uint32_t now_ms, bool ok)
{
    if (hub_auth_paused(a, addr, now_ms)) return HUB_TOKEN_PAUSED;
    if (ok) return HUB_TOKEN_OK;
    hub_auth_note_bad(a, addr, now_ms);
    return HUB_TOKEN_BAD;
}

bool hub_session_current(int fd, uint32_t session, int client_fd, uint32_t client_session)
{
    return fd >= 0 && fd == client_fd && session == client_session;
}

// Length of the valid UTF-8 character at s, or 0 if it isn't one.
static size_t utf8_char_len(const unsigned char *s)
{
    unsigned char c = s[0];
    if (c < 0x80) return 1;
    size_t k;
    unsigned char lo = 0x80, hi = 0xBF;  // allowed range of the second byte
    if (c >= 0xC2 && c <= 0xDF) k = 2;
    else if (c >= 0xE0 && c <= 0xEF) {
        k = 3;
        if (c == 0xE0) lo = 0xA0;        // overlong
        if (c == 0xED) hi = 0x9F;        // UTF-16 surrogates
    } else if (c >= 0xF0 && c <= 0xF4) {
        k = 4;
        if (c == 0xF0) lo = 0x90;        // overlong
        if (c == 0xF4) hi = 0x8F;        // above U+10FFFF
    } else {
        return 0;
    }
    if (s[1] < lo || s[1] > hi) return 0;
    for (size_t i = 2; i < k; i++) {
        if ((s[i] & 0xC0) != 0x80) return 0;  // also stops at the final 0
    }
    return k;
}

size_t hub_utf8_copy(char *dst, size_t cap, const char *src)
{
    if (!dst || cap == 0) return 0;
    size_t n = 0;
    const unsigned char *s = (const unsigned char *)(src ? src : "");
    while (*s) {
        size_t k = utf8_char_len(s);
        if (n + (k ? k : 1) > cap - 1) break;
        if (k == 0) {
            dst[n++] = '?';
            s++;
        } else if (k == 1) {
            unsigned char c = *s++;
            dst[n++] = (c < ' ' && c != '\n') || c == 0x7F ? ' ' : (char)c;
        } else {
            memcpy(dst + n, s, k);
            n += k;
            s += k;
        }
    }
    dst[n] = 0;
    return n;
}

// "MAJOR[.MINOR[.PATCH]]": digits only, at most 5 per part, at most 3 parts.
static bool version_parse(const char *s, unsigned long out[3])
{
    if (!s || strnlen(s, 33) > 32) return false;
    unsigned long v[3] = {0, 0, 0};
    int part = 0;
    const char *p = s;
    for (;;) {
        int digits = 0;
        unsigned long n = 0;
        while (*p >= '0' && *p <= '9') {
            if (++digits > 5) return false;
            n = n * 10 + (unsigned long)(*p - '0');
            p++;
        }
        if (digits == 0) return false;
        v[part] = n;
        if (*p == 0) break;
        if (*p != '.' || ++part == 3) return false;
        p++;
    }
    memcpy(out, v, sizeof(v));
    return true;
}

bool hub_version_not_older(const char *got, const char *want)
{
    unsigned long a[3], b[3];
    if (!version_parse(got, a) || !version_parse(want, b)) return false;
    for (int i = 0; i < 3; i++) {
        if (a[i] != b[i]) return a[i] > b[i];
    }
    return true;
}

bool hub_json_depth_ok(const char *text, size_t len, int max_depth)
{
    int depth = 0;
    bool in_string = false, escaped = false;
    // All `len` bytes, 0 bytes included: cJSON_ParseWithLength() doesn't stop at one (it
    // skips it as white space, or keeps it inside a string) and parses what follows.
    for (size_t i = 0; i < len; i++) {
        char c = text[i];
        if (in_string) {
            if (escaped) escaped = false;
            else if (c == '\\') escaped = true;
            else if (c == '"') in_string = false;
        } else if (c == '"') {
            in_string = true;
        } else if (c == '[' || c == '{') {
            if (++depth > max_depth) return false;
        } else if (c == ']' || c == '}') {
            depth--;
        }
    }
    return true;
}

hub_art_t hub_art_check(const uint8_t *buf, size_t len, int *w, int *h)
{
    *w = *h = 0;
    if (!buf || len < HUB_ART_HEADER || buf[0] != 'B' || buf[1] != 'A') return HUB_ART_IGNORE;
    if (buf[2] != 1 || buf[3] != 1) return HUB_ART_IGNORE;  // only album art in RGB565 so far
    // Both are at most 0xFFFF, so w * h * 2 fits easily in size_t.
    size_t ww = (size_t)buf[4] | ((size_t)buf[5] << 8);
    size_t hh = (size_t)buf[6] | ((size_t)buf[7] << 8);
    if (ww == 0 || hh == 0 || ww > HUB_ART_MAX_SIDE || hh > HUB_ART_MAX_SIDE ||
        len != HUB_ART_HEADER + ww * hh * 2) {
        return HUB_ART_CLEAR;  // 0 x 0 means "no cover"; a broken frame shows none either
    }
    *w = (int)ww;
    *h = (int)hh;
    return HUB_ART_SET;
}

bool hub_parse_accent(const cJSON *v, uint32_t *out)
{
    if (!cJSON_IsString(v) || !v->valuestring) return false;
    const char *s = v->valuestring;
    if (s[0] != '#' || strlen(s) != 7) return false;
    uint32_t rgb = 0;
    for (int i = 1; i < 7; i++) {
        char c = s[i];
        int d = c >= '0' && c <= '9'   ? c - '0'
                : c >= 'a' && c <= 'f' ? c - 'a' + 10
                : c >= 'A' && c <= 'F' ? c - 'A' + 10
                                       : -1;
        if (d < 0) return false;
        rgb = (rgb << 4) | (uint32_t)d;
    }
    *out = rgb;
    return true;
}

// Host header value without a trailing ":80".
static size_t host_len(const char *s)
{
    size_t n = strlen(s);
    if (n > 3 && strcmp(s + n - 3, ":80") == 0) n -= 3;
    return n;
}

bool hub_same_origin(const char *origin, const char *host)
{
    if (!origin || !origin[0]) return true;  // not from a browser page
    if (!host || !host[0]) return false;
    static const char scheme[] = "http://";
    if (strncmp(origin, scheme, sizeof(scheme) - 1) != 0) return false;  // also "null"
    origin += sizeof(scheme) - 1;
    size_t a = host_len(origin), b = host_len(host);
    if (a != b || a == 0) return false;
    for (size_t i = 0; i < a; i++) {
        if (tolower((unsigned char)origin[i]) != tolower((unsigned char)host[i])) return false;
    }
    return true;
}

static bool same_name(const char *a, size_t an, const char *b)
{
    size_t bn = b ? strlen(b) : 0;
    if (an != bn || an == 0) return false;
    for (size_t i = 0; i < an; i++) {
        if (tolower((unsigned char)a[i]) != tolower((unsigned char)b[i])) return false;
    }
    return true;
}

bool hub_host_allowed(const char *host, const char *hostname, const char *ip)
{
    if (!host || !host[0]) return true;  // no Host header: not a browser
    size_t n = strnlen(host, 256);
    if (n >= 256 || host[0] == '[') return false;  // too long, or an IPv6 literal (the board has none)
    // Drop ":port" (any port: the board may sit behind a port forward).
    const char *colon = memchr(host, ':', n);
    if (colon) {
        size_t digits = n - (size_t)(colon - host) - 1;
        if (digits == 0 || digits > 5) return false;
        for (size_t i = 1; i <= digits; i++) {
            if (!isdigit((unsigned char)colon[i])) return false;
        }
        n = (size_t)(colon - host);
    }
    if (n > 0 && host[n - 1] == '.') n--;  // "bureau.local." is the same name
    if (n == 0) return false;
    if (ip && ip[0] && strcmp(ip, "0.0.0.0") != 0 && same_name(host, n, ip)) return true;
    if (!hostname || !hostname[0]) return false;
    if (same_name(host, n, hostname)) return true;
    size_t hn = strlen(hostname);
    return n == hn + 6 && same_name(host, hn, hostname) && same_name(host + hn, 6, ".local");
}

// A finite number, clamped to [lo, hi]; `fallback` if missing or not a number.
static double clamp_num(const cJSON *v, double fallback, double lo, double hi)
{
    if (!cJSON_IsNumber(v) || !isfinite(v->valuedouble)) return fallback;
    double d = v->valuedouble;
    return d < lo ? lo : d > hi ? hi : d;
}

static float num_or(const cJSON *obj, const char *key, float fallback, float lo, float hi)
{
    return (float)clamp_num(cJSON_GetObjectItemCaseSensitive(obj, key), fallback, lo, hi);
}

static int int_or(const cJSON *obj, const char *key, int fallback, int lo, int hi)
{
    return (int)clamp_num(cJSON_GetObjectItemCaseSensitive(obj, key), fallback, lo, hi);
}

static const char *str_of(const cJSON *obj, const char *key)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    return cJSON_IsString(v) ? v->valuestring : NULL;
}

// Copies the id of something the board names back in `action` (a shortcut, a light). False,
// with dst left empty, unless the copy is the id byte for byte: one that is too long, isn't
// UTF-8 or has control characters would be cut or altered, and every tap on it would then
// name something the companion has never heard of.
static bool id_copy(char *dst, size_t cap, const char *id)
{
    if (id && strlen(id) < cap) {
        hub_utf8_copy(dst, cap, id);
        if (strcmp(dst, id) == 0) return true;
    }
    memset(dst, 0, cap);
    return false;
}

const char *hub_hello_token(const cJSON *data)
{
    const char *token = str_of(data, "token");
    return token ? token : "";
}

#define BIG 1000000000  // bigger than any real count, small enough for an int

uint32_t hub_parse_caps(const cJSON *arr)
{
    static const struct { const char *name; uint32_t bit; } map[] = {
        {"stats.cpu", CAP_STATS_CPU}, {"stats.ram", CAP_STATS_RAM}, {"stats.gpu", CAP_STATS_GPU},
        {"stats.disk", CAP_STATS_DISK}, {"stats.net", CAP_STATS_NET}, {"media", CAP_MEDIA},
        {"shortcuts", CAP_SHORTCUTS}, {"claude", CAP_CLAUDE}, {"transit", CAP_TRANSIT},
        {"github", CAP_GITHUB}, {"lights", CAP_LIGHTS},
        {"countdowns", CAP_COUNTDOWNS}, {"uptime", CAP_UPTIME},
    };
    uint32_t caps = 0;
    if (!cJSON_IsArray(arr)) return 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, arr) {
        if (!cJSON_IsString(item)) continue;
        for (size_t i = 0; i < sizeof(map) / sizeof(map[0]); i++) {
            if (strcmp(item->valuestring, map[i].name) == 0) caps |= map[i].bit;
        }
    }
    return caps;
}

void hub_parse_stats(const cJSON *data, ui_stats_t *s)
{
    const cJSON *cpu = cJSON_GetObjectItemCaseSensitive(data, "cpu");
    const cJSON *ram = cJSON_GetObjectItemCaseSensitive(data, "ram");
    const cJSON *gpu = cJSON_GetObjectItemCaseSensitive(data, "gpu");
    const cJSON *net = cJSON_GetObjectItemCaseSensitive(data, "net");
    const cJSON *disk = cJSON_GetObjectItemCaseSensitive(data, "disk");

    *s = (ui_stats_t){
        .cpu_load = num_or(cpu, "load", -1, -1, 100),
        .cpu_temp = num_or(cpu, "temp", -1, -1, 1000),
        .ram_used_mb = int_or(ram, "used_mb", 0, 0, BIG),
        .ram_total_mb = int_or(ram, "total_mb", 0, 0, BIG),
        .gpu_load = num_or(gpu, "load", -1, -1, 100),
        .gpu_temp = num_or(gpu, "temp", -1, -1, 1000),
        .vram_used_mb = int_or(gpu, "vram_used_mb", 0, 0, BIG),
        .vram_total_mb = int_or(gpu, "vram_total_mb", 0, 0, BIG),
        .net_down_kbps = num_or(net, "down_kbps", 0, 0, 1e9f),
        .net_up_kbps = num_or(net, "up_kbps", 0, 0, 1e9f),
        .disk_used_gb = num_or(disk, "used_gb", 0, 0, 1e9f),
        .disk_total_gb = num_or(disk, "total_gb", 0, 0, 1e9f),
    };
    if (s->ram_total_mb > 0) {
        float pct = 100.0f * (float)s->ram_used_mb / (float)s->ram_total_mb;
        s->ram_pct = pct > 100 ? 100 : pct;
    } else {
        s->ram_pct = -1;
    }
}

void hub_parse_media(const cJSON *data, ui_media_t *m, char *title, char *artist)
{
    const char *t = str_of(data, "title"), *a = str_of(data, "artist");
    if (t) hub_utf8_copy(title, HUB_MEDIA_TEXT_LEN, t);
    if (a) hub_utf8_copy(artist, HUB_MEDIA_TEXT_LEN, a);
    *m = (ui_media_t){
        .playing = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "playing")),
        .title = t ? title : NULL,
        .artist = a ? artist : NULL,
        .position_s = int_or(data, "position_s", 0, 0, BIG),
        .duration_s = int_or(data, "duration_s", 0, 0, BIG),
    };
    m->has_accent = hub_parse_accent(cJSON_GetObjectItemCaseSensitive(data, "accent"), &m->accent);
    m->can_seek = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "can_seek"));
    m->can_volume = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "can_volume"));
    const cJSON *vol = cJSON_GetObjectItemCaseSensitive(data, "volume");
    m->volume = cJSON_IsNumber(vol) && isfinite(vol->valuedouble) ? (int)(clamp_num(vol, 0, 0, 100) + 0.5) : -1;
}

void hub_parse_transit(const cJSON *data, ui_transit_t *t)
{
    memset(t, 0, sizeof(*t));
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "lines")) {
        if (t->n_lines >= UI_TRANSIT_LINES) break;
        const char *id = str_of(item, "id"), *status = str_of(item, "status"), *text = str_of(item, "text");
        if (!id || !status) continue;
        ui_transit_line_t *line = &t->lines[t->n_lines++];
        hub_utf8_copy(line->id, sizeof(line->id), id);
        line->status = strcmp(status, "normal") == 0  ? UI_LINE_NORMAL
                       : strcmp(status, "alert") == 0 ? UI_LINE_ALERT
                                                      : UI_LINE_UNKNOWN;
        if (text) hub_utf8_copy(line->text, sizeof(line->text), text);
    }
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "departures")) {
        if (t->n_deps >= UI_TRANSIT_DEPS) break;
        const char *route = str_of(item, "route"), *label = str_of(item, "label");
        if (!route) continue;
        ui_transit_dep_t *dep = &t->deps[t->n_deps++];
        hub_utf8_copy(dep->route, sizeof(dep->route), route);
        if (label) hub_utf8_copy(dep->label, sizeof(dep->label), label);
        const cJSON *m;
        cJSON_ArrayForEach(m, cJSON_GetObjectItemCaseSensitive(item, "minutes")) {
            if (dep->n_minutes >= 3) break;
            if (cJSON_IsNumber(m) && isfinite(m->valuedouble)) {
                dep->minutes[dep->n_minutes++] = (int)clamp_num(m, 0, -10000, 10000);
            }
        }
    }
}

void hub_parse_github(const cJSON *data, ui_github_t *g)
{
    memset(g, 0, sizeof(*g));
    const char *user = str_of(data, "user");
    if (user) hub_utf8_copy(g->user, sizeof(g->user), user);
    g->total = int_or(data, "total", 0, 0, BIG);
    g->streak = int_or(data, "streak", 0, 0, BIG);
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "weeks")) {
        if (g->n_weeks >= UI_GH_WEEKS) break;
        if (!cJSON_IsString(item)) continue;
        // One digit per day, e.g. "0123400".
        const char *s = item->valuestring;
        int d = 0;
        for (; d < 7 && s[d] >= '0' && s[d] <= '4'; d++) g->level[g->n_weeks][d] = (uint8_t)(s[d] - '0');
        g->days[g->n_weeks++] = (uint8_t)d;
    }
    const cJSON *counts = cJSON_GetObjectItemCaseSensitive(data, "counts");
    g->prs = int_or(counts, "prs", -1, -1, BIG);
    g->reviews = int_or(counts, "reviews", -1, -1, BIG);
    g->issues = int_or(counts, "issues", -1, -1, BIG);
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "ci")) {
        if (g->n_ci >= UI_GH_REPOS) break;
        const char *repo = str_of(item, "repo"), *st = str_of(item, "status");
        if (!repo) continue;
        hub_utf8_copy(g->ci[g->n_ci].repo, sizeof(g->ci[0].repo), repo);
        if (!st) st = "";
        g->ci[g->n_ci].status = strcmp(st, "success") == 0   ? UI_CI_SUCCESS
                                : strcmp(st, "failure") == 0 ? UI_CI_FAILURE
                                : strcmp(st, "running") == 0 ? UI_CI_RUNNING
                                                             : UI_CI_UNKNOWN;
        g->n_ci++;
    }
}

// A light scene's id: 1-7 ASCII letters, digits, '-' or '_'. Anything else is not shown.
static bool scene_id_ok(const char *s)
{
    size_t n = s ? strlen(s) : 0;
    if (n == 0 || n >= sizeof(((ui_light_scene_t *)0)->id)) return false;
    for (size_t i = 0; i < n; i++) {
        if (!isalnum((unsigned char)s[i]) && s[i] != '-' && s[i] != '_') return false;
    }
    return true;
}

int hub_parse_lights(const cJSON *data, ui_light_t *lights)
{
    memset(lights, 0, sizeof(ui_light_t) * UI_MAX_LIGHTS);
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "lights")) {
        if (n >= UI_MAX_LIGHTS) break;
        const char *id = str_of(item, "id"), *name = str_of(item, "name"), *kind = str_of(item, "kind");
        const cJSON *on = cJSON_GetObjectItemCaseSensitive(item, "on");
        ui_light_t *l = &lights[n];
        if (!id_copy(l->id, sizeof(l->id), id)) continue;  // no id, or one the board can't send back: not shown
        n++;
        hub_utf8_copy(l->name, sizeof(l->name), name ? name : id);
        l->scene = kind && strcmp(kind, "scene") == 0;
        l->on = cJSON_IsBool(on) ? cJSON_IsTrue(on) : -1;  // null or missing = unknown
        l->brightness = int_or(item, "brightness", -1, 1, 100);  // 1-100; -1 (unknown) only without a number
        l->can_on_off = !l->scene && cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "can_on_off"));
        l->color = l->kelvin = -1;
        // Only says why a state is unknown; ignored with a known state, and unknown values are OK.
        const char *link = str_of(item, "link");
        if (l->on < 0 && !l->scene && link) {
            l->link = strcmp(link, "searching") == 0     ? UI_LINK_SEARCHING
                      : strcmp(link, "unreachable") == 0 ? UI_LINK_UNREACHABLE
                                                         : UI_LINK_OK;
        }
        if (l->scene) continue;
        l->can_color = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "can_color"));
        const char *via = str_of(item, "via");  // only changes what the board suggests checking
        l->bluetooth = via && strcmp(via, "bluetooth") == 0;
        // A colour or a white, never both: a colour wins (a light shows one or the other).
        uint32_t rgb;
        if (hub_parse_accent(cJSON_GetObjectItemCaseSensitive(item, "color"), &rgb)) {
            l->color = (int32_t)rgb;
        } else {
            l->kelvin = int_or(item, "kelvin", -1, 2000, 9000);
        }
        const cJSON *sc;
        cJSON_ArrayForEach(sc, cJSON_GetObjectItemCaseSensitive(item, "scenes")) {
            if (l->n_scenes >= UI_LIGHT_SCENES) break;
            const char *sid = str_of(sc, "id"), *sname = str_of(sc, "name");
            if (!scene_id_ok(sid)) continue;  // it is sent back: only an id that survives the copy
            ui_light_scene_t *s = &l->scenes[l->n_scenes++];
            memcpy(s->id, sid, strlen(sid) + 1);
            hub_utf8_copy(s->name, sizeof(s->name), sname ? sname : sid);
        }
    }
    return n;
}

// Two ASCII digits at s, or -1.
static int two_digits(const char *s)
{
    if (s[0] < '0' || s[0] > '9' || s[1] < '0' || s[1] > '9') return -1;
    return (s[0] - '0') * 10 + (s[1] - '0');
}

int hub_parse_countdowns(const cJSON *data, ui_countdown_t *events)
{
    memset(events, 0, sizeof(ui_countdown_t) * UI_MAX_COUNTDOWNS);
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "events")) {
        if (n >= UI_MAX_COUNTDOWNS) break;
        const char *title = str_of(item, "title"), *date = str_of(item, "date");
        if (!title) continue;
        ui_countdown_t *e = &events[n++];
        hub_utf8_copy(e->title, sizeof(e->title), title);
        e->days = int_or(item, "days", 0, -100000, 100000);
        // "2026-12-15": only the month and day are shown.
        if (date && strlen(date) >= 10 && date[4] == '-' && date[7] == '-') {
            int month = two_digits(date + 5), day = two_digits(date + 8);
            if (month >= 1 && month <= 12 && day >= 1 && day <= 31) {
                e->month = month;
                e->day = day;
            }
        }
    }
    return n;
}

int hub_parse_sites(const cJSON *data, ui_site_t *sites)
{
    memset(sites, 0, sizeof(ui_site_t) * UI_MAX_SITES);
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "sites")) {
        if (n >= UI_MAX_SITES) break;
        const char *name = str_of(item, "name");
        if (!name) continue;
        hub_utf8_copy(sites[n].name, sizeof(sites[n].name), name);
        const char *state = str_of(item, "state");
        bool up = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "up"));
        sites[n].state = !state                       ? (up ? UI_SITE_UP : UI_SITE_DOWN)
                         : strcmp(state, "up") == 0   ? UI_SITE_UP
                         : strcmp(state, "down") == 0 ? UI_SITE_DOWN
                         : strcmp(state, "error") == 0 ? UI_SITE_ERROR
                                                       : (up ? UI_SITE_UP : UI_SITE_DOWN);  // a newer state
        sites[n].up = sites[n].state == UI_SITE_UP;
        sites[n].ms = int_or(item, "ms", 0, 0, BIG);
        n++;
    }
    return n;
}

int hub_parse_shortcuts(const cJSON *data, ui_shortcut_t *items)
{
    memset(items, 0, sizeof(ui_shortcut_t) * UI_MAX_SHORTCUTS);
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "shortcuts")) {
        if (n >= UI_MAX_SHORTCUTS) break;
        const char *id = str_of(item, "id"), *label = str_of(item, "label");
        if (!id_copy(items[n].id, UI_ID_LEN, id)) continue;  // as for a light
        hub_utf8_copy(items[n].label, UI_LABEL_LEN, label ? label : id);
        n++;
    }
    return n;
}

// One usage window: {"pct": 42, "resets_in_s": 7200}. Without a usable pct it stays unknown.
static void claude_window(const cJSON *w, ui_claude_window_t *out)
{
    const cJSON *pct = cJSON_GetObjectItemCaseSensitive(w, "pct");
    out->known = cJSON_IsObject(w) && cJSON_IsNumber(pct) && isfinite(pct->valuedouble);
    out->pct = out->known ? (int)(clamp_num(pct, 0, 0, 100) + 0.5) : 0;
    out->resets_in_s = out->known ? int_or(w, "resets_in_s", -1, 0, BIG) : -1;
}

void hub_parse_claude(const cJSON *data, ui_claude_t *c)
{
    memset(c, 0, sizeof(*c));
    const cJSON *usage = cJSON_GetObjectItemCaseSensitive(data, "usage");
    claude_window(cJSON_GetObjectItemCaseSensitive(usage, "five_hour"), &c->five_hour);
    claude_window(cJSON_GetObjectItemCaseSensitive(usage, "seven_day"), &c->seven_day);
    // A weekly limit on one model: only with a name to show it under.
    const cJSON *model = cJSON_GetObjectItemCaseSensitive(usage, "seven_day_model");
    const char *label = str_of(model, "label");
    if (label) hub_utf8_copy(c->model_label, sizeof(c->model_label), label);
    if (c->model_label[0]) claude_window(model, &c->model_week);
    else c->model_week.resets_in_s = -1;
    if (!c->model_week.known) c->model_label[0] = 0;  // a name with nothing to show under it
    c->usage_known = c->five_hour.known || c->seven_day.known || c->model_week.known;
    c->age_s = c->usage_known ? int_or(usage, "age_s", -1, 0, BIG) : -1;

    static const char *const STATES[] = {[UI_CLAUDE_WORKING] = "working", [UI_CLAUDE_PERMISSION] = "permission",
                                         [UI_CLAUDE_INPUT] = "input", [UI_CLAUDE_DONE] = "done",
                                         [UI_CLAUDE_QUESTION] = "question"};
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "sessions")) {
        if (c->n_sessions >= UI_CLAUDE_SESSIONS) break;
        const char *state = str_of(item, "state");
        if (!state) continue;
        int st = -1;
        for (int k = 0; k < UI_CLAUDE_STATE_COUNT; k++) {
            if (strcmp(state, STATES[k]) == 0) st = k;
        }
        if (st < 0) continue;  // a state from a newer companion: ignored
        const char *id = str_of(item, "id"), *project = str_of(item, "project"), *detail = str_of(item, "detail"),
                   *agent = str_of(item, "agent");
        ui_claude_session_t *s = &c->sessions[c->n_sessions++];
        s->state = st;
        if (id) hub_utf8_copy(s->id, sizeof(s->id), id);
        if (project) hub_utf8_copy(s->project, sizeof(s->project), project);
        if (detail) hub_utf8_copy(s->detail, sizeof(s->detail), detail);
        if (agent) hub_utf8_copy(s->agent, sizeof(s->agent), agent);
        s->age_s = int_or(item, "age_s", -1, 0, BIG);
    }
}

bool hub_parse_action_result(const cJSON *data, ui_action_result_t *r)
{
    memset(r, 0, sizeof(*r));
    const char *kind = str_of(data, "kind"), *id = str_of(data, "id"), *error = str_of(data, "error");
    const cJSON *ok = cJSON_GetObjectItemCaseSensitive(data, "ok");
    if (!kind || !id || !id[0] || !cJSON_IsBool(ok)) return false;
    if (strcmp(kind, "shortcut") == 0) r->kind = UI_ACT_SHORTCUT;
    else if (strcmp(kind, "light") == 0) r->kind = UI_ACT_LIGHT;
    else if (strcmp(kind, "media") == 0) r->kind = UI_ACT_MEDIA;
    else return false;  // a kind from a newer companion
    // An id longer than the buffer could only match by accident once cut: drop it.
    if (strlen(id) >= sizeof(r->id)) {
        memset(r, 0, sizeof(*r));
        return false;
    }
    hub_utf8_copy(r->id, sizeof(r->id), id);
    r->ok = cJSON_IsTrue(ok);
    if (!r->ok && error) hub_utf8_copy(r->error, sizeof(r->error), error);
    return true;
}

void hub_parse_hello(const cJSON *data, hub_hello_t *h)
{
    memset(h, 0, sizeof(*h));
    const char *computer = str_of(cJSON_GetObjectItemCaseSensitive(data, "companion"), "computer");
    if (computer) hub_utf8_copy(h->computer, sizeof(h->computer), computer);
    h->yield = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "yield"));
}

bool hub_hello_must_wait(const hub_hello_t *h, bool same_socket, bool other_online)
{
    // Newest wins, unless the newcomer offered to wait (it was just replaced) and
    // the companion in place is still talking. A silent one (a dead socket after
    // a sleep or a crash) is always replaced.
    return h->yield && !same_socket && other_online;
}

const char *hub_reset_reason_name(int reason)
{
    // esp_reset_reason_t, in its order (checked against esp_system.h on the board).
    static const char *const NAMES[] = {"unknown", "poweron", "external", "software", "panic", "int_wdt",
                                        "task_wdt", "wdt", "deepsleep", "brownout", "sdio", "usb",
                                        "jtag", "efuse", "power_glitch", "cpu_lockup"};
    if (reason < 0 || reason >= (int)(sizeof(NAMES) / sizeof(NAMES[0]))) return "unknown";
    return NAMES[reason];
}

void hub_diag_fill(cJSON *data, const hub_diag_t *d)
{
    char fw[32];
    hub_utf8_copy(fw, sizeof(fw), d->firmware ? d->firmware : "");
    cJSON_AddStringToObject(data, "firmware", fw);
    cJSON_AddNumberToObject(data, "uptime_s", d->uptime_s);
    cJSON *heap = cJSON_AddObjectToObject(data, "heap");
    cJSON_AddNumberToObject(heap, "internal_free", d->internal_free);
    cJSON_AddNumberToObject(heap, "internal_min_free", d->internal_min_free);
    cJSON_AddNumberToObject(heap, "internal_largest", d->internal_largest);
    cJSON_AddNumberToObject(heap, "psram_free", d->psram_free);
    cJSON_AddNumberToObject(heap, "psram_min_free", d->psram_min_free);
    if (d->stack_free >= 0) cJSON_AddNumberToObject(data, "httpd_stack_free", d->stack_free);
    if (d->lv_objects >= 0) cJSON_AddNumberToObject(data, "lv_objects", d->lv_objects);
    if (d->rssi != 0) cJSON_AddNumberToObject(data, "rssi", d->rssi);
    cJSON_AddStringToObject(data, "reset_reason", hub_reset_reason_name(d->reset_reason));
}

#ifndef HUB_HOST_TEST
// ---- everything below runs on the board only -----------------------------------------

#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

#include "display.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_http_server.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sdkconfig.h"
#include "net.h"
#include "ota.h"
#include "pair.h"
#include "shopping_web.h"

static const char *TAG = "hub";

#define PROTOCOL_VERSION   1
#define MAX_FRAME          (16 * 1024)
#define PREAUTH_MAX        2048      // a hello is small; don't buffer more before auth
#define ONLINE_TIMEOUT_MS  5000

static httpd_handle_t s_server;
static volatile bool s_running;
static volatile int s_client = -1;   // the signed-in companion's socket; set by the web server task only
static volatile uint32_t s_session;  // goes up each time s_client changes (same task)
static char s_client_computer[HUB_COMPUTER_LEN];  // its `hello`'s computer name; httpd task only
// What it signed in with, so forgetting a paired computer can end its session (httpd task only):
// the menuconfig token, or a paired token (kept to look it up again; never logged).
static bool s_client_kconfig;
static char s_client_token[PAIR_TOKEN_HEX + 1];
static volatile uint32_t s_last_rx_ms;
static hub_auth_t s_auth;            // who is paused after a wrong token; web server task only

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

// ---- sending -----------------------------------------------------------------
// httpd sockets must be written from the httpd task, so every send is queued.

typedef struct {
    int fd;
    bool close_after;
    bool companion;    // meant for the signed-in companion, in the session `session`
    uint32_t session;
    size_t len;
    char data[];
} send_job_t;

static void send_work(void *arg)
{
    send_job_t *job = arg;
    // The socket may have closed, and its number been reused by a plain HTTP
    // request (the shopping page), since this job was queued.
    bool deliver = httpd_ws_get_fd_info(s_server, job->fd) == HTTPD_WS_CLIENT_WEBSOCKET;
    // Or by another WebSocket, which may not have signed in: what was queued for the
    // companion goes out only if that session is still the one signed in. (This is the
    // task that changes s_client and s_session, so they hold while this runs.)
    if (job->companion && !hub_session_current(job->fd, job->session, s_client, s_session)) deliver = false;
    if (deliver) {
        httpd_ws_frame_t f = {
            .type = HTTPD_WS_TYPE_TEXT,
            .payload = (uint8_t *)job->data,
            .len = job->len,
            .final = true,
        };
        httpd_ws_send_frame_async(s_server, job->fd, &f);
        if (job->close_after) httpd_sess_trigger_close(s_server, job->fd);
    }
    free(job);
}

static void queue_send(int fd, cJSON *msg, bool close_after, bool companion, uint32_t session)
{
    char *json = cJSON_PrintUnformatted(msg);
    cJSON_Delete(msg);
    if (!s_server || fd < 0) {
        free(json);
        return;
    }
    bool queued = false;
    size_t len = json ? strlen(json) : 0;
    send_job_t *job = json ? malloc(sizeof(send_job_t) + len + 1) : NULL;
    if (job) {
        job->fd = fd;
        job->close_after = close_after;
        job->companion = companion;
        job->session = session;
        job->len = len;
        memcpy(job->data, json, len + 1);
        queued = httpd_queue_work(s_server, send_work, job) == ESP_OK;
        if (!queued) free(job);
    }
    free(json);
    // Out of memory: the message is lost, but a socket meant to close still closes.
    if (!queued && close_after) httpd_sess_trigger_close(s_server, fd);
}

// An answer to the socket a message just came from, signed in or not (`error`, `paired`).
static void send_to(int fd, cJSON *msg, bool close_after)
{
    queue_send(fd, msg, close_after, false, 0);
}

// To the signed-in companion: `fd` and `session` are s_client and s_session as the caller
// read them. Dropped if the companion has gone or changed by the time it would be sent.
static void send_to_companion(int fd, uint32_t session, cJSON *msg)
{
    queue_send(fd, msg, false, true, session);
}

static cJSON *envelope(const char *type, cJSON **data_out)
{
    cJSON *msg = cJSON_CreateObject();
    cJSON_AddNumberToObject(msg, "v", PROTOCOL_VERSION);
    cJSON_AddStringToObject(msg, "type", type);
    *data_out = cJSON_AddObjectToObject(msg, "data");
    return msg;
}

// `replaced` / `busy` also name the other computer (`by`), when its companion said.
static void send_error_by(int fd, const char *code, const char *by)
{
    cJSON *data;
    cJSON *msg = envelope("error", &data);
    cJSON_AddStringToObject(data, "code", code);
    if (by && by[0]) cJSON_AddStringToObject(data, "by", by);
    send_to(fd, msg, true);
}

static void send_error(int fd, const char *code) { send_error_by(fd, code, NULL); }

void hub_server_send_action(const char *kind, const char *id)
{
    cJSON *data;
    cJSON *msg = envelope("action", &data);
    cJSON_AddStringToObject(data, "kind", kind);
    cJSON_AddStringToObject(data, "id", id);
    // Read here in the UI task, while the web server task may be changing them. Whatever
    // pair comes out, send_work() checks it against the companion signed in when it runs.
    uint32_t session = s_session;
    int fd = s_client;
    send_to_companion(fd, session, msg);
}

// ---- receiving -----------------------------------------------------------------

static bool kconfig_token_is_default(void)
{
    return CONFIG_BUREAU_TOKEN[0] == 0 || strcmp(CONFIG_BUREAU_TOKEN, "change-me") == 0;
}

// The peer's IPv4 address, as the key of its wrong-token pause (network byte order; it is
// only compared). 0 when it can't be told (or isn't IPv4): those peers share one pause.
static uint32_t peer_addr(int fd)
{
    struct sockaddr_storage ss;
    socklen_t len = sizeof(ss);
    memset(&ss, 0, sizeof(ss));
    if (fd < 0 || getpeername(fd, (struct sockaddr *)&ss, &len) != 0) return 0;
    if (ss.ss_family == AF_INET) {
        struct sockaddr_in in;
        memcpy(&in, &ss, sizeof(in));
        return in.sin_addr.s_addr;
    }
#if CONFIG_LWIP_IPV6
    if (ss.ss_family == AF_INET6) {
        // With IPv6 in lwIP the server's socket is an IPv6 one, and a computer on IPv4
        // shows up as ::ffff:a.b.c.d.
        static const uint8_t mapped[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF};
        struct sockaddr_in6 in6;
        memcpy(&in6, &ss, sizeof(in6));
        if (memcmp(in6.sin6_addr.s6_addr, mapped, sizeof(mapped)) == 0) {
            uint32_t v4;
            memcpy(&v4, in6.sin6_addr.s6_addr + sizeof(mapped), sizeof(v4));
            return v4;
        }
    }
#endif
    return 0;
}

// Two kinds of token sign in: the one set in menuconfig (unless it is empty or
// "change-me", which anyone could guess) and those handed out by pairing.
// Both are always checked, each in constant time. After a wrong one, the peer that
// sent it is paused: see hub_auth_attempt().
// Runs in the httpd task only (WebSocket hello and POST /update; `pair` uses the same
// pauses), so s_auth needs no lock.
static hub_token_result_t check_token(uint32_t peer, const char *got)
{
    if (!got) got = "";  // no token is a wrong token
    bool ok = hub_token_equal(got, CONFIG_BUREAU_TOKEN) & !kconfig_token_is_default();
    ok |= pair_token_ok(got);
    return hub_auth_attempt(&s_auth, peer, now_ms(), ok);
}

bool hub_server_req_token_ok(struct httpd_req *req, const char *token)
{
    return check_token(peer_addr(httpd_req_to_sockfd(req)), token) == HUB_TOKEN_OK;
}

bool hub_server_token_ok(const char *token)
{
    return check_token(0, token) == HUB_TOKEN_OK;  // whose request this is isn't known here
}

bool hub_server_token_is_default(void)
{
    return pair_no_credentials();
}

// `pair`: a computer sends the code shown on the screen and gets a token of its
// own back in `paired`. See PROTOCOL.md and pair.h. The socket closes either
// way; the companion then signs in with `hello` as usual.
static void on_pair(int fd, int v, const cJSON *data)
{
    if (v != PROTOCOL_VERSION) {
        send_error(fd, "bad_version");
        return;
    }
    uint32_t peer = peer_addr(fd);
    if (hub_auth_paused(&s_auth, peer, now_ms())) {
        httpd_sess_trigger_close(s_server, fd);  // as for a wrong token: no answer
        return;
    }
    char code[PAIR_CODE_LEN + 2], name[PAIR_NAME_LEN];
    hub_utf8_copy(code, sizeof(code), str_of(data, "code"));
    hub_utf8_copy(name, sizeof(name), str_of(cJSON_GetObjectItemCaseSensitive(data, "companion"), "name"));
    static char token[PAIR_TOKEN_HEX + 1];  // httpd task only
    pair_result_t r = pair_attempt(code, name, token);
    if (r != PAIR_OK) {
        if (r == PAIR_WRONG || r == PAIR_LOCKED) hub_auth_note_bad(&s_auth, peer, now_ms());
        send_error(fd, r == PAIR_WRONG ? "bad_code" : r == PAIR_LOCKED ? "pair_locked" : "pair_closed");
        return;
    }
    cJSON *pdata;
    cJSON *msg = envelope("paired", &pdata);
    cJSON_AddStringToObject(pdata, "token", token);
    cJSON *board = cJSON_AddObjectToObject(pdata, "board");
    cJSON_AddStringToObject(board, "name", CONFIG_BUREAU_HOSTNAME);
    send_to(fd, msg, true);
    memset(token, 0, sizeof(token));
    // A pairing under a name already on the list, or a fifth computer, pushes an older entry
    // off it: if that computer is signed in now, it is signed out, as Unpair does.
    hub_server_revalidate();
}

static void on_hello(int fd, int v, const cJSON *data)
{
    if (v != PROTOCOL_VERSION) {
        send_error(fd, "bad_version");
        return;
    }
    // A hello with no token, or one that isn't a string, is a wrong guess like any other:
    // it starts its sender's pause, and gets no answer during one.
    hub_token_result_t r = check_token(peer_addr(fd), hub_hello_token(data));
    if (r == HUB_TOKEN_PAUSED) {
        // This computer guessed wrong a moment ago. Hang up without an answer, so a
        // guesser learns nothing; a companion just reconnects.
        httpd_sess_trigger_close(s_server, fd);
        return;
    }
    if (r != HUB_TOKEN_OK) {
        ESP_LOGW(TAG, "hello with bad token from fd %d", fd);
        send_error(fd, "bad_token");
        return;
    }

    // Two companions (say autostart plus one started by hand) would otherwise
    // keep replacing each other. The replaced one is told so, and comes back
    // with `yield`; it then waits until the one in place goes quiet.
    static hub_hello_t hello;  // httpd task only
    hub_parse_hello(data, &hello);
    int old = s_client;
    if (hub_hello_must_wait(&hello, old == fd, hub_server_pc_online())) {
        send_error_by(fd, "busy", s_client_computer);
        return;
    }
    if (old != fd) {
        s_client = fd;
        s_session = s_session + 1;  // a new session: what is still queued for the last one is dropped
    }
    s_last_rx_ms = now_ms();
    if (old >= 0 && old != fd) send_error_by(old, "replaced", hello.computer);
    memcpy(s_client_computer, hello.computer, sizeof(s_client_computer));
    const char *tok = hub_hello_token(data);
    s_client_kconfig = !kconfig_token_is_default() && hub_token_equal(tok ? tok : "", CONFIG_BUREAU_TOKEN);
    hub_utf8_copy(s_client_token, sizeof(s_client_token), s_client_kconfig || !tok ? "" : tok);
    hub_server_trust_socket(fd);  // signed in: big frames may take longer over weak Wi-Fi

    char os[24];
    hub_utf8_copy(os, sizeof(os), str_of(cJSON_GetObjectItemCaseSensitive(data, "companion"), "os"));
    ESP_LOGI(TAG, "companion connected (%s)", os[0] ? os : "?");

    uint32_t caps = hub_parse_caps(cJSON_GetObjectItemCaseSensitive(data, "capabilities"));
    display_lock();
    ui_set_capabilities(caps);
    display_unlock();

    cJSON *wdata;
    cJSON *msg = envelope("welcome", &wdata);
    cJSON_AddStringToObject(wdata, "firmware", esp_app_get_description()->version);
    cJSON *screen = cJSON_AddObjectToObject(wdata, "screen");
    cJSON_AddNumberToObject(screen, "w", 800);
    cJSON_AddNumberToObject(screen, "h", 480);
    cJSON_AddNumberToObject(wdata, "art_max", HUB_ART_MAX_SIDE);  // covers up to this side are drawn 1:1
    send_to_companion(fd, s_session, msg);
}

static void on_stats(const cJSON *data)
{
    ui_stats_t s;
    hub_parse_stats(data, &s);
    display_lock();
    ui_set_stats(&s);
    display_unlock();
}

static void on_media(const cJSON *data)
{
    // Too big for the stack of the web server task.
    static char title[HUB_MEDIA_TEXT_LEN], artist[HUB_MEDIA_TEXT_LEN];
    ui_media_t m;
    hub_parse_media(data, &m, title, artist);
    display_lock();
    ui_set_media(&m);
    display_unlock();
}

static void on_transit(const cJSON *data)
{
    static ui_transit_t t;  // too big for the web server task's stack
    hub_parse_transit(data, &t);
    display_lock();
    ui_set_transit(&t);
    display_unlock();
}

static void on_github(const cJSON *data)
{
    static ui_github_t g;  // too big for the web server task's stack
    hub_parse_github(data, &g);
    display_lock();
    ui_set_github(&g);
    display_unlock();
}

static void on_lights(const cJSON *data)
{
    static ui_light_t lights[UI_MAX_LIGHTS];  // with their scenes, too big for the web server task's stack
    int n = hub_parse_lights(data, lights);
    display_lock();
    ui_set_lights(lights, n);
    display_unlock();
}

static void on_countdowns(const cJSON *data)
{
    ui_countdown_t events[UI_MAX_COUNTDOWNS];
    int n = hub_parse_countdowns(data, events);
    display_lock();
    ui_set_countdowns(events, n);
    display_unlock();
}

static void on_claude(const cJSON *data)
{
    static ui_claude_t c;  // kept off the web server task's stack
    hub_parse_claude(data, &c);
    display_lock();
    ui_set_claude(&c);
    display_unlock();
}

static void on_uptime(const cJSON *data)
{
    ui_site_t sites[UI_MAX_SITES];
    int n = hub_parse_sites(data, sites);
    display_lock();
    ui_set_sites(sites, n);
    display_unlock();
}

static void on_action_result(const cJSON *data)
{
    ui_action_result_t r;
    if (!hub_parse_action_result(data, &r)) return;
    display_lock();
    ui_action_result(&r);
    display_unlock();
}

// Binary frames carry images. See "Binary frames" in PROTOCOL.md.
static void on_binary(const uint8_t *buf, size_t len)
{
    int w, h;
    hub_art_t what = hub_art_check(buf, len, &w, &h);
    if (what == HUB_ART_IGNORE) return;
    display_lock();
    if (what == HUB_ART_SET) ui_set_album_art(buf + HUB_ART_HEADER, w, h);
    else ui_set_album_art(NULL, 0, 0);
    display_unlock();
}

static void on_config(const cJSON *data)
{
    ui_shortcut_t items[UI_MAX_SHORTCUTS];
    int n = hub_parse_shortcuts(data, items);
    // "lang" is no longer used: the UI is English only.

    display_lock();
    ui_set_shortcuts(items, n);
    display_unlock();
}

static void on_text(int fd, const char *text, size_t len)
{
    if (!hub_json_depth_ok(text, len, HUB_JSON_MAX_DEPTH)) {
        ESP_LOGW(TAG, "JSON nested too deep from fd %d", fd);
        return;
    }
    cJSON *msg = cJSON_ParseWithLength(text, len);
    if (!msg) {
        ESP_LOGW(TAG, "bad JSON from fd %d", fd);
        return;
    }
    const cJSON *type = cJSON_GetObjectItemCaseSensitive(msg, "type");
    const cJSON *data = cJSON_GetObjectItemCaseSensitive(msg, "data");
    int v = int_or(msg, "v", PROTOCOL_VERSION, -1, 1000);

    if (!cJSON_IsString(type)) {
        // ignore
    } else if (fd != s_client) {
        if (strcmp(type->valuestring, "hello") == 0) on_hello(fd, v, data);
        else if (strcmp(type->valuestring, "pair") == 0) on_pair(fd, v, data);
        else send_error(fd, "hello_required");
    } else {
        s_last_rx_ms = now_ms();
        const char *t = type->valuestring;
        if (strcmp(t, "stats") == 0) on_stats(data);
        else if (strcmp(t, "media") == 0) on_media(data);
        else if (strcmp(t, "config") == 0) on_config(data);
        else if (strcmp(t, "transit") == 0) on_transit(data);
        else if (strcmp(t, "github") == 0) on_github(data);
        else if (strcmp(t, "lights") == 0) on_lights(data);
        else if (strcmp(t, "countdowns") == 0) on_countdowns(data);
        else if (strcmp(t, "uptime") == 0) on_uptime(data);
        else if (strcmp(t, "claude") == 0) on_claude(data);
        else if (strcmp(t, "action_result") == 0) on_action_result(data);
        else if (strcmp(t, "hello") == 0) on_hello(fd, v, data);
        // Unknown types are ignored on purpose (forward compatibility).
    }
    cJSON_Delete(msg);
}

// ---- http / ws plumbing ----------------------------------------------------------

// Browsers let any web page open a WebSocket to any host but always say which page did it; the
// companion sends no Origin. Other sites' pages are refused here, before the handshake is
// answered (they could guess tokens and pairing codes, and hold the server's one task), and so
// is a page that re-pointed its own name at the board (DNS rebinding: Origin and Host then
// match, but Host isn't the board's). ESP-IDF never calls the URI handler for the handshake
// itself, so this check can only live in the pre-handshake callback.
#ifndef CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT
#error "CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT must be on: browser pages are refused in that callback"
#endif
static esp_err_t ws_origin_check(httpd_req_t *req)
{
    char origin[96] = "", host[96] = "";
    size_t olen = httpd_req_get_hdr_value_len(req, "Origin");
    if (olen == 0) return ESP_OK;
    if (olen < sizeof(origin) && httpd_req_get_hdr_value_str(req, "Origin", origin, sizeof(origin)) == ESP_OK &&
        hub_server_host_ok(req) &&
        httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) == ESP_OK && hub_same_origin(origin, host)) {
        return ESP_OK;
    }
    ESP_LOGW(TAG, "WebSocket from a web page on another site refused");
    httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "cross-site WebSocket");
    return ESP_FAIL;
}

static esp_err_t ws_handler(httpd_req_t *req)
{
    // A plain GET without the WebSocket upgrade (handshakes never reach this handler).
    if (req->method == HTTP_GET) return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "WebSocket only");
    httpd_ws_frame_t frame = {0};
    esp_err_t err = httpd_ws_recv_frame(req, &frame, 0);
    if (err != ESP_OK) return err;
    int fd = httpd_req_to_sockfd(req);
    if (frame.len == 0) return ESP_OK;
    bool binary = frame.type == HTTPD_WS_TYPE_BINARY;
    if (binary && fd != s_client) return ESP_FAIL;  // images only from the signed-in companion
    if (frame.len > (binary ? HUB_ART_MAX_FRAME : MAX_FRAME)) return ESP_FAIL;
    if (fd != s_client && frame.len > PREAUTH_MAX) return ESP_FAIL;

    uint8_t *buf = heap_caps_malloc(frame.len + 1, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return ESP_ERR_NO_MEM;
    frame.payload = buf;
    err = httpd_ws_recv_frame(req, &frame, frame.len);
    if (err == ESP_OK && !frame.final) {
        // Fragmented messages aren't reassembled; the companion never sends them.
        ESP_LOGW(TAG, "fragmented frame ignored");
    } else if (err == ESP_OK && frame.type == HTTPD_WS_TYPE_TEXT) {
        buf[frame.len] = 0;
        on_text(fd, (char *)buf, frame.len);
    } else if (err == ESP_OK && binary) {
        s_last_rx_ms = now_ms();
        on_binary(buf, frame.len);
    }
    free(buf);
    return err;
}

static void on_close(httpd_handle_t hd, int fd)
{
    if (fd == s_client) {
        s_client = -1;
        s_client_computer[0] = 0;
        s_client_kconfig = false;
        memset(s_client_token, 0, sizeof(s_client_token));
        s_session = s_session + 1;  // nothing queued for it goes to whoever gets this socket number next
        ESP_LOGI(TAG, "companion disconnected");
    }
    close(fd);
}

// After a paired computer was forgotten: a session signed in with a token that no longer
// signs in is told so and hung up on (it would otherwise keep sending until it reconnected).
static void revalidate_work(void *arg)
{
    (void)arg;
    int fd = s_client;
    if (fd < 0 || s_client_kconfig || pair_token_ok(s_client_token)) return;
    ESP_LOGI(TAG, "signed-in computer was forgotten: closing its session");
    send_error(fd, "bad_token");
    httpd_sess_trigger_close(s_server, fd);
}

void hub_server_revalidate(void)
{
    if (s_server) httpd_queue_work(s_server, revalidate_work, NULL);
}

// ---- diagnostics -------------------------------------------------------------------
// `diag` to the companion a few seconds after it signs in, then every minute. Collected in the
// web server task (queued from a timer) so counting LVGL objects can take the display lock
// the way the message handlers do.
#define DIAG_EVERY_MS (60 * 1000)
#define DIAG_POLL_US  (5 * 1000 * 1000)
static int s_diag_fd = -1;
static uint32_t s_diag_ms;

static void diag_work(void *arg)
{
    (void)arg;
    int fd = s_client;
    if (fd < 0) return;
    uint32_t now = now_ms();
    if (fd == s_diag_fd && (uint32_t)(now - s_diag_ms) < DIAG_EVERY_MS) return;
    s_diag_fd = fd;
    s_diag_ms = now;

    hub_diag_t d = {
        .firmware = esp_app_get_description()->version,
        .uptime_s = (uint32_t)(esp_timer_get_time() / 1000000),
        .internal_free = heap_caps_get_free_size(MALLOC_CAP_INTERNAL),
        .internal_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL),
        .internal_largest = heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL),
        .psram_free = heap_caps_get_free_size(MALLOC_CAP_SPIRAM),
        .psram_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_SPIRAM),
        .reset_reason = (int)esp_reset_reason(),
        .stack_free = (int)uxTaskGetStackHighWaterMark(NULL),  // bytes on ESP-IDF
    };
    wifi_ap_record_t ap;
    if (esp_wifi_sta_get_ap_info(&ap) == ESP_OK) d.rssi = ap.rssi;
    display_lock();
    d.lv_objects = ui_obj_count();
    display_unlock();

    cJSON *data;
    cJSON *msg = envelope("diag", &data);
    hub_diag_fill(data, &d);
    send_to_companion(fd, s_session, msg);
}

static void diag_timer_cb(void *arg)
{
    (void)arg;
    if (s_server && s_client >= 0) httpd_queue_work(s_server, diag_work, NULL);
}

// hub_reset_reason_name() lists esp_reset_reason_t in order.
_Static_assert(ESP_RST_POWERON == 1 && ESP_RST_PANIC == 4 && ESP_RST_BROWNOUT == 9 && ESP_RST_CPU_LOCKUP == 15,
               "esp_reset_reason_t changed: update hub_reset_reason_name()");

bool hub_server_pc_online(void)
{
    return s_client >= 0 && (uint32_t)(now_ms() - s_last_rx_ms) < ONLINE_TIMEOUT_MS;
}

bool hub_server_running(void)
{
    return s_running;
}

bool hub_server_host_ok(struct httpd_req *req)
{
    char host[96];
    size_t n = httpd_req_get_hdr_value_len(req, "Host");
    if (n == 0) return true;
    if (n >= sizeof(host) || httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) != ESP_OK) return false;
    return hub_host_allowed(host, CONFIG_BUREAU_HOSTNAME, net_ip());
}

// Receive timeouts. A 248 KB album cover over a weak link (seen at -72 dBm) can stall for more
// than 5 s mid-frame, which dropped the companion ("error in recv : 11"); a Wi-Fi OTA upload
// at -76 dBm needed the same. But httpd has one task: a peer that announces a frame and then
// sends nothing holds every other socket for the whole timeout. So a socket starts on the short
// one and gets the long one only once it has signed in (hello, or the OTA token).
#define RECV_WAIT_S    12
#define PREAUTH_WAIT_S 5

static void sock_recv_timeout(int fd, int s)
{
    struct timeval tv = {.tv_sec = s};
    if (fd >= 0) setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
}

static esp_err_t on_open(httpd_handle_t hd, int fd)
{
    (void)hd;
    sock_recv_timeout(fd, PREAUTH_WAIT_S);  // after httpd set cfg.recv_wait_timeout at accept
    return ESP_OK;
}

void hub_server_trust_socket(int fd) { sock_recv_timeout(fd, RECV_WAIT_S); }

void hub_server_start(void)
{
    if (hub_server_token_is_default()) {
        ESP_LOGW(TAG, "no companion can sign in yet: pair a computer (Settings > Computer) "
                      "(firmware updates over Wi-Fi are refused until then)");
    }
    httpd_config_t cfg = HTTPD_DEFAULT_CONFIG();
    cfg.stack_size = 8192;
    cfg.open_fn = on_open;
    cfg.close_fn = on_close;
    cfg.lru_purge_enable = true;
    cfg.max_open_sockets = 6;  // the companion, plus a phone browser on the shopping page
    cfg.recv_wait_timeout = RECV_WAIT_S;  // on_open shortens it until the socket signs in
    cfg.send_wait_timeout = RECV_WAIT_S;
    if (httpd_start(&s_server, &cfg) != ESP_OK) {
        ESP_LOGE(TAG, "http server failed to start");
        return;
    }
    static const httpd_uri_t ws = {
        .uri = "/ws", .method = HTTP_GET, .handler = ws_handler, .is_websocket = true,
        .ws_pre_handshake_cb = ws_origin_check,
    };
    httpd_register_uri_handler(s_server, &ws);
#ifdef CONFIG_BUREAU_SHOPPING
    shopping_web_register(s_server);  // the page at / and its API
#endif
    ota_register(s_server);           // POST /update
    static const esp_timer_create_args_t diag_args = {.callback = diag_timer_cb, .name = "hub_diag"};
    esp_timer_handle_t diag_timer;
    if (esp_timer_create(&diag_args, &diag_timer) == ESP_OK) esp_timer_start_periodic(diag_timer, DIAG_POLL_US);
    s_running = true;
    ESP_LOGI(TAG, "listening on :80");
}
#endif  // HUB_HOST_TEST
