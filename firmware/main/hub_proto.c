// Bureau protocol v1: parsing and validation. See PROTOCOL.md at the repo root and
// hub_proto.h.
//
// No ESP-IDF dependencies: this file is also built on the host by firmware/tests. Who is
// signed in and what each frame does is hub_session.c; the sockets are hub_server.c.
#include "hub_proto.h"

#include <ctype.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"

// ---- pure helpers ---------------------------------------------------------------

void hub_memzero(void *p, size_t n)
{
    volatile unsigned char *bytes = p;
    while (n--) *bytes++ = 0;
}

bool hub_token_is_default(const char *token)
{
    return token[0] == 0 || strcmp(token, "change-me") == 0;
}

bool hub_token_equal(const char *got, const char *want)
{
    // Once a terminator is read, keep reading that byte so short strings
    // need no padding. Fixed-format credentials fit within 80 bytes; a longer
    // configured secret (menuconfig token) extends the bound to its own length.
    const volatile unsigned char *a = (const unsigned char *)(got ? got : "");
    const volatile unsigned char *b = (const unsigned char *)(want ? want : "");
    unsigned diff = (got == NULL) | (want == NULL);
    unsigned used = 0;
    size_t bound = 80;
    if (want) {
        size_t want_len = strlen(want);
        if (want_len > bound) bound = want_len;
    }
    for (size_t i = 0; i < bound; i++) {
        unsigned x = *a, y = *b;
        diff |= x ^ y;
        used |= y;
        a += x != 0;
        b += y != 0;
    }
    diff |= *a | *b;
    return (diff == 0) & (used != 0);
}

// ---- the pause after a wrong token ----------------------------------------------------
// See hub_auth_t in hub_proto.h. A slot is in use only while its peer is paused.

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

