// Every example message in protocol/fixtures/<type>/<case>.json goes through the board's
// own path (hub_message_apply: parse, then store) and must be taken whole: a known type, and
// nothing in it dropped. The same files are read by the companion's tests (its mock board
// accepts exactly these shapes) and by the simulator, so a change to a message's shape on
// one side shows up here. Run by build.sh from firmware/tests.
#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_messages.h"
#include "hub_proto.h"
#include "ui_model.h"

static int checks;
static const char *s_file = "";
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed for %s\n", __FILE__, __LINE__, #x, s_file); exit(1); } } while (0)

#define FIXTURES "../../protocol/fixtures"

// ---- the model's seam and the display lock, as in test_model.c --------------------------------
static int s_lock, s_stored[UI_PC_COUNT];
uint32_t ui_model_now(void) { return 1000; }
void ui_model_stored(int kind) { CHECK(s_lock == 1); s_stored[kind]++; }
void display_lock(void) { s_lock++; }
void display_unlock(void) { s_lock--; }
void hub_session_send_action(const char *kind, const char *id) { (void)kind; (void)id; }  // ui_actions.c

static int len_of(const cJSON *data, const char *key, int cap)
{
    int n = cJSON_GetArraySize(cJSON_GetObjectItemCaseSensitive(data, key));
    return n > cap ? cap : n;
}

// The UI_* value of an item's `status`: its index in `names` (index 0 is "unknown", as is any other word).
static int status_of(const cJSON *item, const char *const *names, int n)
{
    const cJSON *s = cJSON_GetObjectItemCaseSensitive(item, "status");
    for (int i = 1; i < n; i++) {
        if (cJSON_IsString(s) && strcmp(s->valuestring, names[i]) == 0) return i;
    }
    return 0;
}

