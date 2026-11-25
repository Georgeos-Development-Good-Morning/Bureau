// Tests for the protocol parsing and validation in main/hub_server.c, built
// on the host with HUB_HOST_TEST (no ESP-IDF). Run by build.sh.
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_server.h"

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
    CHECK(!hub_token_equal("", "secret"));
    CHECK(!hub_token_equal("", ""));      // an empty token never signs anyone in
    CHECK(!hub_token_equal("x", ""));
    CHECK(!hub_token_equal(NULL, "secret"));
    CHECK(!hub_token_equal("secret", NULL));
}

static void test_utf8(void)
{
    char b[8];
    CHECK(hub_utf8_copy(b, sizeof(b), "abc") == 3 && !strcmp(b, "abc"));
    CHECK(hub_utf8_copy(b, sizeof(b), NULL) == 0 && !strcmp(b, ""));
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
    buf[4] = 240; buf[5] = 0; buf[6] = 240; buf[7] = 0;
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME, &w, &h) == HUB_ART_SET && w == 240 && h == 240);
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME - 1, &w, &h) == HUB_ART_CLEAR && w == 0);
    CHECK(hub_art_check(buf, HUB_ART_MAX_FRAME + 1, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 241;
    CHECK(hub_art_check(buf, 8 + 241 * 240 * 2, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 0xFF; buf[5] = 0xFF; buf[6] = 0xFF; buf[7] = 0xFF;  // no overflow on 65535 x 65535
    CHECK(hub_art_check(buf, 8, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 0; buf[5] = 0; buf[6] = 10; buf[7] = 0;  // 0 x 10
    CHECK(hub_art_check(buf, 8, &w, &h) == HUB_ART_CLEAR);
    buf[4] = 3; buf[5] = 0; buf[6] = 2; buf[7] = 0;   // 3 x 2, little-endian
    CHECK(hub_art_check(buf, 8 + 12, &w, &h) == HUB_ART_SET && w == 3 && h == 2);
    buf[5] = 1;                                       // 259 wide
    CHECK(hub_art_check(buf, 8 + 259 * 2 * 2, &w, &h) == HUB_ART_CLEAR);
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
    CHECK(hub_same_origin(NULL, "bureau.local"));
    CHECK(hub_same_origin("", NULL));
    CHECK(hub_same_origin("http://bureau.local", "bureau.local"));
    CHECK(hub_same_origin("http://Bureau.LOCAL", "bureau.local:80"));
    CHECK(hub_same_origin("http://192.168.1.20", "192.168.1.20"));
    CHECK(!hub_same_origin("http://evil.example", "bureau.local"));
    CHECK(!hub_same_origin("http://bureau.local.evil.example", "bureau.local"));
    CHECK(!hub_same_origin("null", "bureau.local"));
    CHECK(!hub_same_origin("https://bureau.local", "bureau.local"));
    CHECK(!hub_same_origin("http://bureau.local:8080", "bureau.local"));
    CHECK(!hub_same_origin("http://bureau.local", NULL));
    CHECK(!hub_same_origin("http://", ""));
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
    CHECK(!m.playing && !m.title);

    // A long title is cut between characters.
    char big[1200] = "{\"title\":\"";
    for (int i = 0; i < 300; i++) strcat(big, "é");
    strcat(big, "\"}");
    j = parse(big);
    hub_parse_media(j, &m, title, artist);
    CHECK(strlen(m.title) == HUB_MEDIA_TEXT_LEN - 2 && !m.artist);  // 159 bytes max, even: 158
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
    CHECK(s.net_down_kbps == 0 && s.disk_total_gb == 0 && s.vram_total_mb == 0);
    cJSON_Delete(j);
    j = parse("{\"ram\":{\"used_mb\":9e99,\"total_mb\":100}}");
    hub_parse_stats(j, &s);
    CHECK(s.ram_pct == 100 && s.cpu_load == -1);
    cJSON_Delete(j);
    hub_parse_stats(NULL, &s);
    CHECK(s.ram_pct == -1 && s.gpu_load == -1);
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

    static ui_github_t g;
    j = parse("{\"user\":\"octocat\",\"total\":-4,\"weeks\":[\"0123400\",\"9\",\"44444444444\",3],"
              "\"counts\":{\"prs\":3},\"ci\":[{\"repo\":\"bureau\",\"status\":\"success\"},{\"repo\":\"x\"},{\"status\":\"failure\"}]}");
    hub_parse_github(j, &g);
    CHECK(!strcmp(g.user, "octocat") && g.total == 0 && g.n_weeks == 3);
    CHECK(g.days[0] == 7 && g.level[0][4] == 4 && g.days[1] == 0 && g.days[2] == 7);
    CHECK(g.prs == 3 && g.reviews == -1 && g.n_ci == 2 && g.ci[0].status == UI_CI_SUCCESS && g.ci[1].status == UI_CI_UNKNOWN);
    cJSON_Delete(j);

    ui_light_t l[UI_MAX_LIGHTS];
    j = parse("{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":150},{\"id\":\"b\",\"on\":null},"
              "{\"id\":\"m\",\"kind\":\"scene\"},{\"name\":\"no id\"},{\"id\":\"4\"},{\"id\":\"5\"},{\"id\":\"6\"},{\"id\":\"7\"}]}");
    int n = hub_parse_lights(j, l);
    CHECK(n == UI_MAX_LIGHTS && l[0].on == 1 && l[0].brightness == 100 && !l[0].scene);
    CHECK(l[1].on == -1 && !strcmp(l[1].name, "b") && l[1].brightness == -1 && l[2].scene && !strcmp(l[5].id, "6"));
    cJSON_Delete(j);

    ui_countdown_t e[UI_MAX_COUNTDOWNS];
    j = parse("{\"events\":[{\"title\":\"Launch\",\"days\":22,\"date\":\"2026-12-15\"},{\"title\":\"Bad\",\"date\":\"2026-99-15\"},"
              "{\"title\":\"Short\",\"date\":\"2026-1\"},{\"title\":\"Letters\",\"date\":\"2026-ab-cd\"},{\"days\":3}]}");
    n = hub_parse_countdowns(j, e);
    CHECK(n == 4 && e[0].month == 12 && e[0].day == 15 && e[0].days == 22);
    CHECK(e[1].month == 0 && e[1].day == 0 && e[2].month == 0 && e[3].month == 0);
    cJSON_Delete(j);

    ui_site_t s[UI_MAX_SITES];
    j = parse("{\"sites\":[{\"name\":\"A\",\"up\":true,\"ms\":182},{\"name\":\"B\",\"up\":\"yes\",\"ms\":-1}]}");
    n = hub_parse_sites(j, s);
    CHECK(n == 2 && s[0].up && s[0].ms == 182 && !s[1].up && s[1].ms == 0);
    cJSON_Delete(j);

    ui_shortcut_t sc[UI_MAX_SHORTCUTS];
    j = parse("{\"shortcuts\":[{\"id\":\"vscode\",\"label\":\"VS Code\"},{\"id\":\"a-very-long-shortcut-identifier\"},{\"label\":\"x\"}]}");
    n = hub_parse_shortcuts(j, sc);
    CHECK(n == 2 && !strcmp(sc[0].label, "VS Code") && strlen(sc[1].id) == UI_ID_LEN - 1 && !strcmp(sc[1].label, sc[1].id));
    cJSON_Delete(j);

    j = parse("[\"stats.cpu\",\"media\",\"bogus\",7,\"uptime\"]");
    CHECK(hub_parse_caps(j) == (CAP_STATS_CPU | CAP_MEDIA | CAP_UPTIME));
    cJSON_Delete(j);
    j = parse("{\"stats.cpu\":1}");
    CHECK(hub_parse_caps(j) == 0 && hub_parse_caps(NULL) == 0);
    cJSON_Delete(j);
}

// Random JSON-ish input through every parser, under ASan/UBSan.
static void fuzz(void)
{
    static const char *frag[] = {"{", "}", "[", "]", ",", ":", "\"title\"", "\"lines\"", "\"id\"", "\"minutes\"",
                                 "\"weeks\"", "\"events\"", "\"date\"", "\"accent\"", "\"#12ab3F\"", "1e400", "-1e400",
                                 "null", "true", "\"\\u0000\"", "\"\xff\xfe\"", "\"2026-12-1\"", "\"lights\"",
                                 "\"brightness\"", "2147483648", "-2147483649", "\"ci\"", "\"sites\"", "\"shortcuts\""};
    char text[512];
    srand(1);
    int parsed = 0;
    for (int iter = 0; iter < 200000; iter++) {
        size_t n = 0;
        int parts = 1 + rand() % 40;
        for (int p = 0; p < parts; p++) {
            const char *f = frag[rand() % (sizeof(frag) / sizeof(frag[0]))];
            size_t k = strlen(f);
            if (n + k + 1 >= sizeof(text)) break;
            memcpy(text + n, f, k);
            n += k;
        }
        text[n] = 0;
        if (!hub_json_depth_ok(text, n, HUB_JSON_MAX_DEPTH)) continue;
        cJSON *j = cJSON_ParseWithLength(text, n);
        if (!j) continue;
        parsed++;
        static char t1[HUB_MEDIA_TEXT_LEN], t2[HUB_MEDIA_TEXT_LEN];
        static ui_transit_t tr;
        static ui_github_t gh;
        ui_media_t m; ui_stats_t st; ui_light_t l[UI_MAX_LIGHTS]; ui_countdown_t e[UI_MAX_COUNTDOWNS];
        ui_site_t s[UI_MAX_SITES]; ui_shortcut_t sc[UI_MAX_SHORTCUTS];
        hub_parse_media(j, &m, t1, t2);
        hub_parse_stats(j, &st);
        hub_parse_transit(j, &tr);
        hub_parse_github(j, &gh);
        CHECK(hub_parse_lights(j, l) <= UI_MAX_LIGHTS);
        CHECK(hub_parse_countdowns(j, e) <= UI_MAX_COUNTDOWNS);
        CHECK(hub_parse_sites(j, s) <= UI_MAX_SITES);
        CHECK(hub_parse_shortcuts(j, sc) <= UI_MAX_SHORTCUTS);
        hub_parse_caps(j);
        cJSON_Delete(j);
    }
    CHECK(parsed > 100);
    // Random bytes as art frames.
    static uint8_t art[64];
    for (int iter = 0; iter < 100000; iter++) {
        size_t len = (size_t)(rand() % (int)sizeof(art));
        for (size_t i = 0; i < len; i++) art[i] = (uint8_t)rand();
        if (rand() & 1) memcpy(art, "BA\x01\x01", len < 4 ? len : 4);
        int w, h;
        hub_art_t r = hub_art_check(art, len, &w, &h);
        if (r == HUB_ART_SET) CHECK(w > 0 && h > 0 && w <= 240 && h <= 240 && len == 8 + (size_t)w * h * 2);
    }
}

int main(void)
{
    test_token();
    test_utf8();
    test_depth();
    test_art();
    test_accent();
    test_origin();
    test_media();
    test_stats();
    test_lists();
    fuzz();
    printf("hub tests passed (%d checks)\n", checks);
    return 0;
}