size_t hub_utf8_line(char *dst, size_t cap, const char *src)
{
    size_t n = hub_utf8_copy(dst, cap, src);
    for (size_t i = 0; i < n; i++) {
        if (dst[i] == '\n') dst[i] = ' ';
    }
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
            if (--depth < 0) return false;  // a close with nothing open: `]][[` must not pass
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

// Host header value with the listener's default port removed.
static size_t host_len(const char *s, bool tls)
{
    size_t n = strlen(s);
    const char *port = tls ? ":443" : ":80";
    size_t port_len = strlen(port);
    if (n > port_len && strcmp(s + n - port_len, port) == 0) n -= port_len;
    return n;
}

bool hub_same_origin(const char *origin, const char *host, bool tls)
{
    if (!origin || !origin[0]) return true;  // not from a browser page
    if (!host || !host[0]) return false;
    const char *scheme = tls ? "https://" : "http://";
    size_t scheme_len = strlen(scheme);
    if (strncmp(origin, scheme, scheme_len) != 0) return false;
    origin += scheme_len;
    size_t a = host_len(origin, tls), b = host_len(host, tls);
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

const char *hub_json_str(const cJSON *obj, const char *key) { return str_of(obj, key); }

int hub_json_int(const cJSON *obj, const char *key, int fallback, int lo, int hi)
{
    return int_or(obj, key, fallback, lo, hi);
}

// Copies the id of something the board names back in `action` (a shortcut, a light). False,
// with dst left empty, unless the copy is the id byte for byte: one that is too long, isn't
// UTF-8, is empty or has control characters would be cut or altered, and every tap on it would then
// name something the companion has never heard of.
static bool id_copy(char *dst, size_t cap, const char *id)
{
    if (id && id[0] && strlen(id) < cap) {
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
        {"countdowns", CAP_COUNTDOWNS}, {"uptime", CAP_UPTIME}, {"media.lyrics", CAP_LYRICS},
        {"display", CAP_DISPLAY}, {"internet", CAP_INTERNET},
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
        .ram_used_mb = int_or(ram, "used_mb", -1, 0, BIG),
        .ram_total_mb = int_or(ram, "total_mb", 0, 0, BIG),
        .gpu_load = num_or(gpu, "load", -1, -1, 100),
        .gpu_temp = num_or(gpu, "temp", -1, -1, 1000),
        .vram_used_mb = int_or(gpu, "vram_used_mb", -1, 0, BIG),
        .vram_total_mb = int_or(gpu, "vram_total_mb", 0, 0, BIG),
        .net_down_kbps = num_or(net, "down_kbps", -1, 0, 1e9f),   // null or missing: unknown (-1)
        .net_up_kbps = num_or(net, "up_kbps", -1, 0, 1e9f),
        .disk_used_gb = num_or(disk, "used_gb", -1, 0, 1e9f),
        .disk_total_gb = num_or(disk, "total_gb", 0, 0, 1e9f),
    };
    if (s->ram_total_mb > 0 && s->ram_used_mb >= 0) {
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
    const cJSON *shuffle = cJSON_GetObjectItemCaseSensitive(data, "shuffle");
    m->shuffle = cJSON_IsBool(shuffle) ? cJSON_IsTrue(shuffle) : -1;
    const char *repeat = str_of(data, "repeat");
    m->repeat = !repeat                       ? -1
                : strcmp(repeat, "off") == 0 ? UI_REPEAT_OFF
                : strcmp(repeat, "all") == 0 ? UI_REPEAT_ALL
                : strcmp(repeat, "one") == 0 ? UI_REPEAT_ONE
                                             : -1;
}

void hub_parse_lyrics(const cJSON *data, ui_lyrics_t *l, char *line, char *next)
{
    const char *a = str_of(data, "line"), *b = str_of(data, "next");
    hub_utf8_copy(line, HUB_LYRIC_TEXT_LEN, a ? a : "");
    hub_utf8_copy(next, HUB_LYRIC_TEXT_LEN, b ? b : "");
    *l = (ui_lyrics_t){.line = line, .next = next};
}

void hub_parse_transit(const cJSON *data, ui_transit_t *t)
{
    memset(t, 0, sizeof(*t));
    t->age_s = int_or(data, "age_s", 0, 0, BIG);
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

static int ci_state(const char *st)
{
    if (!st) return UI_CI_UNKNOWN;
    return strcmp(st, "success") == 0   ? UI_CI_SUCCESS
           : strcmp(st, "failure") == 0 ? UI_CI_FAILURE
           : strcmp(st, "running") == 0 ? UI_CI_RUNNING
                                        : UI_CI_UNKNOWN;
}

// An id the board names back (a repository's, a pull request's): 1 to cap-1 ASCII letters,
// digits, '-' and '_' (and ':' when `colon`), else it is not usable and its entry is dropped.
static bool gh_id_copy(char *dst, size_t cap, const char *id, bool colon)
{
    size_t n = id ? strlen(id) : 0;
    if (n == 0 || n >= cap) return false;
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)id[i];
        if (!isalnum(c) && c != '-' && c != '_' && !(colon && c == ':')) return false;
    }
    memcpy(dst, id, n + 1);
    return true;
}

static void parse_gh_pr(const cJSON *item, ui_gh_pr_t *p)
{
    const char *title = str_of(item, "title"), *rev = str_of(item, "review");
    if (title) hub_utf8_copy(p->title, sizeof(p->title), title);
    p->number = int_or(item, "number", -1, 0, BIG);
    p->ci = ci_state(str_of(item, "ci"));
    p->review = !rev ? UI_REV_NONE
                : strcmp(rev, "approved") == 0 ? UI_REV_APPROVED
                : strcmp(rev, "changes") == 0  ? UI_REV_CHANGES
                : strcmp(rev, "review") == 0   ? UI_REV_REVIEW
                : strcmp(rev, "draft") == 0    ? UI_REV_DRAFT
                                               : UI_REV_NONE;
    p->age_s = int_or(item, "age_s", -1, 0, BIG);
}

static bool parse_gh_repo(const cJSON *item, ui_gh_repo_t *r)
{
    memset(r, 0, sizeof(*r));
    const char *name = str_of(item, "name");
    if (!cJSON_IsObject(item) || !name || !gh_id_copy(r->id, sizeof(r->id), str_of(item, "id"), false)) return false;
    hub_utf8_copy(r->name, sizeof(r->name), name);
    const cJSON *ci = cJSON_GetObjectItemCaseSensitive(item, "ci");
    r->ci_main = ci_state(str_of(ci, "main"));
    r->ci_branch = ci_state(str_of(ci, "branch"));
    const char *bn = str_of(ci, "branch_name");
    if (bn) hub_utf8_copy(r->branch_name, sizeof(r->branch_name), bn);
    r->ci_age_s = int_or(ci, "age_s", -1, 0, BIG);
    r->prs_need_you = int_or(item, "prs_need_you", -1, 0, BIG);
    r->issues_for_you = int_or(item, "issues_for_you", -1, 0, BIG);
    const cJSON *pr;
    cJSON_ArrayForEach(pr, cJSON_GetObjectItemCaseSensitive(item, "prs")) {
        if (r->n_prs >= UI_GH_PRS) break;
        ui_gh_pr_t *p = &r->prs[r->n_prs];
        memset(p, 0, sizeof(*p));
        // A pull request without a usable id could not be opened: not listed.
        if (!cJSON_IsObject(pr) || !gh_id_copy(p->id, sizeof(p->id), str_of(pr, "id"), true)) continue;
        parse_gh_pr(pr, p);
        r->n_prs++;
    }
    const cJSON *lb = cJSON_GetObjectItemCaseSensitive(item, "labels");
    r->triage = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(lb, "triage"));
    r->open = int_or(lb, "open", -1, 0, BIG);
    r->assigned = int_or(lb, "assigned", -1, 0, BIG);
    r->needs_triage = int_or(lb, "needs_triage", -1, 0, BIG);
    r->ready_for_agent = int_or(lb, "ready_for_agent", -1, 0, BIG);
    r->ready_for_human = int_or(lb, "ready_for_human", -1, 0, BIG);
    r->needs_info = int_or(lb, "needs_info", -1, 0, BIG);
    const char *rel = str_of(item, "release");
    if (rel) hub_utf8_copy(r->release, sizeof(r->release), rel);
    r->last_commit_age_s = int_or(item, "last_commit_age_s", -1, 0, BIG);
    const cJSON *fw = cJSON_GetObjectItemCaseSensitive(item, "firmware");
    const char *latest = str_of(fw, "latest"), *board = str_of(fw, "board");
    if (latest && latest[0]) {
        r->has_firmware = true;
        hub_utf8_copy(r->fw_latest, sizeof(r->fw_latest), latest);
        if (board) hub_utf8_copy(r->fw_board, sizeof(r->fw_board), board);
    }
    return true;
}

void hub_parse_github(const cJSON *data, ui_github_t *g)
{
    memset(g, 0, sizeof(*g));
    g->actions_used = g->actions_included = -1;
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
        g->ci[g->n_ci].status = ci_state(st);
        g->n_ci++;
    }
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "repos")) {
        if (g->n_repos >= UI_GH_TILES) break;
        if (parse_gh_repo(item, &g->repos[g->n_repos])) g->n_repos++;
    }
    const cJSON *gm = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(data, "minutes"), "github");
    g->actions_used = int_or(gm, "used", -1, 0, BIG);
    g->actions_included = int_or(gm, "included", -1, 0, BIG);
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