// Nothing the example carries was left out by the parser (an id it can't send back, a state
// it doesn't know, a list longer than the board keeps).
static void check_taken_whole(const char *type, const cJSON *data)
{
    if (strcmp(type, "stats") == 0) {
        CHECK(g_ui.have_stats && s_stored[UI_PC_STATS] == 1);
    } else if (strcmp(type, "media") == 0) {
        const cJSON *title = cJSON_GetObjectItemCaseSensitive(data, "title");
        CHECK(g_ui.media.has_track == (cJSON_IsString(title) && title->valuestring[0]));
        if (g_ui.media.has_track) CHECK(strcmp(g_ui.media.title, title->valuestring) == 0);  // not cut
        CHECK(g_ui.media.has_accent == (cJSON_HasObjectItem(data, "accent") && g_ui.media.has_track));
        // Shuffle and repeat: shown as the example says, and only when it says.
        const cJSON *sh = cJSON_GetObjectItemCaseSensitive(data, "shuffle"), *rp = cJSON_GetObjectItemCaseSensitive(data, "repeat");
        CHECK(g_ui.media.shuffle.shown == (g_ui.media.has_track && sh ? cJSON_IsTrue(sh) : -1));
        CHECK((g_ui.media.repeat.shown >= 0) == (g_ui.media.has_track && rp));
        if (g_ui.media.repeat.shown >= 0) CHECK(strcmp(ui_repeat_word(g_ui.media.repeat.shown), rp->valuestring) == 0);
        CHECK(s_stored[UI_PC_MEDIA] == 1);
    } else if (strcmp(type, "lyrics") == 0) {
        const cJSON *line = cJSON_GetObjectItemCaseSensitive(data, "line");
        const cJSON *next = cJSON_GetObjectItemCaseSensitive(data, "next");
        CHECK(strcmp(g_ui.lyrics.line, line->valuestring) == 0);  // not cut: the examples fit
        CHECK(strcmp(g_ui.lyrics.next, cJSON_IsString(next) ? next->valuestring : "") == 0);
        CHECK(g_ui.lyrics.active == (line->valuestring[0] != 0) && s_stored[UI_PC_LYRICS] == 1);
    } else if (strcmp(type, "config") == 0) {
        CHECK(g_ui.n_shortcuts == len_of(data, "shortcuts", UI_MAX_SHORTCUTS) && s_stored[UI_PC_SHORTCUTS] == 1);
        for (int i = 0; i < g_ui.n_shortcuts; i++) {
            const cJSON *item = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(data, "shortcuts"), i);
            CHECK(g_ui.shortcuts[i].shows_mic == cJSON_HasObjectItem(item, "shows"));
        }
    } else if (strcmp(type, "transit") == 0) {
        CHECK(g_ui.transit.n_lines == len_of(data, "lines", UI_TRANSIT_LINES));
        CHECK(g_ui.transit.n_deps == len_of(data, "departures", UI_TRANSIT_DEPS));
        // `age_s` is read when the example has one, and is 0 when it has not.
        const cJSON *age = cJSON_GetObjectItemCaseSensitive(data, "age_s");
        CHECK(g_ui.transit.age_s == (cJSON_IsNumber(age) ? age->valueint : 0));
        // Each status read as the example says, `unknown` included (PROTOCOL.md documents it).
        static const char *const LINE[] = {"unknown", "normal", "alert"};
        for (int i = 0; i < g_ui.transit.n_lines; i++) {
            const cJSON *line = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(data, "lines"), i);
            CHECK(strcmp(cJSON_GetObjectItemCaseSensitive(line, "status")->valuestring, "unknown") == 0 ||
                  status_of(line, LINE, 3) != UI_LINE_UNKNOWN);  // a state the board doesn't know is no example
            CHECK(g_ui.transit.lines[i].status == status_of(line, LINE, 3));
        }
        CHECK(s_stored[UI_PC_TRANSIT] == 1);
    } else if (strcmp(type, "github") == 0) {
        CHECK(g_ui.github.n_weeks == len_of(data, "weeks", UI_GH_WEEKS));
        CHECK(g_ui.github.n_ci == len_of(data, "ci", UI_GH_REPOS));
        static const char *const CI[] = {"unknown", "success", "failure", "running"};
        for (int i = 0; i < g_ui.github.n_ci; i++) {
            const cJSON *run = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(data, "ci"), i);
            CHECK(strcmp(cJSON_GetObjectItemCaseSensitive(run, "status")->valuestring, "unknown") == 0 ||
                  status_of(run, CI, 4) != UI_CI_UNKNOWN);
            CHECK(g_ui.github.ci[i].status == status_of(run, CI, 4));
        }
        // The repositories: all of them, in order, each with its pull requests, none cut.
        const cJSON *repos = cJSON_GetObjectItemCaseSensitive(data, "repos");
        CHECK(g_ui.github.n_repos == len_of(data, "repos", UI_GH_TILES));
        for (int i = 0; i < g_ui.github.n_repos; i++) {
            const cJSON *r = cJSON_GetArrayItem(repos, i);
            const ui_gh_repo_t *g = &g_ui.github.repos[i];
            CHECK(strcmp(g->id, cJSON_GetObjectItemCaseSensitive(r, "id")->valuestring) == 0);
            CHECK(strcmp(g->name, cJSON_GetObjectItemCaseSensitive(r, "name")->valuestring) == 0);  // not cut
            CHECK(g->n_prs == len_of(r, "prs", UI_GH_PRS));
            for (int k = 0; k < g->n_prs; k++) {
                const cJSON *p = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(r, "prs"), k);
                CHECK(strcmp(g->prs[k].id, cJSON_GetObjectItemCaseSensitive(p, "id")->valuestring) == 0);
                CHECK(strcmp(g->prs[k].title, cJSON_GetObjectItemCaseSensitive(p, "title")->valuestring) == 0);
                CHECK(g->prs[k].number == cJSON_GetObjectItemCaseSensitive(p, "number")->valueint);
            }
            // What the example leaves out is unknown, not 0.
            CHECK((g->prs_need_you == -1) == !cJSON_HasObjectItem(r, "prs_need_you"));
            CHECK((g->ci_age_s == -1) == !cJSON_HasObjectItem(cJSON_GetObjectItemCaseSensitive(r, "ci"), "age_s"));
        }
        const cJSON *gm = cJSON_GetObjectItemCaseSensitive(cJSON_GetObjectItemCaseSensitive(data, "minutes"), "github");
        CHECK((g_ui.github.actions_used == -1) == !cJSON_HasObjectItem(gm, "used"));
        CHECK((g_ui.github.actions_included == -1) == !cJSON_HasObjectItem(gm, "included"));
        CHECK(s_stored[UI_PC_GITHUB] == 1);
    } else if (strcmp(type, "lights") == 0) {
        const cJSON *lights = cJSON_GetObjectItemCaseSensitive(data, "lights");
        CHECK(g_ui.n_lights == len_of(data, "lights", UI_MAX_LIGHTS));
        for (int i = 0; i < g_ui.n_lights; i++) {
            const cJSON *l = cJSON_GetArrayItem(lights, i);
            CHECK(strcmp(g_ui.lights[i].id, cJSON_GetObjectItemCaseSensitive(l, "id")->valuestring) == 0);
            CHECK(g_ui.lights[i].n_scenes == len_of(l, "scenes", UI_LIGHT_SCENES));
            // A state the companion gave a reason for is unknown, and the reason was understood.
            if (cJSON_HasObjectItem(l, "link")) CHECK(g_ui.lights[i].on == -1 && g_ui.lights[i].link != UI_LINK_OK);
            // A group is read as the example says (the examples keep to count 1-8, on + missing <= count).
            const cJSON *g = cJSON_GetObjectItemCaseSensitive(l, "group");
            CHECK(g_ui.lights[i].group_count == (cJSON_IsObject(g) ? cJSON_GetObjectItemCaseSensitive(g, "count")->valueint : 0));
            if (cJSON_IsObject(g)) {
                CHECK(g_ui.lights[i].group_on == cJSON_GetObjectItemCaseSensitive(g, "on")->valueint);
                CHECK(g_ui.lights[i].group_missing == cJSON_GetObjectItemCaseSensitive(g, "missing")->valueint);
            }
        }
        // `all`: present means the board shows Edit. Entries are kept whole, except in the two examples
        // that exist to show what is dropped: a 17th entry, and ids the board can't send back.
        CHECK(g_ui.has_light_entries == cJSON_IsArray(cJSON_GetObjectItemCaseSensitive(data, "all")));
        if (strstr(s_file, "all-seventeen")) {
            CHECK(len_of(data, "all", 99) == 17 && g_ui.n_light_entries == UI_MAX_LIGHT_ENTRIES);
            CHECK(strcmp(g_ui.light_entries[15].id, "l15") == 0);
        } else if (strstr(s_file, "all-bad-id")) {
            CHECK(g_ui.n_light_entries == 2 && strcmp(g_ui.light_entries[0].id, "desk") == 0);
            CHECK(strcmp(g_ui.light_entries[1].id, "attic") == 0 && g_ui.light_entries[1].hidden);
        } else {
            CHECK(g_ui.n_light_entries == len_of(data, "all", UI_MAX_LIGHT_ENTRIES));
            for (int i = 0; i < g_ui.n_light_entries; i++) {
                const cJSON *a = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(data, "all"), i);
                CHECK(strcmp(g_ui.light_entries[i].id, cJSON_GetObjectItemCaseSensitive(a, "id")->valuestring) == 0);
                CHECK(g_ui.light_entries[i].hidden == cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(a, "hidden")));
                CHECK(g_ui.light_entries[i].group == cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(a, "group")));
            }
        }
        CHECK(s_stored[UI_PC_LIGHTS] == 1);
    } else if (strcmp(type, "countdowns") == 0) {
        CHECK(g_ui.n_countdowns == len_of(data, "events", UI_MAX_COUNTDOWNS));
        for (int i = 0; i < g_ui.n_countdowns; i++) CHECK(g_ui.countdowns[i].month >= 1 && g_ui.countdowns[i].day >= 1);
        CHECK(s_stored[UI_PC_COUNTDOWNS] == 1);
    } else if (strcmp(type, "uptime") == 0) {
        CHECK(g_ui.n_sites == len_of(data, "sites", UI_MAX_SITES) && s_stored[UI_PC_SITES] == 1);
    } else if (strcmp(type, "claude") == 0) {
        const cJSON *usage = cJSON_GetObjectItemCaseSensitive(data, "usage");
        CHECK(g_ui.claude.n_sessions == len_of(data, "sessions", UI_CLAUDE_SESSIONS));
        CHECK(g_ui.claude.five_hour.known == cJSON_HasObjectItem(usage, "five_hour"));
        CHECK(g_ui.claude.seven_day.known == cJSON_HasObjectItem(usage, "seven_day"));
        CHECK(g_ui.claude.model_week.known == cJSON_HasObjectItem(usage, "seven_day_model"));
        // Token totals and "Show" are optional: present in the example, known in the model.
        const cJSON *tokens = cJSON_GetObjectItemCaseSensitive(data, "tokens");
        CHECK(g_ui.claude.tokens_known == (tokens != NULL));
        if (tokens) CHECK(g_ui.claude.n_models == len_of(tokens, "models", UI_CLAUDE_MODELS));
        const cJSON *session;
        int shown = 0;
        cJSON_ArrayForEach(session, cJSON_GetObjectItemCaseSensitive(data, "sessions")) shown += cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(session, "can_show"));
        int can_show = 0;
        for (int i = 0; i < g_ui.claude.n_sessions; i++) can_show += g_ui.claude.sessions[i].can_show;
        CHECK(can_show == shown);
        CHECK(s_stored[UI_PC_CLAUDE] == 1);
    } else if (strcmp(type, "display") == 0) {
        CHECK(g_ui.pc_display_off == !cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(data, "on")));
        CHECK(s_stored[UI_PC_DISPLAY] == 1);
    } else if (strcmp(type, "mic") == 0) {
        const cJSON *muted = cJSON_GetObjectItemCaseSensitive(data, "muted");
        CHECK(g_ui.mic == (cJSON_IsNull(muted) ? UI_MIC_UNKNOWN : cJSON_IsTrue(muted) ? UI_MIC_MUTED : UI_MIC_LIVE));
        CHECK(s_stored[UI_PC_MIC] == 1);
    } else if (strcmp(type, "internet") == 0) {
        const ui_internet_t *n = &g_ui.internet;
        CHECK(n->n_hist == len_of(data, "hist", UI_NET_SAMPLES) && g_ui.internet_tick);
        for (int i = 0; i < n->n_hist; i++) {
            CHECK((n->hist[i] < 0) == cJSON_IsNull(cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(data, "hist"), i)));
        }
        // What the example leaves null is unknown, not 0.
        CHECK((n->online < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "online")));
        CHECK((n->latency_ms < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "latency_ms")));
        CHECK((n->jitter_ms < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "jitter_ms")));
        CHECK((n->loss_pct < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "loss_pct")));
        CHECK((n->since_s < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "since_s")));
        CHECK((n->today_mb < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "today_mb")));
        CHECK((n->month_mb < 0) == cJSON_IsNull(cJSON_GetObjectItemCaseSensitive(data, "month_mb")));
        CHECK(n->has_drop == cJSON_IsObject(cJSON_GetObjectItemCaseSensitive(data, "last_drop")));
        CHECK(n->has_speed == cJSON_IsObject(cJSON_GetObjectItemCaseSensitive(data, "speed")));
        CHECK((n->test != UI_NET_TEST_NONE) == cJSON_HasObjectItem(data, "test"));
        CHECK(s_stored[UI_PC_INTERNET] == 1);
    } else if (strcmp(type, "action_result") == 0) {
        CHECK(strcmp(g_ui.result.id, cJSON_GetObjectItemCaseSensitive(data, "id")->valuestring) == 0);
        CHECK(s_stored[UI_PC_RESULT] == 1);
    } else {
        CHECK(!"a fixture type this test knows nothing about: add its check");
    }
}

