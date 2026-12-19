// Tests for the protocol parsing and validation in main/hub_proto.c, built
// on the host with HUB_HOST_TEST (no ESP-IDF). Run by build.sh.
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_proto.h"
#include "hub_routes.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static cJSON *parse(const char *s)
{
    cJSON *j = cJSON_Parse(s);
    CHECK(j != NULL);
    return j;
}

static void test_token(void)
{
    CHECK(hub_token_equal("secret", "secret"));
    CHECK(!hub_token_equal("secreT", "secret"));
    CHECK(!hub_token_equal("secre", "secret"));
    CHECK(!hub_token_equal("secret1", "secret"));
    CHECK(hub_token_is_default("") && hub_token_is_default("change-me") && !hub_token_is_default("change-me2"));
    CHECK(!hub_token_equal("", "secret"));
    CHECK(!hub_token_equal("", ""));      // an empty token never signs anyone in
    CHECK(!hub_token_equal("x", ""));
    CHECK(!hub_token_equal(NULL, "secret"));
    CHECK(!hub_token_equal("secret", NULL));
}

// A hello with no usable token is a wrong guess like any other: it used to be answered
// `bad_token` without starting the pause, and even during one.
static void test_hello_token(void)
{
    cJSON *j = parse("{\"token\":\"s3cret\",\"companion\":{\"os\":\"linux\"}}");
    CHECK(!strcmp(hub_hello_token(j), "s3cret"));
    cJSON_Delete(j);
    CHECK(hub_hello_token(NULL)[0] == 0);

    const char *none[] = {"{}", "{\"token\":null}", "{\"token\":5}", "{\"token\":true}", "{\"token\":[\"s3cret\"]}",
                          "{\"token\":{\"token\":\"s3cret\"}}", "{\"Token\":\"s3cret\"}", "[\"s3cret\"]", "\"s3cret\""};
    hub_auth_t a;
    memset(&a, 0, sizeof(a));
    uint32_t t = 1000;
    for (size_t i = 0; i < sizeof(none) / sizeof(none[0]); i++, t += 2 * HUB_AUTH_PAUSE_MS) {
        j = parse(none[i]);
        const char *token = hub_hello_token(j);
        CHECK(token && token[0] == 0);
        // "" matches no token, not even an empty one...
        CHECK(!hub_token_equal(token, "s3cret") && !hub_token_equal(token, ""));
        // ...so the hello takes the path of a wrong token: refused, and its sender paused.
        CHECK(hub_auth_attempt(&a, 7, t, hub_token_equal(token, "s3cret")) == HUB_TOKEN_BAD);
        CHECK(hub_auth_attempt(&a, 7, t + 1, hub_token_equal(token, "s3cret")) == HUB_TOKEN_PAUSED);
        CHECK(hub_auth_attempt(&a, 7, t + 2, true) == HUB_TOKEN_PAUSED);
        cJSON_Delete(j);
    }
}

static void test_utf8(void)
{
    char b[8];
    CHECK(hub_utf8_copy(b, sizeof(b), "abc") == 3 && !strcmp(b, "abc"));
    CHECK(hub_utf8_copy(b, sizeof(b), NULL) == 0 && !strcmp(b, ""));
    CHECK(hub_utf8_line(b, sizeof(b), "a\nb") == 3 && !strcmp(b, "a b"));  // one line, for a name
    CHECK(hub_utf8_line(b, sizeof(b), NULL) == 0 && !strcmp(b, ""));
    // 7 bytes fit; "é" is 2 bytes, so 3 of them (6 bytes) fit, the 4th doesn't.
    CHECK(hub_utf8_copy(b, sizeof(b), "éééé") == 6 && !strcmp(b, "ééé"));
    CHECK(hub_utf8_copy(b, sizeof(b), "abcde€") == 5 && !strcmp(b, "abcde"));  // € is 3 bytes
    CHECK(hub_utf8_copy(b, sizeof(b), "1234567890") == 7);
    CHECK(hub_utf8_copy(b, 1, "abc") == 0 && b[0] == 0);
    CHECK(hub_utf8_copy(b, 0, "abc") == 0);
    // Invalid: lone continuation, overlong, surrogate, beyond U+10FFFF, truncated sequence.
    CHECK(hub_utf8_copy(b, sizeof(b), "a\x80z") == 3 && !strcmp(b, "a?z"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xC0\xAF"), b), "??"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xE0\x80\xAF"), b), "???"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xED\xA0\x80"), b), "???"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xF4\x90\x80\x80"), b), "????"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xE2\x82"), b), "??"));
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "\xF0\x9F\x8E\xB5"), b), "\xF0\x9F\x8E\xB5"));  // 4-byte emoji ok
    // Control characters become spaces, newlines stay.
    CHECK(!strcmp((hub_utf8_copy(b, sizeof(b), "a\tb\nc\x7f"), b), "a b\nc "));
}

// Deepest nesting of arrays and objects in a parsed tree: 0 for a number or a string, 1 for [].
// Measured on what cJSON built, so it owes nothing to hub_json_depth_ok().
static int json_depth(const cJSON *j)
{
    int deepest = 0;
    for (const cJSON *c = j ? j->child : NULL; c; c = c->next) {
        int d = json_depth(c);
        if (d > deepest) deepest = d;
    }
    return cJSON_IsArray(j) || cJSON_IsObject(j) ? deepest + 1 : 0;
}

static void test_depth(void)
{
    char deep[2100];
    memset(deep, '[', 1000);
    memset(deep + 1000, ']', 1000);
    deep[2000] = 0;
    CHECK(!hub_json_depth_ok(deep, strlen(deep), HUB_JSON_MAX_DEPTH));
    CHECK(hub_json_depth_ok("{\"a\":[1,{\"b\":2}]}", 17, HUB_JSON_MAX_DEPTH));
    char ok16[40], bad17[40];
    memset(ok16, '[', 16); memset(ok16 + 16, ']', 16); ok16[32] = 0;
    memset(bad17, '[', 17); memset(bad17 + 17, ']', 17); bad17[34] = 0;
    CHECK(hub_json_depth_ok(ok16, strlen(ok16), 16));
    CHECK(!hub_json_depth_ok(bad17, strlen(bad17), 16));
    // Brackets inside strings, escaped quotes included, don't count.
    const char *s = "{\"t\":\"[[[[[[[[[[[[[[[[[[[[\\\"[[[[[[[[[[[\"}";
    CHECK(hub_json_depth_ok(s, strlen(s), 2));
    // The length limit is honoured.
    CHECK(hub_json_depth_ok(deep, 16, 16));
    // A close with nothing open never lets the count go below 0: `]]]][[[[...` was as deep
    // as its opens minus four, so 20 levels passed a limit of 16.
    char under[64];
    memset(under, ']', 4); memset(under + 4, '[', 20); memset(under + 24, ']', 20); under[44] = 0;
    CHECK(!hub_json_depth_ok(under, strlen(under), 16));
    CHECK(!hub_json_depth_ok("]", 1, 16) && !hub_json_depth_ok("{}}", 3, 16) && !hub_json_depth_ok("[]][", 4, 16));
    CHECK(hub_json_depth_ok("[][]{}", 6, 1));

    // A 0 byte ends nothing: cJSON is given the frame's length, takes the 0 for white space
    // and parses on. "[", 0, then 900 more levels fits in a frame sent before signing in.
    static char frame[2048];
    size_t n = 0;
    frame[n++] = '[';
    frame[n++] = 0;
    memset(frame + n, '[', 900);
    n += 900;
    memset(frame + n, ']', 900);
    n += 900;
    frame[n++] = ']';
    cJSON *j = cJSON_ParseWithLength(frame, n);
    CHECK(j && json_depth(j) == 901);  // what cJSON makes of it, one call deeper per level
    cJSON_Delete(j);
    CHECK(!hub_json_depth_ok(frame, n, HUB_JSON_MAX_DEPTH));
    CHECK(!hub_json_depth_ok(frame, n - 901, HUB_JSON_MAX_DEPTH));  // never closed: as deep on the way in
    // A 0 as the first byte, between tokens, and inside a string: what follows still counts.
    static const char first[] = "\0[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]";                        // 17
    static const char between[] = "{\"a\":1,\0\"b\":[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]}";        // 1 + 16
    static const char in_string[] = "{\"a\":\"x\0y\",\"b\":[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]}";  // 1 + 16
    const struct { const char *text; size_t len; } hidden[] = {
        {first, sizeof(first) - 1}, {between, sizeof(between) - 1}, {in_string, sizeof(in_string) - 1}};
    for (size_t i = 0; i < sizeof(hidden) / sizeof(hidden[0]); i++) {
        j = cJSON_ParseWithLength(hidden[i].text, hidden[i].len);
        CHECK(j && json_depth(j) == 17);
        cJSON_Delete(j);
        CHECK(!hub_json_depth_ok(hidden[i].text, hidden[i].len, HUB_JSON_MAX_DEPTH));
        CHECK(hub_json_depth_ok(hidden[i].text, hidden[i].len, 17));
    }
    // Nor does a 0 inside a string end the string: these brackets are text.
    static const char text[] = "{\"a\":\"[[[[\0[[[[[[[[[[[[[[[[[[[[\",\"b\":[1]}";
    j = cJSON_ParseWithLength(text, sizeof(text) - 1);
    CHECK(j && json_depth(j) == 2);
    cJSON_Delete(j);
    CHECK(hub_json_depth_ok(text, sizeof(text) - 1, 2));
    CHECK(!hub_json_depth_ok(text, sizeof(text) - 1, 1));
}

// A 0 byte and other bytes cJSON skips as white space (anything up to 32).
static size_t fuzz_pad(char *out, size_t n)
{
    static const char pad[] = {0, 0, ' ', '\n', '\t', 1};
    for (int k = rand() % 3; k > 0; k--) out[n++] = pad[rand() % (int)sizeof(pad)];
    return n;
}

// A string of brackets, 0 bytes and escaped quotes: none of it is structure.
static size_t fuzz_string(char *out, size_t n)
{
    static const char *const bit[] = {"[", "]", "{", "}", "\\\"", "\\\\", "a", ",", ":", ""};
    out[n++] = '"';
    for (int k = rand() % 8; k > 0; k--) {
        int b = rand() % (int)(sizeof(bit) / sizeof(bit[0]));
        if (bit[b][0]) n += (size_t)sprintf(out + n, "%s", bit[b]);
        else out[n++] = 0;
    }
    out[n++] = '"';
    return n;
}

// Documents built to a known depth, dressed as a hostile peer would to hide it: the check
// must agree with how they were built, exactly. Cut short too (cJSON goes as deep as the
// text opens before it gives up): refused if and only if the cut keeps the bracket that
// goes past the limit.
static void depth_fuzz(void)
{
    static char text[8192];
    const int max = HUB_JSON_MAX_DEPTH;
    int accepted = 0, refused = 0;
    for (int iter = 0; iter < 20000; iter++) {
        int depth = 1 + rand() % (2 * max + 8);
        char closer[2 * HUB_JSON_MAX_DEPTH + 8];
        size_t n = 0, too_deep = 0;  // too_deep: the text up to and including the bracket that goes past the limit
        for (int d = 0; d < depth; d++) {
            n = fuzz_pad(text, n);
            bool object = rand() & 1;
            text[n++] = object ? '{' : '[';
            closer[d] = object ? '}' : ']';
            if (d == max) too_deep = n;
            n = fuzz_pad(text, n);
            if (object) {
                n = fuzz_string(text, n);
                n = fuzz_pad(text, n);
                text[n++] = ':';
            } else if (rand() % 3 == 0) {
                n = fuzz_string(text, n);
                n = fuzz_pad(text, n);
                text[n++] = ',';
            }
        }
        n = fuzz_pad(text, n);
        n = fuzz_string(text, n);
        for (int d = depth - 1; d >= 0; d--) {
            n = fuzz_pad(text, n);
            text[n++] = closer[d];
        }
        CHECK(n < sizeof(text));

        cJSON *j = cJSON_ParseWithLength(text, n);
        CHECK(j && json_depth(j) == depth);  // the generator makes what it says
        cJSON_Delete(j);
        bool ok = hub_json_depth_ok(text, n, max);
        CHECK(ok == (depth <= max));
        if (ok) accepted++;
        else refused++;

        size_t cut = (size_t)rand() % (n + 1);
        CHECK(hub_json_depth_ok(text, cut, max) == (depth <= max || cut < too_deep));
        cJSON_Delete(cJSON_ParseWithLength(text, cut));  // whatever it makes of the piece, it stays inside it
    }
    CHECK(accepted > 1000 && refused > 1000);
}