// `group`: { count, on, missing }. Anything but an object with a numeric count (and numeric
// on / missing when present) is not a group. count is clamped to 1-8, on and missing to 0..count,
// and on + missing <= count (missing wins: a member that doesn't answer isn't on).
static void parse_group(ui_light_t *l, const cJSON *g)
{
    l->group_count = l->group_on = l->group_missing = 0;
    if (!cJSON_IsObject(g)) return;
    const cJSON *c = cJSON_GetObjectItemCaseSensitive(g, "count");
    const cJSON *on = cJSON_GetObjectItemCaseSensitive(g, "on");
    const cJSON *miss = cJSON_GetObjectItemCaseSensitive(g, "missing");
    if (!cJSON_IsNumber(c) || !isfinite(c->valuedouble) || (on && !cJSON_IsNumber(on)) || (miss && !cJSON_IsNumber(miss))) return;
    int count = int_or(g, "count", 1, 1, UI_GROUP_MAX);
    int m = int_or(g, "missing", 0, 0, count);
    int n_on = int_or(g, "on", 0, 0, count);
    if (n_on + m > count) n_on = count - m;
    l->group_count = (uint8_t)count;
    l->group_on = (uint8_t)n_on;
    l->group_missing = (uint8_t)m;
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
        parse_group(l, cJSON_GetObjectItemCaseSensitive(item, "group"));
        const char *via = str_of(item, "via");  // only changes what the board suggests checking
        l->bluetooth = !l->group_count && via && strcmp(via, "bluetooth") == 0;
        // A colour or a white, never both: a colour wins (a light shows one or the other).
        uint32_t rgb;
        if (hub_parse_accent(cJSON_GetObjectItemCaseSensitive(item, "color"), &rgb)) {
            l->color = (int32_t)rgb;
        } else {
            l->kelvin = int_or(item, "kelvin", -1, 2000, 9000);
        }
        const cJSON *sc, *scenes = l->group_count ? NULL : cJSON_GetObjectItemCaseSensitive(item, "scenes");  // none on a group
        cJSON_ArrayForEach(sc, scenes) {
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

int hub_parse_light_entries(const cJSON *data, ui_light_entry_t *entries)
{
    memset(entries, 0, sizeof(ui_light_entry_t) * UI_MAX_LIGHT_ENTRIES);
    const cJSON *all = cJSON_GetObjectItemCaseSensitive(data, "all");
    if (!cJSON_IsArray(all)) return -1;
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, all) {
        if (n >= UI_MAX_LIGHT_ENTRIES) break;
        const char *id = str_of(item, "id"), *name = str_of(item, "name");
        ui_light_entry_t *e = &entries[n];
        if (!id_copy(e->id, sizeof(e->id), id)) continue;
        n++;
        hub_utf8_copy(e->name, sizeof(e->name), name ? name : id);
        e->hidden = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "hidden"));
        e->group = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "group"));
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
        e->days = int_or(item, "days", -1, -100000, 100000);   // missing: unknown (-1)
        // "2026-12-15": the month and day are shown; the year lets the board count the days itself.
        if (date && strlen(date) >= 10 && date[4] == '-' && date[7] == '-') {
            int month = two_digits(date + 5), day = two_digits(date + 8);
            if (month >= 1 && month <= 12 && day >= 1 && day <= 31) {
                int hi = two_digits(date), lo = two_digits(date + 2);
                e->year = hi >= 20 && lo >= 0 ? hi * 100 + lo : 0;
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
        const char *shows = str_of(item, "shows");
        items[n].shows_mic = shows && strcmp(shows, "mic") == 0;
        n++;
    }
    return n;
}