// `<type>/full-slots.json` carries a string of exactly each slot's limit: the board keeps it whole,
// and its buffer is that long (plus the terminator). The companion's tests check the same strings
// against its own limits (companion-rs/crates/bureau-core/tests/board_slots.rs), so the two halves
// can't drift apart unnoticed.
static void check_slot_len(const char *stored, size_t len, const cJSON *item, const char *key)
{
    const cJSON *want = cJSON_GetObjectItemCaseSensitive(item, key);
    CHECK(cJSON_IsString(want) && strlen(want->valuestring) == len);
    CHECK(strcmp(stored, want->valuestring) == 0);  // not cut
}
#define SLOT(stored, item, key) check_slot_len((stored), sizeof(stored) - 1, (item), (key))

static const cJSON *first(const cJSON *obj, const char *key)
{
    const cJSON *item = cJSON_GetArrayItem(cJSON_GetObjectItemCaseSensitive(obj, key), 0);
    CHECK(item != NULL);
    return item;
}

static int s_full_slots;

static void check_full_slots(const char *type, const cJSON *data)
{
    if (strcmp(type, "lights") == 0) {
        const cJSON *l = first(data, "lights"), *a = first(data, "all");
        CHECK(g_ui.n_lights == 1 && g_ui.lights[0].n_scenes == 1 && g_ui.n_light_entries == 1);
        SLOT(g_ui.lights[0].id, l, "id");
        SLOT(g_ui.lights[0].name, l, "name");
        SLOT(g_ui.lights[0].scenes[0].name, first(l, "scenes"), "name");
        SLOT(g_ui.lights[0].scenes[0].id, first(l, "scenes"), "id");  // named back: kept only whole
        SLOT(g_ui.light_entries[0].id, a, "id");
        SLOT(g_ui.light_entries[0].name, a, "name");
    } else if (strcmp(type, "config") == 0) {
        const cJSON *s = first(data, "shortcuts");
        CHECK(g_ui.n_shortcuts == 1);
        SLOT(g_ui.shortcuts[0].id, s, "id");
        SLOT(g_ui.shortcuts[0].label, s, "label");
    } else if (strcmp(type, "claude") == 0) {
        const cJSON *s = first(data, "sessions");
        CHECK(g_ui.claude.n_sessions == 1);
        SLOT(g_ui.claude.sessions[0].id, s, "id");  // named back in show:<id>: kept only whole
        SLOT(g_ui.claude.sessions[0].project, s, "project");
        SLOT(g_ui.claude.sessions[0].detail, s, "detail");
        SLOT(g_ui.claude.sessions[0].agent, s, "agent");
        const cJSON *usage = cJSON_GetObjectItemCaseSensitive(data, "usage");
        SLOT(g_ui.claude.model_label, cJSON_GetObjectItemCaseSensitive(usage, "seven_day_model"), "label");
        const cJSON *tokens = cJSON_GetObjectItemCaseSensitive(data, "tokens");
        CHECK(g_ui.claude.tokens_known && g_ui.claude.n_models == 1);
        SLOT(g_ui.claude.models[0].name, first(tokens, "models"), "name");
    } else if (strcmp(type, "github") == 0) {
        const cJSON *r = first(data, "repos");
        CHECK(g_ui.github.n_ci == 1 && g_ui.github.n_repos == 1 && g_ui.github.repos[0].n_prs == 1);
        SLOT(g_ui.github.user, data, "user");
        SLOT(g_ui.github.ci[0].repo, first(data, "ci"), "repo");
        SLOT(g_ui.github.repos[0].id, r, "id");  // kept only whole
        SLOT(g_ui.github.repos[0].name, r, "name");
        SLOT(g_ui.github.repos[0].branch_name, cJSON_GetObjectItemCaseSensitive(r, "ci"), "branch_name");
        SLOT(g_ui.github.repos[0].prs[0].title, first(r, "prs"), "title");
        SLOT(g_ui.github.repos[0].prs[0].id, first(r, "prs"), "id");  // named back in pr:<id>: kept only whole
        SLOT(g_ui.github.repos[0].release, r, "release");
        const cJSON *fw = cJSON_GetObjectItemCaseSensitive(r, "firmware");
        SLOT(g_ui.github.repos[0].fw_latest, fw, "latest");
        SLOT(g_ui.github.repos[0].fw_board, fw, "board");
    } else if (strcmp(type, "transit") == 0) {
        const cJSON *d = first(data, "departures"), *line = first(data, "lines");
        CHECK(g_ui.transit.n_deps == 1 && g_ui.transit.n_lines == 1);
        SLOT(g_ui.transit.lines[0].id, line, "id");
        SLOT(g_ui.transit.lines[0].text, line, "text");
        SLOT(g_ui.transit.deps[0].route, d, "route");
        SLOT(g_ui.transit.deps[0].label, d, "label");
    } else if (strcmp(type, "countdowns") == 0) {
        CHECK(g_ui.n_countdowns == 1);
        SLOT(g_ui.countdowns[0].title, first(data, "events"), "title");
    } else if (strcmp(type, "uptime") == 0) {
        CHECK(g_ui.n_sites == 1);
        SLOT(g_ui.sites[0].name, first(data, "sites"), "name");
    } else if (strcmp(type, "media") == 0) {
        SLOT(g_ui.media.title, data, "title");  // the model's 95, below the parser's 159
        SLOT(g_ui.media.artist, data, "artist");
    } else if (strcmp(type, "lyrics") == 0) {
        // PROTOCOL.md's 150 bytes, below what the board would keep (HUB_LYRIC_TEXT_LEN).
        CHECK(150 < HUB_LYRIC_TEXT_LEN && 150 < UI_LYRIC_LEN);
        check_slot_len(g_ui.lyrics.line, 150, data, "line");
        check_slot_len(g_ui.lyrics.next, 150, data, "next");
    } else if (strcmp(type, "action_result") == 0) {
        SLOT(g_ui.result.error, data, "error");
    } else {
        CHECK(!"a full-slots example this test knows nothing about: add its slots");
    }
}