static void test_art(void)
{
    static uint8_t buf[HUB_ART_MAX_FRAME + 16];
    int w, h;
    uint8_t hdr[8] = {'B', 'A', 1, 1, 0, 0, 0, 0};
    CHECK(hub_art_check(hdr, 7, &w, &h) == HUB_ART_IGNORE);
    CHECK(hub_art_check(NULL, 8, &w, &h) == HUB_ART_IGNORE);
    CHECK(hub_art_check(hdr, 8, &w, &h) == HUB_ART_CLEAR);  // 0 x 0 = no cover
    hdr[0] = 'X';
    CHECK(hub_art_check(hdr, 8, &w, &h) == HUB_ART_IGNORE);
    hdr[0] = 'B'; hdr[2] = 2;
    CHECK(hub_art_check(hdr, 8, &w, &h) == HUB_ART_IGNORE);  // unknown kind
    hdr[2] = 1; hdr[3] = 2;
    CHECK(hub_art_check(hdr, 8, &w, &h) == HUB_ART_IGNORE);  // unknown format

    memcpy(buf, "BA\x01\x01", 4);
    // 352 x 352 (the Music page's size, advertised as art_max) is the largest accepted.
    CHECK(HUB_ART_MAX_SIDE == 352 && HUB_ART_MAX_FRAME == 8 + 352 * 352 * 2);
    buf[4] = 352 & 0xFF; buf[5] = 352 >> 8; buf[6] = 352 & 0xFF; buf[7] = 352 >> 8;
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME, &w, &h) == HUB_ART_SET && w == 352 && h == 352);
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME - 1, &w, &h) == HUB_ART_CLEAR && w == 0);
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME + 1, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 353 & 0xFF; buf[5] = 353 >> 8;           // 353 x 352: one too wide
    CHECK(hub_art_check(buf, 8 + 353 * 352 * 2, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 352 & 0xFF; buf[5] = 352 >> 8; buf[6] = 353 & 0xFF; buf[7] = 353 >> 8;
    CHECK(hub_art_check(buf, 8 + 352 * 353 * 2, &w, &h) == HUB_ART_CLEAR);
    // What older companions send (200, and the old 240 limit) still works.
    buf[4] = 240; buf[5] = 0; buf[6] = 240; buf[7] = 0;
    CHECK(hub_art_check(buf, 8 + 240 * 240 * 2, &w, &h) == HUB_ART_SET && w == 240 && h == 240);
    buf[4] = 200; buf[6] = 200;
    CHECK(hub_art_check(buf, 8 + 200 * 200 * 2, &w, &h) == HUB_ART_SET && w == 200 && h == 200);
    buf[4] = 241; buf[6] = 240;
    CHECK(hub_art_check(buf, 8 + 241 * 240 * 2, &w, &h) == HUB_ART_SET && w == 241);
    buf[4] = 0xFF; buf[5] = 0xFF; buf[6] = 0xFF; buf[7] = 0xFF;  // no overflow on 65535 x 65535
    CHECK(hub_art_check(buf, 8, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 0; buf[5] = 0; buf[6] = 10; buf[7] = 0;  // 0 x 10
    CHECK(hub_art_check(buf, 8, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 3; buf[5] = 0; buf[6] = 2; buf[7] = 0;   // 3 x 2, little-endian
    CHECK(hub_art_check(buf, 8 + 12, &w, &h) == HUB_ART_SET && w == 3 && h == 2);
    buf[5] = 1;                                       // 259 wide
    CHECK(hub_art_check(buf, 8 + 259 * 2 * 2, &w, &h) == HUB_ART_SET && w == 259 && h == 2);
    buf[5] = 2;                                       // 515 wide
    CHECK(hub_art_check(buf, 8 + 515 * 2 * 2, &w, &h) == HUB_ART_CLEAR);
}

static void test_accent(void)
{
    uint32_t c = 7;
    cJSON *j = parse("[\"#1a2B3c\",\"1a2b3c\",\"#1a2b3\",\"#1a2b3c4\",\"#1a2b3g\",5,null,\"#\",\"\",\"#FFFFFF\"]");
    CHECK(hub_parse_accent(cJSON_GetArrayItem(j, 0), &c) && c == 0x1A2B3C);
    c = 7;
    for (int i = 1; i <= 8; i++) CHECK(!hub_parse_accent(cJSON_GetArrayItem(j, i), &c) && c == 7);
    CHECK(hub_parse_accent(cJSON_GetArrayItem(j, 9), &c) && c == 0xFFFFFF);
    CHECK(!hub_parse_accent(NULL, &c));
    cJSON_Delete(j);
}

static void test_origin(void)
{
    CHECK(hub_same_origin(NULL, "bureau.local", false));
    CHECK(hub_same_origin("", NULL, false));
    CHECK(hub_same_origin("http://bureau.local", "bureau.local", false));
    CHECK(hub_same_origin("http://Bureau.LOCAL", "bureau.local:80", false));
    CHECK(hub_same_origin("http://192.168.1.20", "192.168.1.20", false));
    CHECK(!hub_same_origin("http://evil.example", "bureau.local", false));
    CHECK(!hub_same_origin("http://bureau.local.evil.example", "bureau.local", false));
    CHECK(!hub_same_origin("null", "bureau.local", false));
    CHECK(!hub_same_origin("https://bureau.local", "bureau.local", false));
    CHECK(!hub_same_origin("http://bureau.local:8080", "bureau.local", false));
    CHECK(!hub_same_origin("http://bureau.local", NULL, false));
    CHECK(!hub_same_origin("http://", "", false));
    CHECK(hub_same_origin("http://bureau.local:80", "BUREAU.LOCAL", false));
    CHECK(!hub_same_origin("http://bureau.local", "bureau.local:443", false));
    CHECK(hub_same_origin(NULL, NULL, true));
    CHECK(hub_same_origin("https://bureau.local", "BUREAU.LOCAL:443", true));
    CHECK(hub_same_origin("https://bureau.local:443", "bureau.local", true));
    CHECK(hub_same_origin("https://192.168.1.20", "192.168.1.20", true));
    CHECK(hub_same_origin("https://bureau.local:8443", "bureau.local:8443", true));
    CHECK(!hub_same_origin("https://bureau.local:8443", "bureau.local", true));
    CHECK(!hub_same_origin("https://bureau.local", "bureau.local:80", true));
    CHECK(!hub_same_origin("http://bureau.local", "bureau.local", true));
    CHECK(!hub_same_origin("https://evil.example", "bureau.local", true));
    CHECK(!hub_same_origin("https://bureau.local/path", "bureau.local", true));
    CHECK(!hub_same_origin("null", "bureau.local", true));
}

static void test_media(void)
{
    char title[HUB_MEDIA_TEXT_LEN], artist[HUB_MEDIA_TEXT_LEN];
    ui_media_t m;
    cJSON *j = parse("{\"playing\":true,\"title\":\"Song\",\"artist\":\"Band\",\"position_s\":73,"
                     "\"duration_s\":214,\"accent\":\"#ff8000\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.playing && !strcmp(m.title, "Song") && !strcmp(m.artist, "Band"));
    CHECK(m.position_s == 73 && m.duration_s == 214 && m.has_accent && m.accent == 0xFF8000);
    cJSON_Delete(j);

    j = parse("{\"playing\":false}");
    hub_parse_media(j, &m, title, artist);
    CHECK(!m.playing && !m.title && !m.artist && !m.has_accent && m.duration_s == 0);
    cJSON_Delete(j);

    // Wrong types, huge and negative numbers, a bad accent.
    j = parse("{\"playing\":1,\"title\":5,\"artist\":[],\"position_s\":1e300,\"duration_s\":-5,\"accent\":\"red\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(!m.playing && !m.title && !m.artist && m.position_s == 1000000000 && m.duration_s == 0 && !m.has_accent);
    cJSON_Delete(j);

    hub_parse_media(NULL, &m, title, artist);
    CHECK(!m.playing && !m.title && !m.can_seek && !m.can_volume && m.volume == -1);

    // Seek / volume (optional): absent means "can't" and "unknown", never 0.
    j = parse("{\"playing\":true,\"title\":\"S\",\"duration_s\":200,\"can_seek\":true,\"can_volume\":true,\"volume\":62}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.can_seek && m.can_volume && m.volume == 62);
    cJSON_Delete(j);
    j = parse("{\"playing\":true,\"title\":\"S\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(!m.can_seek && !m.can_volume && m.volume == -1);
    cJSON_Delete(j);
    j = parse("{\"can_seek\":1,\"can_volume\":\"true\",\"volume\":\"50\"}");  // wrong types
    hub_parse_media(j, &m, title, artist);
    CHECK(!m.can_seek && !m.can_volume && m.volume == -1);
    cJSON_Delete(j);
    j = parse("{\"volume\":150.7,\"can_volume\":false,\"can_seek\":null}");      // clamped
    hub_parse_media(j, &m, title, artist);
    CHECK(m.volume == 100 && !m.can_volume && !m.can_seek);
    cJSON_Delete(j);
    j = parse("{\"volume\":-3}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.volume == 0);
    cJSON_Delete(j);
    j = parse("{\"volume\":49.5}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.volume == 50);
    cJSON_Delete(j);
    j = parse("{\"volume\":0}");  // a real 0 (muted) is known
    hub_parse_media(j, &m, title, artist);
    CHECK(m.volume == 0);
    cJSON_Delete(j);

    // Shuffle and repeat (optional): absent or not understood means the player doesn't offer them.
    j = parse("{\"title\":\"S\",\"shuffle\":false,\"repeat\":\"all\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.shuffle == 0 && m.repeat == UI_REPEAT_ALL);
    cJSON_Delete(j);
    j = parse("{\"title\":\"S\",\"shuffle\":true,\"repeat\":\"off\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.shuffle == 1 && m.repeat == UI_REPEAT_OFF);
    cJSON_Delete(j);
    j = parse("{\"title\":\"S\",\"shuffle\":1,\"repeat\":\"twice\"}");
    hub_parse_media(j, &m, title, artist);
    CHECK(m.shuffle == -1 && m.repeat == -1);
    cJSON_Delete(j);
    hub_parse_media(NULL, &m, title, artist);
    CHECK(m.shuffle == -1 && m.repeat == -1);

    // A long title is cut between characters.
    char big[1200] = "{\"title\":\"";
    for (int i = 0; i < 300; i++) strcat(big, "é");
    strcat(big, "\"}");
    j = parse(big);
    hub_parse_media(j, &m, title, artist);
    CHECK(strlen(m.title) == HUB_MEDIA_TEXT_LEN - 2 && !m.artist);  // 159 bytes max, even: 158
    cJSON_Delete(j);
}

static void test_lyrics(void)
{
    char line[HUB_LYRIC_TEXT_LEN], next[HUB_LYRIC_TEXT_LEN];
    ui_lyrics_t l;
    cJSON *j = parse("{\"line\":\"Hello\",\"next\":\"World\"}");
    hub_parse_lyrics(j, &l, line, next);
    CHECK(!strcmp(l.line, "Hello") && !strcmp(l.next, "World"));
    cJSON_Delete(j);

    // Missing, wrong types and NULL: empty strings, never NULL (the model shows "" as no line).
    j = parse("{\"line\":5,\"next\":[]}");
    hub_parse_lyrics(j, &l, line, next);
    CHECK(l.line && l.next && !l.line[0] && !l.next[0]);
    cJSON_Delete(j);
    hub_parse_lyrics(NULL, &l, line, next);
    CHECK(l.line == line && l.next == next && !line[0] && !next[0]);
    j = parse("{\"line\":\"\"}");
    hub_parse_lyrics(j, &l, line, next);
    CHECK(!l.line[0] && !l.next[0]);
    cJSON_Delete(j);

    // A long line is cut between characters (never inside one), and ends with a NUL.
    char big[2400] = "{\"line\":\"a";
    for (int i = 0; i < 300; i++) strcat(big, "\xc3\xa9");  // e acute: 2 bytes each
    strcat(big, "\",\"next\":\"");
    for (int i = 0; i < 400; i++) strcat(big, "\xf0\x9f\x8e\xb5");  // 4-byte characters
    strcat(big, "\"}");
    j = parse(big);
    hub_parse_lyrics(j, &l, line, next);
    CHECK(strlen(line) < HUB_LYRIC_TEXT_LEN && strlen(next) < HUB_LYRIC_TEXT_LEN);
    CHECK(strlen(line) == 1 + 2 * 79 && strlen(next) % 4 == 0);
    cJSON_Delete(j);

    // Invalid UTF-8 never gets through.
    j = parse("{\"line\":\"ok \xff end\"}");
    hub_parse_lyrics(j, &l, line, next);
    for (const unsigned char *p = (const unsigned char *)line; *p; p++) CHECK(*p < 0x80 || *p >= 0xC2);
    cJSON_Delete(j);
}

static void test_stats(void)
{
    ui_stats_t s;
    cJSON *j = parse("{\"cpu\":{\"load\":23.5,\"temp\":null},\"ram\":{\"used_mb\":16384,\"total_mb\":32768},"
                     "\"gpu\":{\"load\":500,\"temp\":-1e999},\"net\":{\"down_kbps\":\"x\"},\"disk\":5}");
    hub_parse_stats(j, &s);
    CHECK(s.cpu_load == 23.5f && s.cpu_temp == -1 && s.ram_pct == 50);
    CHECK(s.gpu_load == 100 && s.gpu_temp == -1);  // clamped; -inf is not finite
    CHECK(s.disk_total_gb == 0 && s.vram_total_mb == 0);
    CHECK(s.net_down_kbps == -1 && s.net_up_kbps == -1);  // not a number, missing: unknown, never 0
    cJSON_Delete(j);
    j = parse("{\"net\":{\"down_kbps\":null,\"up_kbps\":null}}");  // counters reset, no interface
    hub_parse_stats(j, &s);
    CHECK(s.net_down_kbps == -1 && s.net_up_kbps == -1);
    cJSON_Delete(j);
    j = parse("{\"net\":{\"down_kbps\":0,\"up_kbps\":-5}}");  // a real 0 stays 0; negatives clamp to 0
    hub_parse_stats(j, &s);
    CHECK(s.net_down_kbps == 0 && s.net_up_kbps == 0);
    cJSON_Delete(j);
    j = parse("{\"ram\":{\"used_mb\":9e99,\"total_mb\":100}}");
    hub_parse_stats(j, &s);
    CHECK(s.ram_pct == 100 && s.cpu_load == -1);
    cJSON_Delete(j);
    // The total is known, what is used isn't: unknown, never an empty disk or no memory in use.
    j = parse("{\"ram\":{\"used_mb\":null,\"total_mb\":32768},\"gpu\":{\"vram_used_mb\":null,\"vram_total_mb\":8192},"
              "\"disk\":{\"total_gb\":953.8}}");
    hub_parse_stats(j, &s);
    CHECK(s.ram_used_mb == -1 && s.ram_total_mb == 32768 && s.ram_pct == -1);
    CHECK(s.vram_used_mb == -1 && s.vram_total_mb == 8192);
    CHECK(s.disk_used_gb == -1 && s.disk_total_gb > 953);
    cJSON_Delete(j);
    j = parse("{\"ram\":{\"used_mb\":0,\"total_mb\":100},\"disk\":{\"used_gb\":-3,\"total_gb\":100}}");
    hub_parse_stats(j, &s);
    CHECK(s.ram_used_mb == 0 && s.ram_pct == 0 && s.disk_used_gb == 0);  // a real 0 stays 0
    cJSON_Delete(j);
    hub_parse_stats(NULL, &s);
    CHECK(s.ram_pct == -1 && s.gpu_load == -1 && s.ram_used_mb == -1 && s.disk_used_gb == -1);
}

static void test_lists(void)
{
    static ui_transit_t t;
    cJSON *j = parse("{\"lines\":[{\"id\":\"1\",\"status\":\"normal\"},{\"id\":\"22222\",\"status\":\"alert\",\"text\":\"Stopped\"},"
                     "{\"id\":3},{\"id\":\"4\",\"status\":\"weird\"},{\"id\":\"5\",\"status\":\"normal\"},{\"id\":\"6\",\"status\":\"normal\"}],"
                     "\"departures\":[{\"route\":\"24\",\"label\":\"Sherbrooke\",\"minutes\":[3,\"x\",12,1e9,9]},{\"label\":\"no route\"}]}");
    hub_parse_transit(j, &t);
    CHECK(t.n_lines == 4 && t.lines[0].status == UI_LINE_NORMAL && t.lines[1].status == UI_LINE_ALERT);
    CHECK(!strcmp(t.lines[1].id, "222") && !strcmp(t.lines[1].text, "Stopped"));  // cut to fit
    CHECK(t.lines[2].status == UI_LINE_UNKNOWN && !strcmp(t.lines[3].id, "5"));
    CHECK(t.n_deps == 1 && t.deps[0].n_minutes == 3 && t.deps[0].minutes[1] == 12 && t.deps[0].minutes[2] == 10000);
    cJSON_Delete(j);
    j = parse("{\"lines\":\"nope\",\"departures\":{}}");
    hub_parse_transit(j, &t);
    CHECK(t.n_lines == 0 && t.n_deps == 0);
    cJSON_Delete(j);
    // age_s: optional, a whole number of seconds, 0 or more; missing or not a number is 0.
    CHECK(t.age_s == 0);
    const char *ages[][2] = {{"\"age_s\":3600", "3600"}, {"\"age_s\":-5", "0"}, {"\"age_s\":\"x\"", "0"},
                             {"\"age_s\":1e30", "1000000000"}, {"\"age_s\":12.9", "12"}, {"\"x\":1", "0"}};
    for (size_t i = 0; i < sizeof(ages) / sizeof(ages[0]); i++) {
        char text[64];
        snprintf(text, sizeof(text), "{%s}", ages[i][0]);
        j = parse(text);
        t.age_s = 77;
        hub_parse_transit(j, &t);
        CHECK(t.age_s == atoi(ages[i][1]));
        cJSON_Delete(j);
    }

    static ui_github_t g;
    j = parse("{\"user\":\"octocat\",\"total\":-4,\"weeks\":[\"0123400\",\"9\",\"44444444444\",3],"
              "\"counts\":{\"prs\":3},\"ci\":[{\"repo\":\"bureau\",\"status\":\"success\"},{\"repo\":\"x\"},{\"status\":\"failure\"}]}");
    hub_parse_github(j, &g);
    CHECK(!strcmp(g.user, "octocat") && g.total == 0 && g.n_weeks == 3);
    CHECK(g.days[0] == 7 && g.level[0][4] == 4 && g.days[1] == 0 && g.days[2] == 7);
    CHECK(g.prs == 3 && g.reviews == -1 && g.n_ci == 2 && g.ci[0].status == UI_CI_SUCCESS && g.ci[1].status == UI_CI_UNKNOWN);
    // Without `repos` and `minutes` (an older companion): no tiles, minutes unknown.
    CHECK(g.n_repos == 0 && g.actions_used == -1 && g.actions_included == -1);
    cJSON_Delete(j);

    // `repos`: bounded, clamped, ids checked, unknown stays unknown (-1), never 0.
    j = parse("{\"repos\":[{\"id\":\"r0\",\"name\":\"bureau\",\"ci\":{\"main\":\"failure\",\"branch\":\"running\","
              "\"branch_name\":\"feat/a-very-long-branch-name-here\",\"age_s\":-5},\"prs_need_you\":2,\"issues_for_you\":1e30,"
              "\"prs\":[{\"id\":\"r0:41\",\"number\":41,\"title\":\"Add the page\",\"ci\":\"success\",\"review\":\"changes\",\"age_s\":60},"
              "{\"id\":\"bad id\",\"title\":\"x\"},{\"title\":\"no id\"},{\"id\":\"r0:1234567890123456\"},"
              "{\"id\":\"r0:2\",\"review\":\"later\",\"ci\":3},{\"id\":\"r0:3\"},{\"id\":\"r0:4\"}],"
              "\"labels\":{\"open\":12,\"triage\":true,\"ready_for_agent\":3,\"needs_info\":\"4\"},"
              "\"release\":\"v0.4.12\",\"firmware\":{\"latest\":\"0.4.12\"}},"
              "{\"id\":\"r1\",\"name\":\"private\"},{\"id\":\"bad/id\",\"name\":\"x\"},{\"name\":\"no id\"},{\"id\":\"r2\"},"
              "{\"id\":\"averyverylongid\",\"name\":\"x\"},7,"
              "{\"id\":\"r3\",\"name\":\"a\"},{\"id\":\"r4\",\"name\":\"b\"},{\"id\":\"r5\",\"name\":\"c\"},{\"id\":\"r6\",\"name\":\"d\"},"
              "{\"id\":\"r7\",\"name\":\"e\"}],\"minutes\":{\"github\":{\"used\":1240,\"included\":-3}}}");
    hub_parse_github(j, &g);
    CHECK(g.n_repos == UI_GH_TILES);
    const ui_gh_repo_t *r0 = &g.repos[0];
    CHECK(!strcmp(r0->id, "r0") && !strcmp(r0->name, "bureau") && r0->ci_main == UI_CI_FAILURE && r0->ci_branch == UI_CI_RUNNING);
    CHECK(strlen(r0->branch_name) == 23);  // cut to 23 bytes
    CHECK(r0->ci_age_s == 0 && r0->prs_need_you == 2 && r0->issues_for_you == 1000000000);
    CHECK(r0->n_prs == UI_GH_PRS && !strcmp(r0->prs[0].id, "r0:41") && r0->prs[0].number == 41);
    CHECK(r0->prs[0].ci == UI_CI_SUCCESS && r0->prs[0].review == UI_REV_CHANGES && r0->prs[0].age_s == 60);
    CHECK(!strcmp(r0->prs[1].id, "r0:2") && r0->prs[1].review == UI_REV_NONE && r0->prs[1].ci == UI_CI_UNKNOWN);
    CHECK(r0->prs[1].number == -1 && r0->prs[1].age_s == -1 && r0->prs[1].title[0] == 0);
    CHECK(!strcmp(r0->prs[2].id, "r0:3"));
    CHECK(r0->triage && r0->open == 12 && r0->ready_for_agent == 3 && r0->needs_info == -1 && r0->assigned == -1);
    CHECK(!strcmp(r0->release, "v0.4.12") && r0->has_firmware && !strcmp(r0->fw_latest, "0.4.12") && r0->fw_board[0] == 0);
    CHECK(r0->last_commit_age_s == -1);
    // A repository sent with only an id and a name: everything else unknown.
    const ui_gh_repo_t *r1 = &g.repos[1];
    CHECK(!strcmp(r1->id, "r1") && r1->ci_main == UI_CI_UNKNOWN && r1->prs_need_you == -1 && r1->issues_for_you == -1);
    CHECK(r1->ci_age_s == -1 && r1->n_prs == 0 && !r1->triage && r1->open == -1 && !r1->has_firmware && r1->release[0] == 0);
    CHECK(!strcmp(g.repos[2].id, "r3"));  // the ones with unusable ids were left out
    CHECK(g.actions_used == 1240 && g.actions_included == 0);  // clamped into 0..
    cJSON_Delete(j);
    j = parse("{\"repos\":\"nope\",\"minutes\":{\"github\":{}}}");
    hub_parse_github(j, &g);
    CHECK(g.n_repos == 0 && g.actions_used == -1 && g.actions_included == -1);
    cJSON_Delete(j);
    j = parse("{\"repos\":[{\"id\":\"r\\u00e9\",\"name\":\"x\"},{\"id\":\"\",\"name\":\"y\"}],\"minutes\":[1]}");
    hub_parse_github(j, &g);
    CHECK(g.n_repos == 0);
    cJSON_Delete(j);

    ui_light_t l[UI_MAX_LIGHTS];
    j = parse("{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":150},{\"id\":\"b\",\"on\":null},"
              "{\"id\":\"m\",\"kind\":\"scene\"},{\"name\":\"no id\"},{\"id\":\"4\"},{\"id\":\"5\"},{\"id\":\"6\"},{\"id\":\"7\"}]}");
    int n = hub_parse_lights(j, l);
    CHECK(n == UI_MAX_LIGHTS && l[0].on == 1 && l[0].brightness == 100 && !l[0].scene);
    CHECK(l[1].on == -1 && !strcmp(l[1].name, "b") && l[1].brightness == -1 && l[2].scene && !strcmp(l[5].id, "6"));
    CHECK(l[0].link == UI_LINK_OK && l[1].link == UI_LINK_OK);
    cJSON_Delete(j);
    // `link` says why a state is unknown: only read with "on": null, and not for scenes.
    j = parse("{\"lights\":[{\"id\":\"a\",\"on\":null,\"link\":\"searching\"},{\"id\":\"b\",\"link\":\"unreachable\"},"
              "{\"id\":\"c\",\"on\":true,\"link\":\"unreachable\"},{\"id\":\"d\",\"on\":null,\"link\":\"later\"},"
              "{\"id\":\"e\",\"on\":null,\"link\":7},{\"id\":\"f\",\"kind\":\"scene\",\"link\":\"unreachable\"}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6 && l[0].link == UI_LINK_SEARCHING && l[1].link == UI_LINK_UNREACHABLE && l[2].link == UI_LINK_OK);
    CHECK(l[2].on == 1 && l[3].link == UI_LINK_OK && l[4].link == UI_LINK_OK && l[5].link == UI_LINK_OK);
    CHECK(!l[0].can_on_off);  // older companions: toggle only
    cJSON_Delete(j);
    // `can_on_off`: only `true` counts, and never on a scene.
    j = parse("{\"lights\":[{\"id\":\"a\",\"on\":null,\"can_on_off\":true},{\"id\":\"b\",\"can_on_off\":1},"
              "{\"id\":\"c\",\"can_on_off\":\"true\"},{\"id\":\"d\",\"kind\":\"scene\",\"can_on_off\":true}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 4 && l[0].can_on_off && !l[1].can_on_off && !l[2].can_on_off && !l[3].can_on_off);
    cJSON_Delete(j);
    // `brightness` is 1-100: a number outside is clamped into that range (0 used to be
    // kept, and a negative one became "can't be dimmed")...
    j = parse("{\"lights\":[{\"id\":\"a\",\"brightness\":0},{\"id\":\"b\",\"brightness\":-20},{\"id\":\"c\",\"brightness\":1},"
              "{\"id\":\"d\",\"brightness\":100},{\"id\":\"e\",\"brightness\":101},{\"id\":\"f\",\"brightness\":1e300}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6 && l[0].brightness == 1 && l[1].brightness == 1 && l[2].brightness == 1);
    CHECK(l[3].brightness == 100 && l[4].brightness == 100 && l[5].brightness == 100);
    cJSON_Delete(j);
    // ...and only a missing or unusable one is unknown.
    j = parse("{\"lights\":[{\"id\":\"a\"},{\"id\":\"b\",\"brightness\":null},{\"id\":\"c\",\"brightness\":\"80\"},"
              "{\"id\":\"d\",\"brightness\":1e999},{\"id\":\"e\",\"brightness\":-1e999},{\"id\":\"f\",\"brightness\":57.9}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6 && l[0].brightness == -1 && l[1].brightness == -1 && l[2].brightness == -1);
    CHECK(l[3].brightness == -1 && l[4].brightness == -1 && l[5].brightness == 57);
    cJSON_Delete(j);
    // `can_color`, `color` / `kelvin` and `scenes`: lights only, and every value checked.
    j = parse("{\"lights\":[{\"id\":\"a\",\"on\":true,\"can_color\":true,\"color\":\"#ff7A00\",\"kelvin\":2700},"
              "{\"id\":\"b\",\"can_color\":1,\"kelvin\":12000},{\"id\":\"c\",\"kelvin\":1e999,\"color\":\"#12345\"},"
              "{\"id\":\"d\",\"color\":\"ff7a00\",\"kelvin\":4000.6},"
              "{\"id\":\"e\",\"kind\":\"scene\",\"can_color\":true,\"color\":\"#FFFFFF\",\"scenes\":[{\"id\":\"s0\"}]},{\"id\":\"f\"}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6 && l[0].can_color && l[0].color == 0xFF7A00 && l[0].kelvin == -1);  // a colour wins over a white
    CHECK(!l[1].can_color && l[1].color == -1 && l[1].kelvin == 9000);               // only `true`; clamped
    CHECK(l[2].color == -1 && l[2].kelvin == -1 && l[3].color == -1 && l[3].kelvin == 4000);
    CHECK(l[4].scene && !l[4].can_color && l[4].color == -1 && l[4].n_scenes == 0);  // a scene button has none
    CHECK(l[5].color == -1 && l[5].kelvin == -1 && l[5].n_scenes == 0 && !l[5].can_color);  // older companions
    cJSON_Delete(j);
    j = parse("{\"lights\":[{\"id\":\"a\",\"scenes\":[{\"id\":\"s0\",\"name\":\"Sunrise\"},{\"id\":\"s1\"},"
              "{\"id\":\"toolong1\",\"name\":\"x\"},{\"id\":\"s 2\"},{\"id\":\"s:3\"},{\"id\":\"\"},{\"id\":7},{\"name\":\"no id\"},"
              "{\"id\":\"s-4_\",\"name\":\"A scene name that is much too long for the board\"},"
              "{\"id\":\"s5\"},{\"id\":\"s6\"},{\"id\":\"s7\"},{\"id\":\"s8\"},{\"id\":\"s9\"},{\"id\":\"s10\"}]},"
              "{\"id\":\"b\",\"scenes\":{\"id\":\"s0\"}}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 2 && l[0].n_scenes == UI_LIGHT_SCENES);
    CHECK(!strcmp(l[0].scenes[0].id, "s0") && !strcmp(l[0].scenes[0].name, "Sunrise"));
    CHECK(!strcmp(l[0].scenes[1].name, "s1"));  // no name: the id
    CHECK(!strcmp(l[0].scenes[2].id, "s-4_") && strlen(l[0].scenes[2].name) == sizeof(l[0].scenes[2].name) - 1);
    CHECK(!strcmp(l[0].scenes[7].id, "s9"));    // the first 8 that can be sent back
    CHECK(l[1].n_scenes == 0);                  // not an array
    cJSON_Delete(j);
    // `via`: only "bluetooth" counts, and never on a scene button.
    j = parse("{\"lights\":[{\"id\":\"a\",\"via\":\"bluetooth\",\"on\":null,\"link\":\"unreachable\"},{\"id\":\"b\",\"via\":\"lan\"},"
              "{\"id\":\"c\",\"via\":1},{\"id\":\"d\",\"kind\":\"scene\",\"via\":\"bluetooth\"},{\"id\":\"e\"}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 5 && l[0].bluetooth && l[0].link == UI_LINK_UNREACHABLE);
    CHECK(!l[1].bluetooth && !l[2].bluetooth && !l[3].bluetooth && !l[4].bluetooth);
    cJSON_Delete(j);

    // `group`: count 1-8; on and missing 0..count with on + missing <= count; anything else is no group.
    j = parse("{\"lights\":[{\"id\":\"a\",\"on\":true,\"group\":{\"count\":3,\"on\":1,\"missing\":1},\"scenes\":[{\"id\":\"s0\"}],\"via\":\"bluetooth\"},"
              "{\"id\":\"b\",\"group\":{\"count\":99,\"on\":50,\"missing\":-4}},{\"id\":\"c\",\"group\":{\"count\":0}},"
              "{\"id\":\"d\",\"group\":{\"count\":2,\"on\":2,\"missing\":2}},{\"id\":\"e\",\"group\":{\"count\":2}},"
              "{\"id\":\"f\"}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6 && l[0].group_count == 3 && l[0].group_on == 1 && l[0].group_missing == 1);
    CHECK(l[0].n_scenes == 0 && !l[0].bluetooth);  // never on a group
    CHECK(l[1].group_count == UI_GROUP_MAX && l[1].group_on == 8 && l[1].group_missing == 0);
    CHECK(l[2].group_count == 1 && l[2].group_on == 0 && l[2].group_missing == 0);  // count below 1: clamped, still a group
    CHECK(l[3].group_count == 2 && l[3].group_on == 0 && l[3].group_missing == 2);  // missing wins
    CHECK(l[4].group_count == 2 && l[4].group_on == 0 && l[4].group_missing == 0);  // on / missing absent: 0
    CHECK(l[5].group_count == 0 && l[5].group_on == 0 && l[5].group_missing == 0);
    cJSON_Delete(j);
    j = parse("{\"lights\":[{\"id\":\"a\",\"group\":3},{\"id\":\"b\",\"group\":[2]},{\"id\":\"c\",\"group\":null},"
              "{\"id\":\"d\",\"group\":{\"count\":\"2\"}},{\"id\":\"e\",\"group\":{\"count\":2,\"on\":\"1\"}},"
              "{\"id\":\"f\",\"group\":{\"count\":2,\"missing\":null}},{},{\"id\":\"g\",\"group\":{\"count\":1e999}}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 6);
    for (int i = 0; i < 6; i++) CHECK(l[i].group_count == 0 && l[i].group_on == 0 && l[i].group_missing == 0);
    cJSON_Delete(j);
    // A scene button is never a group's card... but a group of one is a group.
    j = parse("{\"lights\":[{\"id\":\"a\",\"on\":null,\"link\":\"unreachable\",\"group\":{\"count\":2,\"missing\":2}}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 1 && l[0].on == -1 && l[0].link == UI_LINK_UNREACHABLE && l[0].group_missing == 2);
    cJSON_Delete(j);

    // An empty id can't be sent back as anything: the light is not shown (shortcuts and entries likewise).
    j = parse("{\"lights\":[{\"id\":\"\",\"name\":\"Nameless\"},{\"id\":\"a\"}]}");
    n = hub_parse_lights(j, l);
    CHECK(n == 1 && !strcmp(l[0].id, "a"));
    cJSON_Delete(j);

    // `all`: the entries of a companion that takes hide / show.
    ui_light_entry_t en[UI_MAX_LIGHT_ENTRIES];
    j = parse("{\"lights\":[]}");
    CHECK(hub_parse_light_entries(j, en) == -1);  // absent: no Edit
    cJSON_Delete(j);
    j = parse("{\"all\":[]}");
    CHECK(hub_parse_light_entries(j, en) == 0);   // empty is not absent
    cJSON_Delete(j);
    j = parse("{\"all\":{\"id\":\"a\"}}");
    CHECK(hub_parse_light_entries(j, en) == -1);
    cJSON_Delete(j);
    j = parse("{\"all\":null}");
    CHECK(hub_parse_light_entries(j, en) == -1);
    cJSON_Delete(j);
    j = parse("{\"all\":[{\"id\":\"living\",\"name\":\"Living room\",\"hidden\":false,\"group\":true},"
              "{\"id\":\"attic\",\"name\":\"A name that is much too long for the board to keep whole\",\"hidden\":true},"
              "{\"id\":\"xxxxxxxxxxxxxxxxxxxxxxxx\",\"name\":\"id too long\"},{\"id\":\"tab\\tbed\"},{\"id\":\"bell\\u0007\"},"
              "{\"id\":\"\"},{\"name\":\"no id\"},{\"id\":7},5,null,"
              "{\"id\":\"noname\",\"hidden\":\"yes\",\"group\":1}]}");
    n = hub_parse_light_entries(j, en);
    CHECK(n == 3 && !strcmp(en[0].id, "living") && !strcmp(en[0].name, "Living room") && !en[0].hidden && en[0].group);
    CHECK(!strcmp(en[1].id, "attic") && en[1].hidden && !en[1].group && strlen(en[1].name) == sizeof(en[1].name) - 1);
    CHECK(!strcmp(en[2].id, "noname") && !strcmp(en[2].name, "noname") && !en[2].hidden && !en[2].group);  // only `true` counts
    CHECK(en[3].id[0] == 0 && en[3].name[0] == 0);  // the rest is zeroed
    cJSON_Delete(j);
    // 23 bytes is the longest id; 24 is cut off by the copy and so refused.
    j = parse("{\"all\":[{\"id\":\"abcdefghijklmnopqrstuvw\"},{\"id\":\"abcdefghijklmnopqrstuvwx\"}]}");
    CHECK(hub_parse_light_entries(j, en) == 1 && strlen(en[0].id) == 23);
    cJSON_Delete(j);
    // 17 entries keep 16; bad ids don't count towards the 16.
    {
        char text[1024] = "{\"all\":[{\"id\":\"x\\ty\"},{\"id\":\"\"}";
        for (int i = 0; i < 17; i++) {
            char one[40];
            snprintf(one, sizeof(one), ",{\"id\":\"l%d\",\"hidden\":true}", i);
            strcat(text, one);
        }
        strcat(text, "]}");
        j = parse(text);
        n = hub_parse_light_entries(j, en);
        CHECK(n == UI_MAX_LIGHT_ENTRIES && !strcmp(en[0].id, "l0") && !strcmp(en[15].id, "l15") && en[15].hidden);
        cJSON_Delete(j);
    }

    ui_countdown_t e[UI_MAX_COUNTDOWNS];
    j = parse("{\"events\":[{\"title\":\"Launch\",\"days\":22,\"date\":\"2026-12-15\"},{\"title\":\"Bad\",\"date\":\"2026-99-15\"},"
              "{\"title\":\"Short\",\"date\":\"2026-1\"},{\"title\":\"Letters\",\"date\":\"2026-ab-cd\"},{\"days\":3}]}");
    n = hub_parse_countdowns(j, e);
    CHECK(n == 4 && e[0].month == 12 && e[0].day == 15 && e[0].days == 22);
    CHECK(e[1].days == -1 && e[2].days == -1);  // no `days`: unknown, never 0 ("today")
    CHECK(e[1].month == 0 && e[1].day == 0 && e[2].month == 0 && e[3].month == 0);
    CHECK(e[0].year == 2026 && e[1].year == 0 && e[2].year == 0 && e[3].year == 0);
    cJSON_Delete(j);

    ui_site_t s[UI_MAX_SITES];
    j = parse("{\"sites\":[{\"name\":\"A\",\"up\":true,\"ms\":182},{\"name\":\"B\",\"up\":\"yes\",\"ms\":-1}]}");
    n = hub_parse_sites(j, s);
    CHECK(n == 2 && s[0].up && s[0].ms == 182 && !s[1].up && s[1].ms == 0);
    cJSON_Delete(j);

    ui_shortcut_t sc[UI_MAX_SHORTCUTS];
    j = parse("{\"shortcuts\":[{\"id\":\"vscode\",\"label\":\"VS Code\"},{\"id\":\"terminal\"},{\"label\":\"x\"},"
              "{\"id\":\"mute\",\"label\":\"A label that is much too long to fit\"}]}");
    n = hub_parse_shortcuts(j, sc);
    CHECK(n == 3 && !strcmp(sc[0].id, "vscode") && !strcmp(sc[0].label, "VS Code"));
    CHECK(!strcmp(sc[1].id, "terminal") && !strcmp(sc[1].label, "terminal"));       // no label: the id
    CHECK(!strcmp(sc[2].id, "mute") && strlen(sc[2].label) == UI_LABEL_LEN - 1);    // a label is only shown: cut
    cJSON_Delete(j);

    j = parse("[\"stats.cpu\",\"media\",\"bogus\",7,\"uptime\"]");
    CHECK(hub_parse_caps(j) == (CAP_STATS_CPU | CAP_MEDIA | CAP_UPTIME));
    cJSON_Delete(j);
    j = parse("[\"media\",\"media.lyrics\"]");
    CHECK(hub_parse_caps(j) == (CAP_MEDIA | CAP_LYRICS));
    cJSON_Delete(j);
    j = parse("{\"stats.cpu\":1}");
    CHECK(hub_parse_caps(j) == 0 && hub_parse_caps(NULL) == 0);
    cJSON_Delete(j);
}

// The board sends a shortcut's or a light's id back in `action`, and the companion looks it
// up: an id the board can't keep byte for byte is not shown at all. (It used to be cut to
// fit, and shown; every tap then named something the companion had never heard of.)
static void test_ids(void)
{
    _Static_assert(UI_ID_LEN == 24 && sizeof(((ui_light_t *)0)->id) == 24, "PROTOCOL.md says ids are at most 23 bytes");
    const char *fits = "id-of-23-bytes-exactly0", *too_long = "id-of-24-bytes-exactly01";
    const char *fits_utf8 = "ééééééééééé1", *long_utf8 = "éééééééééééé";  // 11 x 2 + 1 = 23, 12 x 2 = 24
    CHECK(strlen(fits) == 23 && strlen(too_long) == 24 && strlen(fits_utf8) == 23 && strlen(long_utf8) == 24);
    char text[1024];
    ui_shortcut_t sc[UI_MAX_SHORTCUTS];
    ui_light_t l[UI_MAX_LIGHTS];

    snprintf(text, sizeof(text),
             "{\"shortcuts\":[{\"id\":\"%s\",\"label\":\"Cut\"},{\"id\":\"%s\",\"label\":\"Fits\"},"
             "{\"id\":\"%s\",\"label\":\"Cut too\"},{\"id\":\"%s\"},{\"id\":\"a-very-long-shortcut-identifier\"},"
             "{\"id\":\"tab\\there\",\"label\":\"Control character\"},{\"id\":\"bad\xff\",\"label\":\"Not UTF-8\"},"
             "{\"id\":\"ok\",\"label\":\"OK\"}]}",
             too_long, fits, long_utf8, fits_utf8);
    cJSON *j = parse(text);
    int n = hub_parse_shortcuts(j, sc);
    CHECK(n == 3);
    CHECK(!strcmp(sc[0].id, fits) && !strcmp(sc[0].label, "Fits"));
    CHECK(!strcmp(sc[1].id, fits_utf8) && !strcmp(sc[1].label, fits_utf8));
    CHECK(!strcmp(sc[2].id, "ok") && !strcmp(sc[2].label, "OK"));
    for (int i = n; i < UI_MAX_SHORTCUTS; i++) {  // nothing of a skipped one is left behind
        for (size_t k = 0; k < sizeof(sc[i]); k++) CHECK(((const unsigned char *)&sc[i])[k] == 0);
    }
    cJSON_Delete(j);
    // The ones left out don't count towards the six that are kept.
    snprintf(text, sizeof(text),
             "{\"shortcuts\":[{\"id\":\"%s\"},{\"id\":\"1\"},{\"id\":\"2\"},{\"id\":\"%s\"},{\"id\":\"3\"},{\"id\":\"4\"},"
             "{\"id\":\"5\"},{\"id\":\"%s\"},{\"id\":\"6\"},{\"id\":\"7\"}]}",
             too_long, too_long, long_utf8);
    j = parse(text);
    n = hub_parse_shortcuts(j, sc);
    CHECK(n == UI_MAX_SHORTCUTS && !strcmp(sc[0].id, "1") && !strcmp(sc[3].id, "4") && !strcmp(sc[5].id, "6"));
    cJSON_Delete(j);

    // Lights: the same, and a skipped light leaves none of its state to the next one.
    snprintf(text, sizeof(text),
             "{\"lights\":[{\"id\":\"%s\",\"name\":\"Cut\",\"on\":true,\"brightness\":50,\"can_on_off\":true},"
             "{\"id\":\"%s\",\"name\":\"Fits\"},{\"id\":\"%s\",\"kind\":\"scene\"},{\"id\":\"%s\",\"on\":false},"
             "{\"id\":\"a\\u0001b\",\"on\":true},{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true}]}",
             too_long, fits, long_utf8, fits_utf8);
    j = parse(text);
    n = hub_parse_lights(j, l);
    CHECK(n == 3);
    CHECK(!strcmp(l[0].id, fits) && !strcmp(l[0].name, "Fits") && l[0].on == -1 && l[0].brightness == -1);
    CHECK(!l[0].can_on_off && !l[0].scene);
    CHECK(!strcmp(l[1].id, fits_utf8) && !strcmp(l[1].name, fits_utf8) && l[1].on == 0 && !l[1].scene);
    CHECK(!strcmp(l[2].id, "desk") && !strcmp(l[2].name, "Desk") && l[2].on == 1);
    for (int i = n; i < UI_MAX_LIGHTS; i++) {
        for (size_t k = 0; k < sizeof(l[i]); k++) CHECK(((const unsigned char *)&l[i])[k] == 0);
    }
    cJSON_Delete(j);
    snprintf(text, sizeof(text),
             "{\"lights\":[{\"id\":\"%s\"},{\"id\":\"1\"},{\"id\":\"2\"},{\"id\":\"3\"},{\"id\":\"%s\"},{\"id\":\"4\"},"
             "{\"id\":\"5\"},{\"id\":\"6\"},{\"id\":\"7\"}]}",
             too_long, long_utf8);
    j = parse(text);
    n = hub_parse_lights(j, l);
    CHECK(n == UI_MAX_LIGHTS && !strcmp(l[0].id, "1") && !strcmp(l[5].id, "6"));
    cJSON_Delete(j);
    // The longest id still fits in the action built from it and in the result that comes back.
    CHECK(strlen(fits) + strlen(":bri:100") < UI_ACT_ID_LEN);
}

static void test_claude(void)
{
    static ui_claude_t c;
    // The example from PROTOCOL.md.
    cJSON *j = parse("{\"usage\":{\"five_hour\":{\"pct\":42,\"resets_in_s\":7200},"
                     "\"seven_day\":{\"pct\":18,\"resets_in_s\":401000},\"age_s\":35},"
                     "\"sessions\":[{\"id\":\"3f2a91c0\",\"project\":\"bureau\",\"state\":\"permission\",\"detail\":\"Bash\",\"age_s\":4},"
                     "{\"id\":\"77b0e1d2\",\"project\":\"website\",\"state\":\"working\",\"age_s\":81}]}");
    hub_parse_claude(j, &c);
    CHECK(c.usage_known && c.age_s == 35);
    CHECK(c.five_hour.known && c.five_hour.pct == 42 && c.five_hour.resets_in_s == 7200);
    CHECK(c.seven_day.known && c.seven_day.pct == 18 && c.seven_day.resets_in_s == 401000);
    CHECK(c.n_sessions == 2 && c.sessions[0].state == UI_CLAUDE_PERMISSION && !strcmp(c.sessions[0].id, "3f2a91c0"));
    CHECK(!strcmp(c.sessions[0].project, "bureau") && !strcmp(c.sessions[0].detail, "Bash") && c.sessions[0].age_s == 4);
    CHECK(c.sessions[1].state == UI_CLAUDE_WORKING && c.sessions[1].detail[0] == 0 && c.sessions[1].age_s == 81);
    CHECK(c.sessions[0].agent[0] == 0);  // no `agent` (older companion): empty, the page names none
    cJSON_Delete(j);

    // `agent`: which AI tool. Kept to 15 bytes, cut between characters; not a string: ignored.
    j = parse("{\"sessions\":[{\"id\":\"aaaaaaa1\",\"agent\":\"omp\",\"state\":\"question\"},"
              "{\"id\":\"aaaaaaa2\",\"agent\":\"Agent \\u00e9\\u00e9\\u00e9\\u00e9\\u00e9\",\"state\":\"working\"},"
              "{\"id\":\"aaaaaaa3\",\"agent\":7,\"state\":\"done\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == 3 && !strcmp(c.sessions[0].agent, "omp") && c.sessions[0].state == UI_CLAUDE_QUESTION);
    // "Agent " + five 2-byte "é" is 16 bytes: four fit in 15, the fifth isn't cut in half.
    CHECK(strlen(c.sessions[1].agent) == 14 && !strncmp(c.sessions[1].agent, "Agent \xc3\xa9", 8));
    CHECK(c.sessions[2].agent[0] == 0);
    cJSON_Delete(j);

    // No usage at all, null usage, an empty object: unknown, never 0 %.
    const char *none[] = {"{\"sessions\":[]}", "{\"usage\":null}", "{\"usage\":{}}", "{\"usage\":5}", "[]", "{}"};
    for (size_t i = 0; i < sizeof(none) / sizeof(none[0]); i++) {
        j = parse(none[i]);
        hub_parse_claude(j, &c);
        CHECK(!c.usage_known && !c.five_hour.known && !c.seven_day.known && c.age_s == -1 && c.n_sessions == 0);
        CHECK(c.five_hour.resets_in_s == -1 && c.seven_day.resets_in_s == -1);
        cJSON_Delete(j);
    }
    hub_parse_claude(NULL, &c);
    CHECK(!c.usage_known && c.n_sessions == 0);

    // One window alone; the other is not 0. Clamping, rounding, wrong types.
    j = parse("{\"usage\":{\"seven_day\":{\"pct\":150.2,\"resets_in_s\":-9},\"five_hour\":{\"pct\":\"42\"},\"age_s\":1e300}}");
    hub_parse_claude(j, &c);
    CHECK(c.usage_known && !c.five_hour.known && c.five_hour.pct == 0 && c.five_hour.resets_in_s == -1);
    CHECK(c.seven_day.known && c.seven_day.pct == 100 && c.seven_day.resets_in_s == 0 && c.age_s == 1000000000);
    cJSON_Delete(j);
    j = parse("{\"usage\":{\"five_hour\":{\"pct\":-3,\"resets_in_s\":null},\"seven_day\":{\"pct\":49.6},\"age_s\":\"x\"}}");
    hub_parse_claude(j, &c);
    CHECK(c.five_hour.known && c.five_hour.pct == 0 && c.five_hour.resets_in_s == -1);
    CHECK(c.seven_day.known && c.seven_day.pct == 50 && c.age_s == -1);
    cJSON_Delete(j);
    j = parse("{\"usage\":{\"five_hour\":{\"pct\":0}}}");  // a real 0 % is known
    hub_parse_claude(j, &c);
    CHECK(c.usage_known && c.five_hour.known && c.five_hour.pct == 0 && !c.seven_day.known);
    CHECK(!c.model_week.known && c.model_label[0] == 0 && c.model_week.resets_in_s == -1);
    cJSON_Delete(j);

    // `seven_day_model`: a weekly limit on one model, shown under its label.
    j = parse("{\"usage\":{\"seven_day_model\":{\"label\":\"Fable\",\"pct\":12.6,\"resets_in_s\":3600}}}");
    hub_parse_claude(j, &c);
    CHECK(c.usage_known && c.model_week.known && c.model_week.pct == 13 && c.model_week.resets_in_s == 3600);
    CHECK(!strcmp(c.model_label, "Fable") && !c.five_hour.known);
    cJSON_Delete(j);
    // Without a label it isn't shown (nothing to call it); a label cut to 15 bytes.
    j = parse("{\"usage\":{\"seven_day_model\":{\"pct\":50}}}");
    hub_parse_claude(j, &c);
    CHECK(!c.usage_known && !c.model_week.known && c.model_label[0] == 0);
    cJSON_Delete(j);
    // A label but no usable pct: nothing to show, and no stray name left behind.
    j = parse("{\"usage\":{\"seven_day_model\":{\"label\":\"Fable\",\"pct\":\"3\"}}}");
    hub_parse_claude(j, &c);
    CHECK(!c.usage_known && !c.model_week.known && c.model_label[0] == 0);
    cJSON_Delete(j);
    j = parse("{\"usage\":{\"seven_day_model\":{\"label\":\"A-very-long-model-name\",\"pct\":200}}}");
    hub_parse_claude(j, &c);
    CHECK(strlen(c.model_label) == 15 && c.model_week.pct == 100 && c.model_week.resets_in_s == -1);
    cJSON_Delete(j);

    // Sessions: unknown or missing states skipped, at most four, long strings cut, bad numbers.
    j = parse("{\"sessions\":[{\"id\":\"a\",\"state\":\"thinking\"},{\"id\":\"b\"},{\"state\":7},"
              "{\"id\":\"0123456789abcdef\",\"project\":\"a-really-long-project-directory-name-here\",\"state\":\"input\","
              "\"detail\":\"mcp__server__a_very_long_tool_name\",\"age_s\":-5},"
              "{\"state\":\"done\",\"age_s\":1e400},{\"state\":\"working\",\"project\":5},{\"state\":\"permission\"},"
              "{\"state\":\"working\",\"id\":\"fifth\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == UI_CLAUDE_SESSIONS);
    // An id too long to keep whole is dropped, not cut: the board names it back in show:<id>.
    CHECK(c.sessions[0].state == UI_CLAUDE_INPUT && c.sessions[0].id[0] == 0 && c.sessions[0].age_s == 0);
    CHECK(strlen(c.sessions[0].project) == 31 && strlen(c.sessions[0].detail) == 23);
    CHECK(c.sessions[1].state == UI_CLAUDE_DONE && c.sessions[1].id[0] == 0 && c.sessions[1].age_s == -1);  // 1e400 is inf
    CHECK(c.sessions[2].state == UI_CLAUDE_WORKING && c.sessions[2].project[0] == 0);
    CHECK(c.sessions[3].state == UI_CLAUDE_PERMISSION && c.sessions[3].detail[0] == 0);
    cJSON_Delete(j);
    // A question (newer state, appended): parsed; its detail is kept as sent, the UI ignores it.
    j = parse("{\"sessions\":[{\"id\":\"3f2a91c0\",\"project\":\"bureau\",\"state\":\"question\",\"age_s\":4},"
              "{\"state\":\"Question\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == 1 && c.sessions[0].state == UI_CLAUDE_QUESTION && c.sessions[0].age_s == 4);
    cJSON_Delete(j);
    j = parse("{\"sessions\":{\"state\":\"working\"}}");  // not an array
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == 0);
    cJSON_Delete(j);
    // Control characters and invalid UTF-8 in a project name.
    j = parse("{\"sessions\":[{\"state\":\"working\",\"project\":\"a\\u0007b\xff\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == 1 && !strcmp(c.sessions[0].project, "a b?"));
    cJSON_Delete(j);

    j = parse("[\"claude\",\"github\"]");
    CHECK(hub_parse_caps(j) == (CAP_CLAUDE | CAP_GITHUB));
    cJSON_Delete(j);
}

// The pace forecast, the token totals and "can_show": all optional, none ever drawn as 0.
static void test_claude_extras(void)
{
    static ui_claude_t c;
    // Without any of them (the PROTOCOL.md example above): unknown, not zero.
    cJSON *j = parse("{\"usage\":{\"five_hour\":{\"pct\":42,\"resets_in_s\":7200}},\"sessions\":[{\"state\":\"working\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.five_hour.eta_s == -1 && !c.five_hour.lasts && !c.tokens_known && c.n_models == 0 && !c.sessions[0].can_show);
    CHECK(c.seven_day.eta_s == -1 && !c.seven_day.known);
    cJSON_Delete(j);

    // Pace: a time to 100 %, or "lasts"; the first wins when both come; junk is ignored.
    j = parse("{\"usage\":{\"five_hour\":{\"pct\":62,\"resets_in_s\":5400,\"eta_s\":3100},"
              "\"seven_day\":{\"pct\":18,\"resets_in_s\":400000,\"lasts\":true}}}");
    hub_parse_claude(j, &c);
    CHECK(c.five_hour.eta_s == 3100 && !c.five_hour.lasts && c.seven_day.eta_s == -1 && c.seven_day.lasts);
    cJSON_Delete(j);
    j = parse("{\"usage\":{\"five_hour\":{\"pct\":62,\"eta_s\":0,\"lasts\":true},"
              "\"seven_day\":{\"pct\":18,\"eta_s\":-5,\"lasts\":\"yes\"}}}");
    hub_parse_claude(j, &c);
    CHECK(c.five_hour.eta_s == 0 && !c.five_hour.lasts);
    CHECK(c.seven_day.eta_s == -1 && !c.seven_day.lasts);
    cJSON_Delete(j);
    j = parse("{\"usage\":{\"five_hour\":{\"eta_s\":600,\"lasts\":true}}}");  // no pct: the window is unknown
    hub_parse_claude(j, &c);
    CHECK(!c.five_hour.known && c.five_hour.eta_s == -1 && !c.five_hour.lasts);
    cJSON_Delete(j);

    // Tokens: 7 days, oldest first; counts past 2^31 are fine.
    j = parse("{\"tokens\":{\"days\":[1,2,3,4,5,4800000000,0],\"models\":["
              "{\"name\":\"Opus 4.5\",\"tokens\":6720000},{\"name\":\"Sonnet 4.5\",\"tokens\":2100000},"
              "{\"name\":\"Haiku 4.5\",\"tokens\":1},{\"name\":\"fourth\",\"tokens\":9}]}}");
    hub_parse_claude(j, &c);
    CHECK(c.tokens_known && c.token_days[0] == 1 && c.token_days[5] == 4800000000LL && c.token_days[6] == 0);
    CHECK(c.n_models == 3 && !strcmp(c.models[0].name, "Opus 4.5") && c.models[0].tokens == 6720000);
    CHECK(!strcmp(c.models[2].name, "Haiku 4.5") && c.models[2].tokens == 1);
    cJSON_Delete(j);
    // Not exactly 7 numbers, or one that isn't: no tokens at all, not a partial chart.
    const char *bad_days[] = {"[1,2,3,4,5,6]", "[1,2,3,4,5,6,7,8]", "[1,2,3,4,5,6,\"7\"]", "[1,2,3,4,5,6,null]",
                              "[1,2,3,4,5,6,1e400]", "{}", "7", "[]", "[1,2,3,4,5,6,true]"};
    for (size_t i = 0; i < sizeof(bad_days) / sizeof(bad_days[0]); i++) {
        char text[96];
        snprintf(text, sizeof(text), "{\"tokens\":{\"days\":%s}}", bad_days[i]);
        j = parse(text);
        hub_parse_claude(j, &c);
        CHECK(!c.tokens_known && c.n_models == 0);
        cJSON_Delete(j);
    }
    // Negative and huge counts are clamped; bad models are skipped; a name is cut to 15 bytes.
    j = parse("{\"tokens\":{\"days\":[-5,1e300,3,4,5,6,7],\"models\":[{\"name\":\"\",\"tokens\":1},"
              "{\"name\":\"x\"},{\"tokens\":4},{\"name\":7,\"tokens\":1},{\"name\":\"é\\u0007éééééééééééééééé\",\"tokens\":-3},"
              "{\"name\":\"ok\",\"tokens\":\"3\"}]}}");
    hub_parse_claude(j, &c);
    CHECK(c.tokens_known && c.token_days[0] == 0 && c.token_days[1] == 10000000000000LL && c.token_days[2] == 3);
    CHECK(c.n_models == 1 && strlen(c.models[0].name) <= 15 && c.models[0].tokens == 0);
    cJSON_Delete(j);
    j = parse("{\"tokens\":{\"days\":[1,2,3,4,5,6,7],\"models\":\"Opus\"}}");
    hub_parse_claude(j, &c);
    CHECK(c.tokens_known && c.n_models == 0);
    cJSON_Delete(j);
    // Tokens gone from the next message: gone from the model (the parser zeroes the struct).
    j = parse("{\"sessions\":[]}");
    hub_parse_claude(j, &c);
    CHECK(!c.tokens_known && c.token_days[1] == 0);
    cJSON_Delete(j);

    // can_show: only a real true.
    j = parse("{\"sessions\":[{\"id\":\"a1\",\"state\":\"working\",\"can_show\":true},{\"id\":\"a2\",\"state\":\"done\",\"can_show\":false},"
              "{\"id\":\"a3\",\"state\":\"done\",\"can_show\":1},{\"id\":\"a4\",\"state\":\"done\",\"can_show\":\"true\"},{\"state\":\"done\"}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == UI_CLAUDE_SESSIONS && c.sessions[0].can_show && !c.sessions[1].can_show);
    CHECK(!c.sessions[2].can_show && !c.sessions[3].can_show);
    cJSON_Delete(j);
    // Show names the id back: with no id, or one the board could not keep whole, the row stays
    // without Show. 8 bytes fit id[9]; 9 don't; an invalid byte would come back changed.
    j = parse("{\"sessions\":[{\"id\":\"3f2a91c0\",\"state\":\"working\",\"can_show\":true},"
              "{\"id\":\"3f2a91c0e\",\"state\":\"working\",\"project\":\"p\",\"can_show\":true},"
              "{\"id\":\"ab\\u0007c\",\"state\":\"done\",\"can_show\":true},"
              "{\"state\":\"done\",\"can_show\":true}]}");
    hub_parse_claude(j, &c);
    CHECK(c.n_sessions == 4 && c.sessions[0].can_show && !strcmp(c.sessions[0].id, "3f2a91c0"));
    CHECK(!c.sessions[1].can_show && c.sessions[1].id[0] == 0 && !strcmp(c.sessions[1].project, "p"));
    CHECK(!c.sessions[2].can_show && c.sessions[2].id[0] == 0);
    CHECK(!c.sessions[3].can_show && c.sessions[3].id[0] == 0);
    cJSON_Delete(j);

    // Fuzz: well-formed shapes with odd values.
    static const char *val[] = {"0", "1", "-1", "1e400", "-1e400", "4800000000", "1e300", "null", "true", "\"x\"", "[]", "{}", "9223372036854775807"};
    const int nv = (int)(sizeof(val) / sizeof(val[0]));
    char text[600];
    for (int iter = 0; iter < 20000; iter++) {
        const char *v[10];
        for (int k = 0; k < 10; k++) v[k] = val[rand() % nv];
        int n = snprintf(text, sizeof(text),
                         "{\"usage\":{\"five_hour\":{\"pct\":5,\"eta_s\":%s,\"lasts\":%s}},"
                         "\"tokens\":{\"days\":[%s,%s,%s,%s,%s,%s,%s],\"models\":[{\"name\":\"m\",\"tokens\":%s}]}}",
                         v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9]);
        j = cJSON_ParseWithLength(text, (size_t)n);
        if (!j) continue;
        hub_parse_claude(j, &c);
        CHECK(c.five_hour.eta_s >= -1 && !(c.five_hour.eta_s >= 0 && c.five_hour.lasts));
        if (c.tokens_known) {
            for (int k = 0; k < UI_CLAUDE_DAYS; k++) CHECK(c.token_days[k] >= 0 && c.token_days[k] <= 10000000000000LL);
        }
        for (int k = 0; k < c.n_models; k++) CHECK(c.models[k].tokens >= 0 && c.models[k].tokens <= 10000000000000LL);
        cJSON_Delete(j);
    }
}

// A valid claude message with random values swapped in, so the parser sees deep, well-formed
// structures (the fragment fuzz above rarely builds usage.five_hour.pct).
static void claude_fuzz(void)
{
    static const char *val[] = {"0", "42", "100", "101", "-1", "1e400", "-1e400", "2147483648", "null", "true",
                                "\"x\"", "[]", "{}", "\"\\u0000\"", "\"\xff\xfe\"", "\"permission\"", "\"input\"",
                                "\"done\"", "\"working\"", "\"question\"", "\"0123456789abcdef0123456789abcdef0123456789\"", "{\"pct\":5}"};
    const int nv = (int)(sizeof(val) / sizeof(val[0]));
    char text[1024];
    static ui_claude_t c;
    int parsed = 0;
    for (int iter = 0; iter < 50000; iter++) {
        const char *v[12];
        for (int k = 0; k < 12; k++) v[k] = val[rand() % nv];
        int n = snprintf(text, sizeof(text),
                         "{\"usage\":{\"five_hour\":{\"pct\":%s,\"resets_in_s\":%s},\"seven_day\":%s,\"age_s\":%s},"
                         "\"sessions\":[{\"id\":%s,\"project\":%s,\"state\":%s,\"detail\":%s,\"age_s\":%s},"
                         "{\"state\":%s},%s,{\"state\":\"working\",\"age_s\":%s}]}",
                         v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]);
        cJSON *j = cJSON_ParseWithLength(text, (size_t)n);
        if (!j) continue;
        parsed++;
        hub_parse_claude(j, &c);
        CHECK(c.n_sessions >= 1 && c.n_sessions <= UI_CLAUDE_SESSIONS);  // the last one is always valid
        for (int i = 0; i < c.n_sessions; i++) {
            CHECK(c.sessions[i].state >= UI_CLAUDE_WORKING && c.sessions[i].state < UI_CLAUDE_STATE_COUNT);
            CHECK(c.sessions[i].age_s >= -1 && strlen(c.sessions[i].id) < 9 && strlen(c.sessions[i].project) < 32);
        }
        CHECK(!c.five_hour.known || (c.five_hour.pct >= 0 && c.five_hour.pct <= 100 && c.five_hour.resets_in_s >= -1));
        CHECK(!c.seven_day.known || (c.seven_day.pct >= 0 && c.seven_day.pct <= 100));
        CHECK(c.five_hour.known || c.five_hour.resets_in_s == -1);
        cJSON_Delete(j);
    }
    CHECK(parsed > 1000);
}

// Random JSON-ish input through every parser, under ASan/UBSan.
static void fuzz(void)
{
    static const char *frag[] = {"{", "}", "[", "]", ",", ":", "\"title\"", "\"lines\"", "\"id\"", "\"minutes\"",
                                 "\"weeks\"", "\"events\"", "\"date\"", "\"accent\"", "\"#12ab3F\"", "1e400", "-1e400",
                                 "null", "true", "\"\\u0000\"", "\"\xff\xfe\"", "\"2026-12-1\"", "\"lights\"",
                                 "\"brightness\"", "2147483648", "-2147483649", "\"ci\"", "\"sites\"", "\"shortcuts\"",
                                 "\"usage\"", "\"five_hour\"", "\"seven_day\"", "\"pct\"", "\"resets_in_s\"",
                                 "\"sessions\"", "\"state\"", "\"permission\"", "\"working\"", "\"project\"",
                                 "\"detail\"", "\"age_s\"", "\"can_seek\"", "\"can_volume\"", "\"volume\"",
                                 "\"ok\"", "\"kind\"", "\"error\"", "\"media\"", "\"shortcut\"", "\"up\"",
                                 "\"down\"", "\"error\"", "false", "\"repos\"", "\"prs\"", "\"labels\"",
                                 "\"firmware\"", "\"latest\"", "\"name\"", "\"r0:41\"", "\"review\"", "\"used\"",
                                 "\"github\"", "\"triage\"", "\"branch_name\"", "\"shuffle\"", "\"repeat\"", "\"all\"",
                                 "\"online\"", "\"latency_ms\"", "\"hist\"", "\"last_drop\"", "\"speed\"", "\"today_mb\"",
                                 "\"muted\"", "\"on\"", "\"test\"", "\"shows\"", "\"mic\""};
    char text[512];
    srand(1);
    int parsed = 0;
    for (int iter = 0; iter < 200000; iter++) {
        size_t n = 0;
        int parts = 1 + rand() % 40;
        for (int p = 0; p < parts; p++) {
            const char *f = frag[rand() % (sizeof(frag) / sizeof(frag[0]))];
            size_t k = strlen(f);
            if (n + k + 8 >= sizeof(text)) break;
            memcpy(text + n, f, k);
            n += k;
            // 0 bytes too, between tokens and inside strings: a frame is bytes with a length.
            int zero = rand() % 12;
            if (zero == 0) text[n++] = 0;
            else if (zero == 1) n += (size_t)sprintf(text + n, "\"a%c[\"", 0);
        }
        text[n] = 0;
        if (!hub_json_depth_ok(text, n, HUB_JSON_MAX_DEPTH)) continue;
        cJSON *j = cJSON_ParseWithLength(text, n);
        if (!j) continue;
        parsed++;
        CHECK(json_depth(j) <= HUB_JSON_MAX_DEPTH);  // measured on the tree, not by the check that let it in
        static char t1[HUB_MEDIA_TEXT_LEN], t2[HUB_MEDIA_TEXT_LEN];
        static ui_transit_t tr;
        static ui_github_t gh;
        static ui_claude_t cl;
        ui_media_t m; ui_stats_t st; ui_light_t l[UI_MAX_LIGHTS]; ui_countdown_t e[UI_MAX_COUNTDOWNS];
        ui_site_t s[UI_MAX_SITES]; ui_shortcut_t sc[UI_MAX_SHORTCUTS];
        hub_parse_media(j, &m, t1, t2);
        hub_parse_stats(j, &st);
        hub_parse_transit(j, &tr);
        hub_parse_github(j, &gh);
        CHECK(gh.n_repos >= 0 && gh.n_repos <= UI_GH_TILES && gh.actions_used >= -1 && gh.actions_included >= -1);
        for (int k = 0; k < gh.n_repos; k++) {
            const ui_gh_repo_t *rr = &gh.repos[k];
            CHECK(rr->id[0] && strlen(rr->id) < UI_GH_ID_LEN && strlen(rr->name) < sizeof(rr->name));
            CHECK(rr->n_prs >= 0 && rr->n_prs <= UI_GH_PRS && rr->prs_need_you >= -1 && rr->issues_for_you >= -1);
            for (int q = 0; q < rr->n_prs; q++) CHECK(rr->prs[q].id[0] && strlen(rr->prs[q].id) < UI_GH_PR_ID && rr->prs[q].age_s >= -1);
        }
        hub_parse_claude(j, &cl);
        CHECK(cl.n_sessions >= 0 && cl.n_sessions <= UI_CLAUDE_SESSIONS);
        CHECK(!cl.five_hour.known || (cl.five_hour.pct >= 0 && cl.five_hour.pct <= 100));
        CHECK(cl.usage_known == (cl.five_hour.known || cl.seven_day.known));
        int nl = hub_parse_lights(j, l);
        CHECK(nl <= UI_MAX_LIGHTS);
        for (int k = 0; k < nl; k++) CHECK(l[k].brightness == -1 || (l[k].brightness >= 1 && l[k].brightness <= 100));
        CHECK(hub_parse_countdowns(j, e) <= UI_MAX_COUNTDOWNS);
        int ns = hub_parse_sites(j, s);
        CHECK(ns <= UI_MAX_SITES);
        for (int k = 0; k < ns; k++) CHECK(s[k].state >= UI_SITE_UP && s[k].state <= UI_SITE_ERROR && s[k].up == (s[k].state == UI_SITE_UP));
        CHECK(m.volume >= -1 && m.volume <= 100);
        CHECK(m.shuffle >= -1 && m.shuffle <= 1 && m.repeat >= -1 && m.repeat < UI_REPEAT_COUNT);
        ui_internet_t net;
        bool lit;
        hub_parse_internet(j, &net);
        hub_parse_display(j, &lit);
        hub_parse_mic(j);
        CHECK(net.n_hist >= 0 && net.n_hist <= UI_NET_SAMPLES && net.latency_ms >= -1 && net.latency_ms <= 60000);
        CHECK(net.loss_pct >= -1 && net.loss_pct <= 100 && net.today_mb >= -1 && net.drop_ago_s >= -1);
        for (int k = 0; k < net.n_hist; k++) CHECK(net.hist[k] >= -1 && net.hist[k] <= 30000);
        ui_action_result_t ar;
        if (hub_parse_action_result(j, &ar)) CHECK(ar.id[0] && ar.kind >= UI_ACT_SHORTCUT && ar.kind <= UI_ACT_INTERNET && (!ar.ok || !ar.error[0]));
        else CHECK(ar.id[0] == 0);
        hub_hello_t hh;
        hub_parse_hello(j, &hh);
        CHECK(strlen(hh.computer) < HUB_COMPUTER_LEN);
        CHECK(hub_parse_shortcuts(j, sc) <= UI_MAX_SHORTCUTS);
        hub_parse_caps(j);
        cJSON_Delete(j);
    }
    CHECK(parsed > 100);
    depth_fuzz();
    claude_fuzz();
    // Random bytes as art frames.
    static uint8_t art[64];
    for (int iter = 0; iter < 100000; iter++) {
        size_t len = (size_t)(rand() % (int)sizeof(art));
        for (size_t i = 0; i < len; i++) art[i] = (uint8_t)rand();
        if (rand() & 1) memcpy(art, "BA\x01\x01", len < 4 ? len : 4);
        int w, h;
        hub_art_t r = hub_art_check(art, len, &w, &h);
        if (r == HUB_ART_SET) CHECK(w > 0 && h > 0 && w <= HUB_ART_MAX_SIDE && h <= HUB_ART_MAX_SIDE && len == 8 + (size_t)w * h * 2);
    }
}

// The computer's monitor, microphone and connection.
static void test_the_computer_itself(void)
{
    bool on;
    cJSON *j = parse("{\"on\":true}");
    CHECK(hub_parse_display(j, &on) && on);
    cJSON_Delete(j);
    j = parse("{\"on\":false}");
    CHECK(hub_parse_display(j, &on) && !on);
    cJSON_Delete(j);
    j = parse("{\"on\":0}");
    CHECK(!hub_parse_display(j, &on));  // never goes dark on a guess
    cJSON_Delete(j);
    CHECK(!hub_parse_display(NULL, &on));

    j = parse("{\"muted\":true}");
    CHECK(hub_parse_mic(j) == UI_MIC_MUTED);
    cJSON_Delete(j);
    j = parse("{\"muted\":false}");
    CHECK(hub_parse_mic(j) == UI_MIC_LIVE);
    cJSON_Delete(j);
    j = parse("{\"muted\":\"yes\"}");
    CHECK(hub_parse_mic(j) == UI_MIC_UNKNOWN && hub_parse_mic(NULL) == UI_MIC_UNKNOWN);
    cJSON_Delete(j);

    ui_shortcut_t sc[UI_MAX_SHORTCUTS];
    j = parse("{\"shortcuts\":[{\"id\":\"a\",\"shows\":\"mic\"},{\"id\":\"b\",\"shows\":\"camera\"},{\"id\":\"c\"}]}");
    CHECK(hub_parse_shortcuts(j, sc) == 3 && sc[0].shows_mic && !sc[1].shows_mic && !sc[2].shows_mic);
    cJSON_Delete(j);
    j = parse("[\"display\",\"internet\"]");
    CHECK(hub_parse_caps(j) == (CAP_DISPLAY | CAP_INTERNET));
    cJSON_Delete(j);

    ui_internet_t n;
    j = parse("{\"online\":true,\"latency_ms\":12.5,\"jitter_ms\":1.8,\"loss_pct\":1.7,\"hist\":[12,null,0,99999,\"x\"],"
              "\"since_s\":60,\"last_drop\":{\"ago_s\":90,\"for_s\":5},\"today_mb\":8.5,\"month_mb\":0,"
              "\"speed\":{\"down_mbps\":486.2,\"up_mbps\":52.7,\"ping_ms\":9.8,\"age_s\":30},\"test\":\"running\"}");
    hub_parse_internet(j, &n);
    CHECK(n.online == 1 && n.latency_ms == 13 && n.jitter_ms > 1.7f && n.loss_pct > 1.6f && n.since_s == 60);
    CHECK(n.n_hist == 5 && n.hist[0] == 12 && n.hist[1] == -1 && n.hist[2] == 0 && n.hist[3] == 30000 && n.hist[4] == -1);
    CHECK(n.has_drop && n.drop_ago_s == 90 && n.drop_for_s == 5 && n.today_mb == 8.5f && n.month_mb == 0);
    CHECK(n.has_speed && n.down_mbps > 486 && n.up_mbps > 52 && n.ping_ms > 9 && n.speed_age_s == 30);
    CHECK(n.test == UI_NET_TEST_RUNNING);
    cJSON_Delete(j);
    // Nothing known: unknown everywhere, never 0.
    const char *none[] = {"{}", "[]", "{\"online\":null,\"hist\":{},\"last_drop\":null,\"speed\":{},\"test\":\"soon\"}",
                          "{\"online\":1,\"latency_ms\":\"12\",\"hist\":7,\"last_drop\":[],\"speed\":5,\"test\":true}"};
    for (size_t i = 0; i < sizeof(none) / sizeof(none[0]); i++) {
        j = parse(none[i]);
        hub_parse_internet(j, &n);
        CHECK(n.online == -1 && n.latency_ms == -1 && n.jitter_ms == -1 && n.loss_pct == -1 && n.n_hist == 0);
        CHECK(n.since_s == -1 && !n.has_drop && n.today_mb == -1 && n.month_mb == -1 && !n.has_speed);
        CHECK(n.speed_age_s == -1 && n.test == UI_NET_TEST_NONE);
        cJSON_Delete(j);
    }
    // A longer list than the board keeps: the first 60 (the companion never sends more).
    char text[1024] = "{\"hist\":[";
    for (int i = 0; i < 80; i++) sprintf(text + strlen(text), "%s%d", i ? "," : "", i);
    strcat(text, "]}");
    j = parse(text);
    hub_parse_internet(j, &n);
    CHECK(n.n_hist == UI_NET_SAMPLES && n.hist[59] == 59);
    cJSON_Delete(j);
}

static void test_sites_state(void)
{
    ui_site_t s[UI_MAX_SITES];
    // The PROTOCOL.md example: state wins, `up` kept for old boards.
    cJSON *j = parse("{\"sites\":[{\"name\":\"A\",\"up\":true,\"state\":\"up\",\"ms\":182},"
                     "{\"name\":\"B\",\"up\":false,\"state\":\"down\",\"ms\":40},"
                     "{\"name\":\"C\",\"up\":false,\"state\":\"error\",\"ms\":10004},"
                     "{\"name\":\"D\",\"up\":true},{\"name\":\"E\",\"up\":false},"
                     "{\"name\":\"F\",\"up\":false,\"state\":\"maintenance\"}]}");
    int n = hub_parse_sites(j, s);
    CHECK(n == 6);
    CHECK(s[0].state == UI_SITE_UP && s[0].up && s[0].ms == 182);
    CHECK(s[1].state == UI_SITE_DOWN && !s[1].up);
    CHECK(s[2].state == UI_SITE_ERROR && !s[2].up && s[2].ms == 10004);
    CHECK(s[3].state == UI_SITE_UP && s[3].up);       // an older companion: from `up`
    CHECK(s[4].state == UI_SITE_DOWN && !s[4].up);
    CHECK(s[5].state == UI_SITE_DOWN);                 // an unknown state falls back to `up`
    cJSON_Delete(j);
    // `state` contradicting `up`: state wins (and `up` follows it).
    j = parse("{\"sites\":[{\"name\":\"A\",\"up\":true,\"state\":\"error\"},{\"name\":\"B\",\"state\":\"up\"},"
              "{\"name\":\"C\",\"state\":5,\"up\":true}]}");
    n = hub_parse_sites(j, s);
    CHECK(n == 3 && s[0].state == UI_SITE_ERROR && !s[0].up && s[1].state == UI_SITE_UP && s[1].up);
    CHECK(s[2].state == UI_SITE_UP);  // state of the wrong type: ignored
    cJSON_Delete(j);
}

static void test_action_result(void)
{
    ui_action_result_t r;
    cJSON *j = parse("{\"id\":\"vscode\",\"kind\":\"shortcut\",\"ok\":true}");
    CHECK(hub_parse_action_result(j, &r) && r.kind == UI_ACT_SHORTCUT && r.ok && !strcmp(r.id, "vscode") && !r.error[0]);
    cJSON_Delete(j);
    j = parse("{\"id\":\"seek:73\",\"kind\":\"media\",\"ok\":false,\"error\":\"not supported\"}");
    CHECK(hub_parse_action_result(j, &r) && r.kind == UI_ACT_MEDIA && !r.ok && !strcmp(r.id, "seek:73"));
    CHECK(!strcmp(r.error, "not supported"));
    cJSON_Delete(j);
    j = parse("{\"id\":\"desk:toggle\",\"kind\":\"light\",\"ok\":true,\"error\":\"ignored when ok\"}");
    CHECK(hub_parse_action_result(j, &r) && r.kind == UI_ACT_LIGHT && r.ok && !r.error[0]);
    cJSON_Delete(j);
    j = parse("{\"id\":\"show:3f2a91c0\",\"kind\":\"agent\",\"ok\":false,\"error\":\"not found\"}");
    CHECK(hub_parse_action_result(j, &r) && r.kind == UI_ACT_AGENT && !r.ok && !strcmp(r.id, "show:3f2a91c0") && !strcmp(r.error, "not found"));
    CHECK(strlen("show:3f2a91c0") < UI_ACT_ID_LEN);
    cJSON_Delete(j);
    j = parse("{\"id\":\"speedtest\",\"kind\":\"internet\",\"ok\":false,\"error\":\"too soon\"}");
    CHECK(hub_parse_action_result(j, &r) && r.kind == UI_ACT_INTERNET && !r.ok && !strcmp(r.error, "too soon"));
    cJSON_Delete(j);
    // Rejected: no id, empty id, ok not a boolean, unknown kind, wrong types, not an object.
    const char *bad[] = {"{\"kind\":\"shortcut\",\"ok\":true}", "{\"id\":\"\",\"kind\":\"shortcut\",\"ok\":true}",
                         "{\"id\":\"x\",\"kind\":\"shortcut\",\"ok\":1}", "{\"id\":\"x\",\"kind\":\"shortcut\"}",
                         "{\"id\":\"x\",\"kind\":\"alert\",\"ok\":true}", "{\"id\":7,\"kind\":\"shortcut\",\"ok\":true}",
                         "{\"id\":\"x\",\"kind\":[],\"ok\":true}", "[]", "{}"};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        j = parse(bad[i]);
        CHECK(!hub_parse_action_result(j, &r) && r.id[0] == 0);
        cJSON_Delete(j);
    }
    CHECK(!hub_parse_action_result(NULL, &r));
    // An id that doesn't fit could only match a different, shorter id: dropped.
    char big[200];
    snprintf(big, sizeof(big), "{\"id\":\"%0*d\",\"kind\":\"shortcut\",\"ok\":true}", UI_ACT_ID_LEN, 7);
    j = parse(big);
    CHECK(!hub_parse_action_result(j, &r));
    cJSON_Delete(j);
    snprintf(big, sizeof(big), "{\"id\":\"%0*d\",\"kind\":\"shortcut\",\"ok\":true}", UI_ACT_ID_LEN - 1, 7);
    j = parse(big);
    CHECK(hub_parse_action_result(j, &r) && strlen(r.id) == UI_ACT_ID_LEN - 1);
    cJSON_Delete(j);
    // A long or broken error is cut to 40 bytes between characters; control characters go.
    j = parse("{\"id\":\"x\",\"kind\":\"shortcut\",\"ok\":false,"
              "\"error\":\"ééééééééééééééééééééééééé\\u0007\"}");
    CHECK(hub_parse_action_result(j, &r) && !r.ok && strlen(r.error) == 40);
    cJSON_Delete(j);
    j = parse("{\"id\":\"x\",\"kind\":\"media\",\"ok\":false,\"error\":\"a\\tb\"}");
    CHECK(hub_parse_action_result(j, &r) && !strcmp(r.error, "a b"));
    cJSON_Delete(j);
    j = parse("{\"id\":\"x\",\"kind\":\"media\",\"ok\":false,\"error\":3}");
    CHECK(hub_parse_action_result(j, &r) && !r.error[0]);
    cJSON_Delete(j);
}

static void test_diag(void)
{
    CHECK(!strcmp(hub_reset_reason_name(1), "poweron") && !strcmp(hub_reset_reason_name(4), "panic"));
    CHECK(!strcmp(hub_reset_reason_name(15), "cpu_lockup") && !strcmp(hub_reset_reason_name(0), "unknown"));
    CHECK(!strcmp(hub_reset_reason_name(16), "unknown") && !strcmp(hub_reset_reason_name(-1), "unknown"));
    hub_diag_t d = {.firmware = "0.1.0", .uptime_s = 3600, .internal_free = 61234, .internal_min_free = 40000,
                    .internal_largest = 30000, .psram_free = 7000000, .psram_min_free = 6500000,
                    .lv_objects = 812, .rssi = -58, .reset_reason = 1, .stack_free = 2100};
    cJSON *data = cJSON_CreateObject();
    hub_diag_fill(data, &d);
    char *text = cJSON_PrintUnformatted(data);
    CHECK(!strcmp(text, "{\"firmware\":\"0.1.0\",\"uptime_s\":3600,\"heap\":{\"internal_free\":61234,"
                        "\"internal_min_free\":40000,\"internal_largest\":30000,\"psram_free\":7000000,"
                        "\"psram_min_free\":6500000},\"httpd_stack_free\":2100,\"lv_objects\":812,\"rssi\":-58,"
                        "\"reset_reason\":\"poweron\"}"));
    CHECK(hub_json_depth_ok(text, strlen(text), HUB_JSON_MAX_DEPTH));
    free(text);
    cJSON_Delete(data);
    // Unknowns are left out, never sent as 0; big numbers stay exact.
    d = (hub_diag_t){.firmware = NULL, .uptime_s = 4000000000u, .psram_free = 8388608, .lv_objects = -1,
                     .rssi = 0, .reset_reason = 99, .stack_free = -1};
    data = cJSON_CreateObject();
    hub_diag_fill(data, &d);
    CHECK(!cJSON_GetObjectItem(data, "lv_objects") && !cJSON_GetObjectItem(data, "rssi"));
    CHECK(!cJSON_GetObjectItem(data, "httpd_stack_free"));
    CHECK(!strcmp(cJSON_GetObjectItem(data, "firmware")->valuestring, ""));
    CHECK(cJSON_GetObjectItem(data, "uptime_s")->valuedouble == 4000000000.0);
    CHECK(cJSON_GetObjectItem(cJSON_GetObjectItem(data, "heap"), "psram_free")->valuedouble == 8388608.0);
    CHECK(!strcmp(cJSON_GetObjectItem(data, "reset_reason")->valuestring, "unknown"));
    cJSON_Delete(data);
}

static void test_hello(void)
{
    hub_hello_t h;
    cJSON *j = parse("{\"token\":\"t\",\"companion\":{\"name\":\"bureau\",\"computer\":\"DESKTOP-1\"},\"yield\":true}");
    hub_parse_hello(j, &h);
    CHECK(!strcmp(h.computer, "DESKTOP-1") && h.yield);
    cJSON_Delete(j);

    // Older companions: no computer, no yield. Junk types are ignored.
    j = parse("{\"token\":\"t\",\"companion\":{\"name\":\"bureau\"}}");
    hub_parse_hello(j, &h);
    CHECK(h.computer[0] == 0 && !h.yield);
    cJSON_Delete(j);
    j = parse("{\"companion\":{\"computer\":42},\"yield\":1}");
    hub_parse_hello(j, &h);
    CHECK(h.computer[0] == 0 && !h.yield);  // only a real true yields
    cJSON_Delete(j);
    hub_parse_hello(NULL, &h);
    CHECK(h.computer[0] == 0 && !h.yield);

    // A long name is cut on a UTF-8 boundary and always terminated.
    j = parse("{\"companion\":{\"computer\":\"ééééééééééééééééééééééééééééééé\"}}");
    hub_parse_hello(j, &h);
    CHECK(strlen(h.computer) < HUB_COMPUTER_LEN && strlen(h.computer) % 2 == 0);
    cJSON_Delete(j);

    // Newest wins, except a yielding newcomer while the one in place still talks.
    hub_hello_t fresh = {0}, yielding = {.yield = true};
    CHECK(!hub_hello_must_wait(&fresh, false, true));
    CHECK(hub_hello_must_wait(&yielding, false, true));
    CHECK(!hub_hello_must_wait(&yielding, false, false));  // the other went quiet: take over
    CHECK(!hub_hello_must_wait(&yielding, true, true));    // its own socket says hello again
}

// A token check that says what it is told, and counts how often it was asked.
static int s_token_calls;
static bool token_says(void *ctx)
{
    s_token_calls++;
    return *(bool *)ctx;
}

// One request, as the web server reads it.
static hub_gate_t gate(hub_route_kind_t kind, const char *origin, const char *host, bool host_ok, bool paired,
                       bool token, bool tls, bool plain_ok, bool enabled)
{
    hub_gate_in_t in = {.kind = kind, .tls = tls, .plain_ok = plain_ok, .origin = origin, .host = host,
                        .host_ok = host_ok, .paired = paired, .enabled = enabled};
    s_token_calls = 0;
    return hub_route_gate(&in, token_says, &token);
}

static void test_route_gate(void)
{
    // gate(kind, origin, host, host_ok, paired, token_ok, tls, plain_ok, enabled)
    // Debug pages. Off wins over everything, so they don't even say whether a token is right.
    CHECK(gate(HUB_ROUTE_DEBUG, "", "bureau.local", true, true, true, false, true, false).status == 403);
    CHECK(gate(HUB_ROUTE_DEBUG, "http://evil.example", "bureau.local", false, false, true, false, true, false).status == 403);
    CHECK(s_token_calls == 0);
    // On: the Host must be the board's (even without an Origin), and an Origin the same host.
    CHECK(gate(HUB_ROUTE_DEBUG, "", "evil.example", false, true, true, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_DEBUG, "http://evil.example", "bureau.local", true, true, true, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_DEBUG, "null", "bureau.local", true, true, true, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_DEBUG, "https://bureau.local", "bureau.local", true, true, true, false, true, true).status == 403);
    // Nobody paired: the menuconfig default token could be guessed by anyone.
    CHECK(gate(HUB_ROUTE_DEBUG, NULL, "10.0.0.5", true, false, true, false, true, true).status == 403);
    CHECK(s_token_calls == 0);
    // No Origin (the companion, curl) or the page's own: on to the token.
    CHECK(gate(HUB_ROUTE_DEBUG, NULL, "10.0.0.5", true, true, true, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_DEBUG, "", "10.0.0.5", true, true, true, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_DEBUG, "http://bureau.local", "bureau.local", true, true, true, false, true, true).status == 0);
    hub_gate_t g = gate(HUB_ROUTE_DEBUG, NULL, "10.0.0.5", true, true, false, false, true, true);
    CHECK(g.status == 401 && s_token_calls == 1 && strlen(g.why) > 0);

    // Updates: any Origin is a web page and is refused, even the board's own; the Host is not asked.
    CHECK(gate(HUB_ROUTE_UPDATE, "http://bureau.local", "bureau.local", true, true, true, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_UPDATE, "http://evil.example", "bureau.local", false, true, true, false, true, true).status == 403);
    CHECK(s_token_calls == 0);
    CHECK(gate(HUB_ROUTE_UPDATE, NULL, "10.0.0.5", true, false, true, false, true, true).status == 403);  // unpaired
    CHECK(s_token_calls == 0);
    CHECK(gate(HUB_ROUTE_UPDATE, NULL, "vpn-name.example", false, true, true, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_UPDATE, "", "10.0.0.5", true, true, true, true, true, true).status == 0);
    g = gate(HUB_ROUTE_UPDATE, NULL, "10.0.0.5", true, true, false, false, true, true);
    CHECK(g.status == 401 && s_token_calls == 1);

    // The WebSocket: no Origin is the companion (Host not asked, token is the session's); a page
    // must come from the board's own site with the board's Host.
    CHECK(gate(HUB_ROUTE_WS, NULL, "anything", false, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_WS, "", "10.0.0.5", true, false, false, true, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_WS, "http://bureau.local", "bureau.local", true, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_WS, "http://evil.example", "bureau.local", true, true, true, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_WS, "http://evil.example", "evil.example", false, true, true, false, true, true).status == 403);  // rebinding
    CHECK(gate(HUB_ROUTE_WS, "null", "bureau.local", true, true, true, false, true, true).status == 403);
    CHECK(s_token_calls == 0);

    // The shopping page: only the Host (421). Origin is not asked on a read; a command also needs
    // a page of the board's own site.
    CHECK(gate(HUB_ROUTE_PAGE, NULL, "bureau.local", true, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_PAGE, "http://evil.example", "bureau.local", true, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_PAGE, NULL, "evil.example", false, false, false, false, true, true).status == 421);
    CHECK(gate(HUB_ROUTE_PAGE_POST, NULL, "bureau.local", true, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_PAGE_POST, "http://bureau.local", "bureau.local", true, false, false, false, true, true).status == 0);
    CHECK(gate(HUB_ROUTE_PAGE_POST, "http://evil.example", "bureau.local", true, false, false, false, true, true).status == 403);
    CHECK(gate(HUB_ROUTE_PAGE_POST, "http://evil.example", "evil.example", false, false, false, false, true, true).status == 421);
    CHECK(s_token_calls == 0);

    // The route table can turn the plain listener off for a route, one place for all (phase 6):
    // refused there whatever else is right, and still served on the TLS listener.
    hub_route_kind_t kinds[] = {HUB_ROUTE_WS, HUB_ROUTE_UPDATE, HUB_ROUTE_DEBUG, HUB_ROUTE_PAGE, HUB_ROUTE_PAGE_POST};
    for (size_t i = 0; i < sizeof(kinds) / sizeof(kinds[0]); i++) {
        CHECK(gate(kinds[i], NULL, "10.0.0.5", true, true, true, false, false, true).status == 403);
        CHECK(s_token_calls == 0);
        CHECK(gate(kinds[i], NULL, "10.0.0.5", true, true, true, true, false, true).status == 0);
    }
    // A missing token check never lets a token route through.
    hub_gate_in_t in = {.kind = HUB_ROUTE_UPDATE, .plain_ok = true, .paired = true, .host_ok = true, .enabled = true};
    CHECK(hub_route_gate(&in, NULL, NULL).status == 401);
    in.sec_fetch = true;
    CHECK(hub_route_gate(&in, NULL, NULL).status == 403);
    in.tls = true;
    CHECK(hub_route_gate(&in, NULL, NULL).status == 403);
}

static bool starts_with(const char *s, const char *prefix) { return strncmp(s, prefix, strlen(prefix)) == 0; }

// The route table (main/hub_routes.c): a route's protection is its row, so every row is checked.
static void test_routes(void)
{
    size_t plain = 0, tls = 0, shopping = 0;
    for (size_t i = 0; i < HUB_ROUTE_COUNT; i++) {
        const hub_route_t *r = &HUB_ROUTES[i];
        CHECK(r->path && r->path[0] == '/' && r->handler < HUB_H_COUNT && (r->plain || r->tls));
        // The kind follows from the path: no /update or /debug route without its token.
        if (strcmp(r->path, "/ws") == 0) {
            CHECK(r->kind == HUB_ROUTE_WS && !r->post);
        } else if (starts_with(r->path, "/update")) {
            CHECK(r->kind == HUB_ROUTE_UPDATE);
        } else if (starts_with(r->path, "/debug/")) {
            CHECK(r->kind == HUB_ROUTE_DEBUG && !r->post);
        } else {
            // The shopping page and its list: plain only (a phone would warn about the
            // certificate), a command is a POST from the page.
            CHECK(strcmp(r->path, "/") == 0 || strcmp(r->path, "/api/shopping") == 0);
            CHECK(r->kind == (r->post ? HUB_ROUTE_PAGE_POST : HUB_ROUTE_PAGE));
            CHECK(r->plain && !r->tls);
            shopping++;
        }
        CHECK(r->websocket == (r->kind == HUB_ROUTE_WS));   // only /ws
        // One row per path and method on a listener: a second registration would fail.
        for (size_t k = 0; k < i; k++) {
            const hub_route_t *o = &HUB_ROUTES[k];
            if (strcmp(o->path, r->path) == 0 && o->post == r->post) CHECK(!(o->plain && r->plain) && !(o->tls && r->tls));
        }
        plain += r->plain;
        tls += r->tls;
    }
    CHECK(shopping == 3);   // CONFIG_BUREAU_SHOPPING is on in the sim's sdkconfig
    // Each listener's max_uri_handlers is hub_route_slots(): room for every row it registers.
    CHECK(hub_route_slots(false) == plain && hub_route_slots(true) == tls);
    CHECK(plain >= 1 && tls >= 1);
}

static void test_rate(void)
{
    // A burst of 3, then one every 500 ms; a long pause refills to the burst and no more.
    hub_rate_t r = HUB_RATE_INIT(3);
    CHECK(hub_rate_take(&r, 100, 3, 500000));
    CHECK(hub_rate_take(&r, 100, 3, 500000));
    CHECK(hub_rate_take(&r, 100, 3, 500000));
    CHECK(!hub_rate_take(&r, 200, 3, 500000));
    CHECK(!hub_rate_take(&r, 499999, 3, 500000));
    CHECK(hub_rate_take(&r, 600000, 3, 500000));
    CHECK(!hub_rate_take(&r, 700000, 3, 500000));
    CHECK(hub_rate_take(&r, 100000000, 3, 500000));
    CHECK(hub_rate_take(&r, 100000000, 3, 500000));
    CHECK(hub_rate_take(&r, 100000000, 3, 500000));
    CHECK(!hub_rate_take(&r, 100000000, 3, 500000));
}

static uint32_t rd32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }

static void test_bmp(void)
{
    uint8_t h[HUB_BMP_HEADER + 4];
    memset(h, 0xAA, sizeof(h));
    CHECK(hub_bmp_header(h, sizeof(h), 800, 480) == HUB_BMP_HEADER);
    CHECK(h[0] == 'B' && h[1] == 'M');
    CHECK(rd32(h + 2) == HUB_BMP_HEADER + 800 * 480 * 2);  // the file size
    CHECK(rd32(h + 10) == HUB_BMP_HEADER);                 // pixels start right after the header
    CHECK(rd32(h + 14) == 40 && rd32(h + 18) == 800 && (int32_t)rd32(h + 22) == -480);
    CHECK(h[26] == 1 && h[28] == 16 && rd32(h + 30) == 3);  // 1 plane, 16 bits, BI_BITFIELDS
    CHECK(rd32(h + 34) == 800 * 480 * 2);
    CHECK(rd32(h + 54) == 0xF800 && rd32(h + 58) == 0x07E0 && rd32(h + 62) == 0x001F);
    CHECK(h[HUB_BMP_HEADER] == 0xAA);  // nothing written past the header
    CHECK((800 * 2) % 4 == 0);
    CHECK(hub_bmp_header(h, HUB_BMP_HEADER - 1, 800, 480) == 0);  // too little room
    CHECK(hub_bmp_header(NULL, 100, 800, 480) == 0);
    CHECK(hub_bmp_header(h, sizeof(h), 801, 480) == 0);           // odd width: rows wouldn't align
    CHECK(hub_bmp_header(h, sizeof(h), 0, 480) == 0);
    CHECK(hub_bmp_header(h, sizeof(h), 800, 5000) == 0);
}

static void test_perf_json(void)
{
    hub_diag_t d = {.firmware = "1.0.0", .uptime_s = 7, .stack_free = -1, .lv_objects = -1, .reset_reason = 1};
    perf_t pf;
    perf_init(&pf);
    perf_snapshot_t s;
    perf_snapshot(&pf, 500, &s);
    cJSON *root = cJSON_CreateObject();
    hub_perf_fill(root, &d, &s, -1);
    cJSON *t = cJSON_GetObjectItem(root, "touch");
    CHECK(cJSON_GetObjectItem(t, "count")->valueint == 0);
    CHECK(!cJSON_GetObjectItem(t, "last_x"));   // no touch yet: no coordinates, never 0, 0
    CHECK(!cJSON_GetObjectItem(root, "lvgl_stack_free"));
    CHECK(cJSON_GetObjectItem(cJSON_GetObjectItem(root, "frames"), "count")->valueint == 0);
    CHECK(cJSON_GetObjectItem(cJSON_GetObjectItem(root, "heap"), "psram_free"));
    cJSON_Delete(root);
    perf_note_touch(&pf, 1000, true, 400, 240);
    perf_snapshot(&pf, 4000, &s);
    root = cJSON_CreateObject();
    hub_perf_fill(root, &d, &s, 1234);
    t = cJSON_GetObjectItem(root, "touch");
    CHECK(cJSON_GetObjectItem(t, "last_x")->valueint == 400 && cJSON_GetObjectItem(t, "last_age_s")->valueint == 3);
    CHECK(cJSON_GetObjectItem(root, "lvgl_stack_free")->valueint == 1234);
    cJSON_Delete(root);
}

int main(void)
{
    test_route_gate();
    test_routes();
    test_rate();
    test_bmp();
    test_perf_json();
    test_token();
    test_hello_token();
    test_utf8();
    test_depth();
    test_art();
    test_accent();
    test_origin();
    test_media();
    test_lyrics();
    test_stats();
    test_lists();
    test_ids();
    test_claude();
    test_claude_extras();
    test_sites_state();
    test_the_computer_itself();
    test_action_result();
    test_hello();
    test_diag();
    fuzz();
    printf("hub tests passed (%d checks)\n", checks);
    return 0;
}