int hub_parse_mic(const cJSON *data)
{
    const cJSON *muted = cJSON_GetObjectItemCaseSensitive(data, "muted");
    return !cJSON_IsBool(muted) ? UI_MIC_UNKNOWN : cJSON_IsTrue(muted) ? UI_MIC_MUTED : UI_MIC_LIVE;
}

bool hub_parse_display(const cJSON *data, bool *on)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(data, "on");
    *on = cJSON_IsTrue(v);
    return cJSON_IsBool(v);
}

void hub_parse_internet(const cJSON *data, ui_internet_t *n)
{
    memset(n, 0, sizeof(*n));
    const cJSON *online = cJSON_GetObjectItemCaseSensitive(data, "online");
    n->online = cJSON_IsBool(online) ? cJSON_IsTrue(online) : -1;
    float latency = num_or(data, "latency_ms", -1, 0, 60000);
    n->latency_ms = latency < 0 ? -1 : (int)(latency + 0.5f);
    n->jitter_ms = num_or(data, "jitter_ms", -1, 0, 60000);
    n->loss_pct = num_or(data, "loss_pct", -1, 0, 100);
    n->since_s = int_or(data, "since_s", -1, 0, BIG);
    const cJSON *hist = cJSON_GetObjectItemCaseSensitive(data, "hist"), *item;
    if (cJSON_IsArray(hist)) {
        cJSON_ArrayForEach(item, hist) {
            if (n->n_hist >= UI_NET_SAMPLES) break;
            n->hist[n->n_hist++] = (int16_t)clamp_num(item, -1, 0, 30000);  // null: no answer
        }
    }
    const cJSON *drop = cJSON_GetObjectItemCaseSensitive(data, "last_drop");
    n->drop_ago_s = int_or(drop, "ago_s", -1, 0, BIG);
    n->drop_for_s = int_or(drop, "for_s", -1, 0, BIG);
    n->has_drop = n->drop_ago_s >= 0;
    n->today_mb = num_or(data, "today_mb", -1, 0, 1e12f);
    n->month_mb = num_or(data, "month_mb", -1, 0, 1e12f);
    const cJSON *speed = cJSON_GetObjectItemCaseSensitive(data, "speed");
    n->down_mbps = num_or(speed, "down_mbps", -1, 0, 1e6f);
    n->up_mbps = num_or(speed, "up_mbps", -1, 0, 1e6f);
    n->ping_ms = num_or(speed, "ping_ms", -1, 0, 60000);
    n->speed_age_s = int_or(speed, "age_s", -1, 0, BIG);
    n->has_speed = n->down_mbps >= 0 || n->up_mbps >= 0;
    const char *test = str_of(data, "test");
    n->test = !test                           ? UI_NET_TEST_NONE
              : strcmp(test, "running") == 0 ? UI_NET_TEST_RUNNING
              : strcmp(test, "failed") == 0  ? UI_NET_TEST_FAILED
                                             : UI_NET_TEST_NONE;
}