static int one_fixture(const char *type, const char *path)
{
    static char text[64 * 1024];
    FILE *f = fopen(path, "rb");
    CHECK(f != NULL);
    size_t n = fread(text, 1, sizeof(text) - 1, f);
    fclose(f);
    CHECK(n > 0 && n < sizeof(text) - 1);  // small enough for the board's 16 KB frame, with room
    text[n] = 0;
    CHECK(n <= 16 * 1024);
    CHECK(hub_json_depth_ok(text, n, HUB_JSON_MAX_DEPTH));
    cJSON *msg = cJSON_ParseWithLength(text, n);
    CHECK(msg != NULL);
    // The envelope: {"v": 1, "type": <the folder's name>, "data": {...}}.
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(msg, "v"), *t = cJSON_GetObjectItemCaseSensitive(msg, "type");
    const cJSON *data = cJSON_GetObjectItemCaseSensitive(msg, "data");
    CHECK(cJSON_IsNumber(v) && v->valueint == 1);
    CHECK(cJSON_IsString(t) && strcmp(t->valuestring, type) == 0);
    CHECK(cJSON_IsObject(data));

    memset(&g_ui, 0, sizeof(g_ui));
    memset(s_stored, 0, sizeof(s_stored));
    CHECK(hub_message_apply(type, data));
    CHECK(s_lock == 0);
    check_taken_whole(type, data);
    if (strstr(path, "/full-slots.json")) {
        check_full_slots(type, data);
        s_full_slots++;
    }
    // And gone again with the computer, unless it is kept on purpose.
    uint32_t cleared = ui_model_forget_pc();
    for (int k = 0; k < UI_PC_COUNT; k++) {
        if (s_stored[k]) CHECK((cleared >> k & 1u) || k == UI_PC_SHORTCUTS || k == UI_PC_RESULT || k == UI_PC_DISPLAY);
    }
    cJSON_Delete(msg);
    return 1;
}