// One usage window: {"pct": 42, "resets_in_s": 7200}. Without a usable pct it stays unknown.
static void claude_window(const cJSON *w, ui_claude_window_t *out)
{
    const cJSON *pct = cJSON_GetObjectItemCaseSensitive(w, "pct");
    out->known = cJSON_IsObject(w) && cJSON_IsNumber(pct) && isfinite(pct->valuedouble);
    out->pct = out->known ? (int)(clamp_num(pct, 0, 0, 100) + 0.5) : 0;
    out->resets_in_s = out->known ? int_or(w, "resets_in_s", -1, 0, BIG) : -1;
    // The pace forecast (optional): seconds to 100 %, or "it lasts"; both at once: the first wins.
    const cJSON *eta = cJSON_GetObjectItemCaseSensitive(w, "eta_s");  // a negative one is junk, not "now"
    bool has_eta = out->known && cJSON_IsNumber(eta) && isfinite(eta->valuedouble) && eta->valuedouble >= 0;
    out->eta_s = has_eta ? int_or(w, "eta_s", -1, 0, BIG) : -1;
    out->lasts = out->known && out->eta_s < 0 && cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(w, "lasts"));
}

// `tokens`: exactly 7 day totals, or nothing at all. 64-bit: a heavy day passes 2^31.
#define TOKENS_MAX 10000000000000.0
static int64_t token_count(const cJSON *v, bool *ok)
{
    if (!cJSON_IsNumber(v) || !isfinite(v->valuedouble)) {
        *ok = false;
        return 0;
    }
    double d = v->valuedouble;
    return (int64_t)(d < 0 ? 0 : d > TOKENS_MAX ? TOKENS_MAX : d);
}

static void claude_tokens(const cJSON *tokens, ui_claude_t *c)
{
    const cJSON *days = cJSON_GetObjectItemCaseSensitive(tokens, "days");
    if (!cJSON_IsArray(days) || cJSON_GetArraySize(days) != UI_CLAUDE_DAYS) return;
    bool ok = true;
    int64_t d[UI_CLAUDE_DAYS];
    for (int i = 0; i < UI_CLAUDE_DAYS; i++) d[i] = token_count(cJSON_GetArrayItem(days, i), &ok);
    if (!ok) return;
    memcpy(c->token_days, d, sizeof(d));
    c->tokens_known = true;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(tokens, "models")) {
        if (c->n_models >= UI_CLAUDE_MODELS) break;
        const char *name = str_of(item, "name");
        bool good = true;
        int64_t n = token_count(cJSON_GetObjectItemCaseSensitive(item, "tokens"), &good);
        if (!name || !name[0] || !good) continue;
        ui_claude_model_t *m = &c->models[c->n_models++];
        hub_utf8_copy(m->name, sizeof(m->name), name);
        m->tokens = n;
    }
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
    claude_tokens(cJSON_GetObjectItemCaseSensitive(data, "tokens"), c);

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
        // The board names this id back in `show:<id>`: only one that survives the copy
        // byte for byte is kept (as a light's); otherwise the row stays, without Show.
        bool id_ok = id_copy(s->id, sizeof(s->id), id);
        if (project) hub_utf8_copy(s->project, sizeof(s->project), project);
        if (detail) hub_utf8_copy(s->detail, sizeof(s->detail), detail);
        if (agent) hub_utf8_copy(s->agent, sizeof(s->agent), agent);
        s->age_s = int_or(item, "age_s", -1, 0, BIG);
        s->can_show = id_ok && cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "can_show"));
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
    else if (strcmp(kind, "agent") == 0) r->kind = UI_ACT_AGENT;
    else if (strcmp(kind, "github") == 0) r->kind = UI_ACT_GITHUB;
    else if (strcmp(kind, "internet") == 0) r->kind = UI_ACT_INTERNET;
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

static hub_gate_t gate_result(int status, const char *why)
{
    return (hub_gate_t){status, why};
}

hub_gate_t hub_route_gate(const hub_gate_in_t *in, hub_token_check_fn token_ok, void *ctx)
{
    bool has_origin = in->origin && in->origin[0];
    if (!in->tls && !in->plain_ok) return gate_result(403, "this needs a secure connection (https)");
    if (!in->enabled) return gate_result(403, "switched off (Settings > Computer)");
    switch (in->kind) {
    case HUB_ROUTE_WS:
        // The companion sends no Origin; a browser page always does. Host is only looked at for a page.
        if (has_origin && (!in->host_ok || !hub_same_origin(in->origin, in->host, in->tls))) {
            return gate_result(403, "cross-site WebSocket");
        }
        return gate_result(0, "");
    case HUB_ROUTE_PAGE:
        if (!in->host_ok) return gate_result(421, "unknown host name; use the board's own name or address");
        return gate_result(0, "");
    case HUB_ROUTE_PAGE_POST:
        if (!in->host_ok) return gate_result(421, "unknown host name; use the board's own name or address");
        if (!hub_same_origin(in->origin, in->host, in->tls)) return gate_result(403, "cross-site request");
        return gate_result(0, "");
    case HUB_ROUTE_DEBUG:
        if (!in->host_ok || !hub_same_origin(in->origin, in->host, in->tls)) return gate_result(403, "not from a web page");
        break;
    case HUB_ROUTE_UPDATE:
        // No web page ever needs this and browsers always send Origin with a POST: refuse them
        // all, so a page re-pointing its domain at the board can't even try tokens here. The Host
        // is not looked at: a computer reaches the board by whatever name or address it has.
        if (has_origin || in->sec_fetch) return gate_result(403, "browser requests are not allowed on /update");
        break;
    }
    if (!in->paired) return gate_result(403, "pair a computer first (bureau pair)");
    if (!token_ok || !token_ok(ctx)) return gate_result(401, "bad token");
    return gate_result(0, "");
}