int main(void)
{
    static const char *const TYPES[] = {"stats", "media", "lyrics", "config", "transit", "github", "lights",
                                        "countdowns", "uptime", "claude", "action_result", "display", "mic", "internet"};
    int files = 0;
    DIR *root = opendir(FIXTURES);
    CHECK(root != NULL);
    // Every folder is a message type the board has a row for, and every type has examples.
    struct dirent *e;
    int folders = 0;
    while ((e = readdir(root)) != NULL) {
        if (strchr(e->d_name, '.')) continue;  // README.md, and . and ..: not a message type's folder
        if (strcmp(e->d_name, "tls") == 0) continue;  // certificates for the TLS test, not messages
        if (strcmp(e->d_name, "board") == 0) continue;  // what the board sends: test_session.c
        bool known = false;
        for (size_t i = 0; i < sizeof(TYPES) / sizeof(TYPES[0]); i++) known |= strcmp(e->d_name, TYPES[i]) == 0;
        s_file = e->d_name;
        CHECK(known);
        folders++;
    }
    closedir(root);
    CHECK(folders == (int)(sizeof(TYPES) / sizeof(TYPES[0])));
    for (size_t i = 0; i < sizeof(TYPES) / sizeof(TYPES[0]); i++) {
        char dir[256];
        snprintf(dir, sizeof(dir), FIXTURES "/%s", TYPES[i]);
        DIR *d = opendir(dir);
        s_file = dir;
        CHECK(d != NULL);
        int here = 0;
        while ((e = readdir(d)) != NULL) {
            size_t len = strlen(e->d_name);
            if (len < 6 || strcmp(e->d_name + len - 5, ".json") != 0) continue;
            static char path[512];
            snprintf(path, sizeof(path), "%s/%s", dir, e->d_name);
            s_file = path;
            here += one_fixture(TYPES[i], path);
        }
        closedir(d);
        s_file = dir;
        CHECK(here > 0);
        files += here;
    }
    s_file = FIXTURES;
    CHECK(s_full_slots == 10);  // one per type that has a slot the companion fills
    printf("fixture tests passed (%d files, %d checks)\n", files, checks);
    return 0;
}