bool hub_rate_take(hub_rate_t *r, int64_t now_us, int burst, int64_t period_us)
{
    int64_t refill = (now_us - r->last_us) / period_us;
    if (refill > 0) {
        r->tokens = refill >= burst - r->tokens ? burst : r->tokens + (int)refill;
        r->last_us = now_us;
    }
    if (r->tokens <= 0) return false;
    r->tokens--;
    return true;
}

static void put16(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static void put32(uint8_t *p, uint32_t v)
{
    put16(p, v & 0xFFFF);
    put16(p + 2, v >> 16);
}

size_t hub_bmp_header(uint8_t *out, size_t cap, int w, int h)
{
    if (!out || cap < HUB_BMP_HEADER || w < 2 || w > 4096 || h < 2 || h > 4096 || (w & 1)) return 0;
    uint32_t pixels = (uint32_t)w * (uint32_t)h * 2;
    memset(out, 0, HUB_BMP_HEADER);
    out[0] = 'B';
    out[1] = 'M';
    put32(out + 2, HUB_BMP_HEADER + pixels);  // file size
    put32(out + 10, HUB_BMP_HEADER);          // where the pixels start
    put32(out + 14, 40);                      // BITMAPINFOHEADER
    put32(out + 18, (uint32_t)w);
    put32(out + 22, (uint32_t)-h);            // negative: top-down, as the frame buffer is laid out
    put16(out + 26, 1);                       // planes
    put16(out + 28, 16);                      // bits per pixel
    put32(out + 30, 3);                       // BI_BITFIELDS
    put32(out + 34, pixels);
    put32(out + 54, 0xF800);                  // red, green, blue masks: RGB565
    put32(out + 58, 0x07E0);
    put32(out + 62, 0x001F);
    return HUB_BMP_HEADER;
}

void hub_perf_fill(cJSON *root, const hub_diag_t *d, const perf_snapshot_t *p, int lvgl_stack_free)
{
    hub_diag_fill(root, d);
    cJSON *f = cJSON_AddObjectToObject(root, "frames");
    cJSON_AddNumberToObject(f, "window_s", p->window_s);
    cJSON_AddNumberToObject(f, "count", p->frames);
    cJSON_AddNumberToObject(f, "fps", (double)(int)(p->fps * 10.0f + 0.5f) / 10.0);
    cJSON_AddNumberToObject(f, "refresh_avg_us", p->refr_us_avg);
    cJSON_AddNumberToObject(f, "refresh_max_us", p->refr_us_max);
    cJSON_AddNumberToObject(f, "flushes", p->flushes);
    cJSON_AddNumberToObject(f, "flush_avg_us", p->flush_us_avg);
    cJSON_AddNumberToObject(f, "flush_max_us", p->flush_us_max);
    cJSON_AddNumberToObject(f, "flush_kb", p->flush_kb);
    cJSON_AddNumberToObject(f, "handler_max_us_since_boot", p->handler_us_max);
    cJSON_AddNumberToObject(f, "total_since_boot", p->frames_total);
    cJSON *t = cJSON_AddObjectToObject(root, "touch");
    cJSON_AddNumberToObject(t, "count", p->touches);
    if (p->last_x >= 0) {
        cJSON_AddNumberToObject(t, "last_x", p->last_x);
        cJSON_AddNumberToObject(t, "last_y", p->last_y);
        cJSON_AddNumberToObject(t, "last_age_s", p->last_touch_age_s);
    }
    if (lvgl_stack_free >= 0) cJSON_AddNumberToObject(root, "lvgl_stack_free", lvgl_stack_free);
}
