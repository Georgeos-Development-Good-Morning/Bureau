// Tests for what the computer's messages do to the model (main/ui_model.c), sent the way
// the board gets them: JSON text -> hub_message_apply (main/hub_messages.c) -> ui_set_* ->
// g_ui. No LVGL: this file stands in for ui.c at the model's seam (ui_model_now,
// ui_model_stored) and for display.c's lock. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cJSON.h"
#include "hub_messages.h"
#include "hub_proto.h"
#include "ui.h"
#include "ui_computer_view.h"
#include "ui_model.h"
#include "ui_taps.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the seam -------------------------------------------------------------------------------
static uint32_t s_now = 1000;
static int s_lock;                 // depth of display_lock()
static int s_stored[UI_PC_COUNT];  // ui_model_stored() calls per kind
static int s_stored_unlocked;      // ... made without the lock (must stay 0 for messages)

uint32_t ui_model_now(void) { return s_now; }
void ui_model_stored(int kind)
{
    CHECK(kind >= 0 && kind < UI_PC_COUNT);
    s_stored[kind]++;
    if (!s_lock) s_stored_unlocked++;
}
void display_lock(void) { s_lock++; }
void display_unlock(void) { s_lock--; }
// The action ledger sends through the hub session (ui_actions.c); nothing here sends.
void hub_session_send_action(const char *kind, const char *id) { (void)kind; (void)id; }

static void reset(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    memset(s_stored, 0, sizeof(s_stored));
    s_stored_unlocked = 0;
    s_now = 1000;
    ui_taps_clear();
    g_ui.media.volume = g_ui.media.vol.shown = g_ui.media.vol.reported = -1;  // as ui_init leaves it
}

// A message as the web server gets it: {"type":..., "data":{...}}.
static bool send(const char *type, const char *data_json)
{
    cJSON *data = cJSON_Parse(data_json);
    CHECK(data != NULL);
    bool known = hub_message_apply(type, data);
    cJSON_Delete(data);
    CHECK(s_lock == 0);
    return known;
}

static const char *MEDIA_PLAYING =
    "{\"playing\":true,\"title\":\"Song\",\"artist\":\"Band\",\"position_s\":10,\"duration_s\":200,"
    "\"can_seek\":true,\"can_volume\":true,\"volume\":40}";

static void media_at(int pos, int volume)
{
    char buf[256];
    snprintf(buf, sizeof(buf),
             "{\"playing\":true,\"title\":\"Song\",\"artist\":\"Band\",\"position_s\":%d,\"duration_s\":200,"
             "\"can_seek\":true,\"can_volume\":true,\"volume\":%d}", pos, volume);
    CHECK(send("media", buf));
}

// ---- every message type reaches the model, under the lock ----------------------------------
static void test_messages_reach_the_model(void)
{
    reset();
    CHECK(send("stats", "{\"cpu\":{\"load\":42,\"temp\":55},\"ram\":{\"used_mb\":8000,\"total_mb\":16000}}"));
    CHECK(g_ui.have_stats && g_ui.stats_ever && g_ui.stats.cpu_load == 42 && g_ui.stats_tick == 1000);
    CHECK(g_ui.hist[0][UI_CHART_POINTS - 1] == 42 && g_ui.hist[1][UI_CHART_POINTS - 1] == 50);
    CHECK(g_ui.hist[2][UI_CHART_POINTS - 1] == 255);  // no GPU sent: "none", never 0
    CHECK(s_stored[UI_PC_STATS] == 1);

    CHECK(send("media", MEDIA_PLAYING));
    CHECK(g_ui.media.has_track && g_ui.media.playing && strcmp(g_ui.media.title, "Song") == 0);
    CHECK(strcmp(g_ui.media.artist, "Band") == 0 && g_ui.media.pos_s == 10 && g_ui.media.dur_s == 200);
    CHECK(g_ui.media.can_seek && g_ui.media.can_volume && g_ui.media.volume == 40);
    CHECK(s_stored[UI_PC_MEDIA] == 1);
    {
        // The parser keeps 159 bytes; the model 95, cut at a whole character, never inside one:
        // 79 two-byte "é" then "a" would be cut after half an "é" at 95 bytes.
        char title[200], msg[512];
        size_t n = 0;
        for (int i = 0; i < 79; i++) n += (size_t)snprintf(title + n, sizeof(title) - n, "\xc3\xa9");
        snprintf(title + n, sizeof(title) - n, "a");
        snprintf(msg, sizeof(msg), "{\"playing\":true,\"title\":\"%s\",\"artist\":\"x%s\"}", title, title);
        CHECK(send("media", msg));
        CHECK(strlen(g_ui.media.title) == 94 && strncmp(g_ui.media.title, title, 94) == 0);
        CHECK(strlen(g_ui.media.artist) == 95 && g_ui.media.artist[0] == 'x');  // "x" + 47 "é"
        CHECK(send("media", MEDIA_PLAYING));
    }

    CHECK(send("lyrics", "{\"line\":\"Hello\",\"next\":\"World\"}"));
    CHECK(g_ui.lyrics.active && strcmp(g_ui.lyrics.line, "Hello") == 0 && strcmp(g_ui.lyrics.next, "World") == 0);
    CHECK(s_stored[UI_PC_LYRICS] == 1 && ui_pc_event(UI_PC_LYRICS) == UI_EV_MEDIA);

    CHECK(send("config", "{\"shortcuts\":[{\"id\":\"vscode\",\"label\":\"Code\"},{\"id\":\"lock\"}]}"));
    CHECK(g_ui.n_shortcuts == 2 && strcmp(g_ui.shortcuts[0].label, "Code") == 0);
    CHECK(strcmp(g_ui.shortcuts[1].label, "lock") == 0 && s_stored[UI_PC_SHORTCUTS] == 1);

    CHECK(send("transit", "{\"lines\":[{\"id\":\"1\",\"status\":\"normal\"}],"
                          "\"departures\":[{\"route\":\"51\",\"label\":\"West\",\"minutes\":[3,12]}]}"));
    CHECK(g_ui.transit.n_lines == 1 && g_ui.transit.n_deps == 1 && g_ui.transit.deps[0].minutes[0] == 3);
    CHECK(s_stored[UI_PC_TRANSIT] == 1 && g_ui.transit_tick == (s_now | 1));

    CHECK(send("github", "{\"user\":\"octo\",\"total\":120,\"streak\":4,\"counts\":{\"prs\":2}}"));
    CHECK(strcmp(g_ui.github.user, "octo") == 0 && g_ui.github.total == 120 && g_ui.github.prs == 2);
    CHECK(s_stored[UI_PC_GITHUB] == 1);
    CHECK(g_ui.github.n_repos == 0 && g_ui.github.actions_used == -1);
    CHECK(send("github", "{\"repos\":[{\"id\":\"r0\",\"name\":\"bureau\",\"prs_need_you\":2}],\"minutes\":{\"github\":{\"used\":5}}}"));
    CHECK(g_ui.github.n_repos == 1 && g_ui.github.repos[0].prs_need_you == 2 && g_ui.github.actions_used == 5);
    CHECK(g_ui.github.actions_included == -1 && g_ui.github.repos[0].issues_for_you == -1);
    CHECK(send("github", "{\"user\":\"octo\"}"));  // an older companion's message: no tiles any more
    CHECK(g_ui.github.n_repos == 0);

    CHECK(send("lights", "{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":80}]}"));
    CHECK(g_ui.n_lights == 1 && g_ui.lights[0].on == 1 && g_ui.lights[0].brightness == 80);
    CHECK(s_stored[UI_PC_LIGHTS] == 1);

    CHECK(send("countdowns", "{\"events\":[{\"title\":\"Trip\",\"days\":3,\"date\":\"2026-12-02\"}]}"));
    CHECK(g_ui.n_countdowns == 1 && g_ui.countdowns[0].days == 3 && s_stored[UI_PC_COUNTDOWNS] == 1);

    CHECK(send("uptime", "{\"sites\":[{\"name\":\"Blog\",\"up\":false,\"ms\":0}]}"));
    CHECK(g_ui.n_sites == 1 && !g_ui.sites[0].up && s_stored[UI_PC_SITES] == 1);

    s_now = 5000;
    CHECK(send("claude", "{\"usage\":{\"five_hour\":{\"pct\":42,\"resets_in_s\":60}},"
                         "\"sessions\":[{\"id\":\"abcdef12\",\"project\":\"bureau\",\"state\":\"permission\",\"detail\":\"Bash\"}]}"));
    CHECK(g_ui.claude.five_hour.known && g_ui.claude.five_hour.pct == 42 && g_ui.claude.n_sessions == 1);
    CHECK(g_ui.claude.sessions[0].state == UI_CLAUDE_PERMISSION && g_ui.claude_tick == 5000);
    CHECK(s_stored[UI_PC_CLAUDE] == 1);

    CHECK(send("internet", "{\"online\":true,\"latency_ms\":12,\"hist\":[12,null]}"));
    CHECK(g_ui.internet.online == 1 && g_ui.internet.latency_ms == 12 && g_ui.internet.n_hist == 2);
    CHECK(g_ui.internet_tick == (s_now | 1) && s_stored[UI_PC_INTERNET] == 1);
    CHECK(send("mic", "{\"muted\":true}"));
    CHECK(g_ui.mic == UI_MIC_MUTED && s_stored[UI_PC_MIC] == 1);
    CHECK(send("display", "{\"on\":false}"));
    CHECK(g_ui.pc_display_off && s_stored[UI_PC_DISPLAY] == 1);
    CHECK(!send("display", "{\"on\":null}") && g_ui.pc_display_off && s_stored[UI_PC_DISPLAY] == 1);

    CHECK(send("action_result", "{\"kind\":\"shortcut\",\"id\":\"vscode\",\"ok\":true}"));
    CHECK(g_ui.result.kind == UI_ACT_SHORTCUT && g_ui.result.ok && strcmp(g_ui.result.id, "vscode") == 0);
    CHECK(s_stored[UI_PC_RESULT] == 1);

    // Every store happened with the display lock held.
    CHECK(s_stored_unlocked == 0);
}

static void test_unknown_and_rejected_messages_change_nothing(void)
{
    reset();
    ui_model_t before = g_ui;
    CHECK(!send("from_the_future", "{\"x\":1}"));
    CHECK(!send("hello", "{\"token\":\"x\"}"));  // sign-in is not a row: hub_session.c handles it
    CHECK(!send("action_result", "{\"kind\":\"teleport\",\"id\":\"a\",\"ok\":true}"));  // a kind from a newer companion
    CHECK(!send("action_result", "{\"kind\":\"media\",\"ok\":true}"));  // no id
    CHECK(memcmp(&before, &g_ui, sizeof(g_ui)) == 0);
    for (int k = 0; k < UI_PC_COUNT; k++) CHECK(s_stored[k] == 0);
}

// ---- lists are capped, NULL empties -----------------------------------------------------------
static void test_lists_are_capped(void)
{
    reset();
    ui_shortcut_t many[UI_MAX_SHORTCUTS + 2] = {0};
    ui_set_shortcuts(many, UI_MAX_SHORTCUTS + 2);
    CHECK(g_ui.n_shortcuts == UI_MAX_SHORTCUTS);
    ui_set_shortcuts(NULL, 3);
    CHECK(g_ui.n_shortcuts == 0);
    ui_light_t lights[UI_MAX_LIGHTS] = {0};
    ui_set_lights(lights, 99);
    CHECK(g_ui.n_lights == UI_MAX_LIGHTS);
    ui_set_lights(lights, -1);
    CHECK(g_ui.n_lights == 0);
    ui_site_t sites[UI_MAX_SITES] = {0};
    ui_set_sites(sites, 99);
    CHECK(g_ui.n_sites == UI_MAX_SITES);
    ui_countdown_t events[UI_MAX_COUNTDOWNS] = {0};
    ui_set_countdowns(events, 99);
    CHECK(g_ui.n_countdowns == UI_MAX_COUNTDOWNS);
    // A session count outside the array never gets through.
    ui_claude_t c = {.n_sessions = UI_CLAUDE_SESSIONS + 1};
    ui_set_claude(&c);
    CHECK(g_ui.claude.n_sessions == 0);
    c.n_sessions = -1;
    ui_set_claude(&c);
    CHECK(g_ui.claude.n_sessions == 0);
    ui_set_claude(NULL);
    ui_set_github(NULL);
    ui_set_transit(NULL);
    CHECK(g_ui.claude.n_sessions == 0 && g_ui.github.total == 0 && g_ui.transit.n_lines == 0);
    CHECK(g_ui.github.n_repos == 0 && g_ui.github.actions_used == -1);  // gone with the computer: unknown, not 0
}

static void test_stats_history(void)
{
    reset();
    memset(g_ui.hist, 255, sizeof(g_ui.hist));
    for (int i = 0; i < UI_CHART_POINTS; i++) g_ui.net_hist[0][i] = g_ui.net_hist[1][i] = -1;
    for (int i = 1; i <= UI_CHART_POINTS + 5; i++) {
        ui_stats_t s = {.cpu_load = (float)(i % 100), .ram_pct = 250, .gpu_load = -1, .net_down_kbps = (float)i, .net_up_kbps = -1};
        ui_set_stats(&s);
    }
    // Oldest first: the last sample is at the end, the first five have fallen off.
    CHECK(g_ui.hist[0][UI_CHART_POINTS - 1] == (UI_CHART_POINTS + 5) % 100 && g_ui.hist[0][0] == 6);
    CHECK(g_ui.hist[1][UI_CHART_POINTS - 1] == 100);  // over 100 % is drawn as 100
    CHECK(g_ui.hist[2][0] == 255);                    // unknown stays "none"
    CHECK(g_ui.net_hist[0][0] == 6 && g_ui.net_hist[1][UI_CHART_POINTS - 1] == -1);
}

static void test_disk_pct(void)
{
    ui_stats_t s = {.disk_used_gb = 250, .disk_total_gb = 1000};
    CHECK(ui_disk_pct(&s) == 25);
    s.disk_used_gb = 1200;
    CHECK(ui_disk_pct(&s) == 100);
    s.disk_used_gb = 0;
    CHECK(ui_disk_pct(&s) == 0);
    s.disk_used_gb = -1;  // unknown: not an empty disk
    CHECK(ui_disk_pct(&s) == -1);
    s = (ui_stats_t){.disk_used_gb = 5};
    CHECK(ui_disk_pct(&s) == -1);
}

// While the screen is dark the computer sends `stats` every 2 s instead of every second. The
// charts show the last minute, one sample a second: such a message fills both of its seconds.
static void test_stats_every_two_seconds_still_fill_a_minute(void)
{
    reset();
    memset(g_ui.hist, 255, sizeof(g_ui.hist));
    const struct { uint32_t after; int cpu; } SENT[] = {{0, 10}, {1000, 20}, {2000, 30}, {1300, 40}, {60000, 50}};
    for (size_t i = 0; i < sizeof(SENT) / sizeof(SENT[0]); i++) {
        s_now += SENT[i].after;
        ui_stats_t s = {.cpu_load = (float)SENT[i].cpu, .ram_pct = -1, .gpu_load = -1, .net_down_kbps = (float)SENT[i].cpu, .net_up_kbps = -1};
        ui_set_stats(&s);
    }
    // Only the 2 s one counts twice: a late one doesn't, nor the first after the computer was away.
    const int WANT[] = {255, 10, 20, 30, 30, 40, 50};
    const int N = sizeof(WANT) / sizeof(WANT[0]);
    for (int i = 0; i < N; i++) CHECK(g_ui.hist[0][UI_CHART_POINTS - N + i] == WANT[i]);
    for (int i = 1; i < N; i++) CHECK(g_ui.net_hist[0][UI_CHART_POINTS - N + i] == WANT[i]);
}

// The computer was gone long enough to be forgotten: the seconds without it are a hole in the charts,
// never the samples from before it joined to the new ones. Another computer starts with empty ones.
static void test_stats_after_an_absence(void)
{
    reset();
    ui_model_forget_stats();
    ui_stats_t s = {.cpu_load = 10, .ram_pct = -1, .gpu_load = -1, .net_down_kbps = 10, .net_up_kbps = -1};
    ui_set_stats(&s);
    ui_model_forget_pc();
    s_now += 8000;
    s.cpu_load = s.net_down_kbps = 20;
    ui_set_stats(&s);
    const uint8_t *cpu = g_ui.hist[0] + UI_CHART_POINTS;
    const float *down = g_ui.net_hist[0] + UI_CHART_POINTS;
    CHECK(cpu[-1] == 20 && cpu[-9] == 10 && down[-1] == 20 && down[-9] == 10);
    for (int i = 2; i <= 8; i++) CHECK(cpu[-i] == 255 && down[-i] == -1);

    ui_model_forget_pc();
    s_now += 3600 * 1000;
    ui_set_stats(&s);
    CHECK(cpu[-1] == 20);
    for (int i = 2; i <= UI_CHART_POINTS; i++) CHECK(cpu[-i] == 255 && down[-i] == -1);

    ui_model_forget_stats();
    CHECK(!g_ui.have_stats && !g_ui.stats_ever && cpu[-1] == 255 && down[-1] == -1);
    s_now += 3600 * 1000;
    ui_set_stats(&s);
    CHECK(cpu[-1] == 20 && cpu[-2] == 255);
}

// "Up next": the fewest days left; unknown days (< 0) only when nothing else is known.
static void test_countdown_next(void)
{
    reset();
    CHECK(ui_countdown_next() == NULL);
    ui_countdown_t cd[3] = {{"Unknown", -1, 1, 1, 0}, {"Later", 12, 1, 1, 0}, {"Soon", 3, 1, 1, 0}};
    ui_set_countdowns(cd, 3);
    CHECK(strcmp(ui_countdown_next()->title, "Soon") == 0);
    ui_set_countdowns(cd, 1);
    CHECK(strcmp(ui_countdown_next()->title, "Unknown") == 0);
}

// ---- a seek asked for on the board stays shown until the computer agrees --------------------
static void test_seek_pending(void)
{
    reset();
    media_at(10, 40);
    int want = 120;
    CHECK(ui_model_seek(&want) && want == 120);
    CHECK(g_ui.media.pos_s == 120 && g_ui.media.seek.pending);

    // A message already on its way still has the old position: keep showing what was asked.
    s_now += 500;
    media_at(11, 40);
    CHECK(g_ui.media.pos_s == 120 && g_ui.media.seek.pending && g_ui.media.reported_pos == 11);

    // The player reports a position near it: the computer's word again.
    s_now += 500;
    media_at(122, 40);
    CHECK(g_ui.media.pos_s == 122 && !g_ui.media.seek.pending);

    // Clamped to the track; refused when the player can't seek.
    want = 9999;
    CHECK(ui_model_seek(&want) && want == 200);
    want = -5;
    CHECK(ui_model_seek(&want) && want == 0);
    CHECK(send("media", "{\"playing\":true,\"title\":\"Song\",\"position_s\":5,\"duration_s\":200}"));
    CHECK(!g_ui.media.can_seek && !g_ui.media.seek.pending);
    int shown = g_ui.media.pos_s;
    want = 50;
    CHECK(!ui_model_seek(&want) && want == 50 && g_ui.media.pos_s == shown);
}

static void test_seek_never_confirmed(void)
{
    reset();
    media_at(10, 40);
    int want = 120;
    CHECK(ui_model_seek(&want));
    // Nothing new from a player that ignored it: within the wait nothing changes...
    s_now += UI_SEEK_PENDING_MS;
    CHECK(!ui_model_tick(false) && g_ui.media.seek.pending && g_ui.media.pos_s == 120);
    // ...then back to what it last reported, moved on by the time since (it is playing).
    s_now += 1;
    CHECK(ui_model_tick(false));
    CHECK(!g_ui.media.seek.pending && g_ui.media.pos_s == 10 + (UI_SEEK_PENDING_MS + 1) / 1000);

    // A late `media` after the wait also ends it, whatever position it carries.
    CHECK(ui_model_seek(&want));
    s_now += UI_SEEK_PENDING_MS + 1;
    media_at(30, 40);
    CHECK(!g_ui.media.seek.pending && g_ui.media.pos_s == 30);
}

static void test_seek_ends_with_the_track_or_a_refusal(void)
{
    reset();
    media_at(10, 40);
    int want = 120;
    CHECK(ui_model_seek(&want));
    CHECK(send("media", "{\"playing\":true,\"title\":\"Next song\",\"position_s\":0,\"duration_s\":180,\"can_seek\":true}"));
    CHECK(!g_ui.media.seek.pending && g_ui.media.pos_s == 0);

    // The player said no: stop pretending, and show what it last reported again (a paused
    // player sends no `media` message after a refusal). Only the request it refused.
    media_at(10, 40);
    CHECK(ui_model_seek(&want));
    int vol = 70;
    CHECK(ui_model_volume(&vol));
    s_now += 2000;
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"seek:120\",\"ok\":false,\"error\":\"no player\"}"));
    CHECK(!g_ui.media.seek.pending && g_ui.media.pos_s == 12);  // 10, and the 2 s it kept playing
    CHECK(g_ui.media.vol.pending && g_ui.media.volume == 70);
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"volume:70\",\"ok\":false}"));
    CHECK(!g_ui.media.vol.pending && g_ui.media.volume == 40);
    // A refusal that comes after the player's own word changes nothing.
    media_at(50, 55);
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"seek:120\",\"ok\":false}"));
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"volume:70\",\"ok\":false}"));
    CHECK(g_ui.media.pos_s == 50 && g_ui.media.volume == 55);
    // A success leaves a pending request to the next `media` message.
    CHECK(ui_model_seek(&want));
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"seek:120\",\"ok\":true}"));
    CHECK(g_ui.media.seek.pending && g_ui.media.pos_s == 120);
}

// Two asks in a row: the answer to the older one (a refusal that came late) must not drop the newer.
static void test_an_older_refusal_keeps_the_newer_ask(void)
{
    reset();
    media_at(10, 40);
    int a = 60, b = 90;
    CHECK(ui_model_volume(&a));
    CHECK(ui_model_volume(&b));
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"volume:60\",\"ok\":false}"));
    CHECK(g_ui.media.vol.pending && g_ui.media.volume == 90);  // the newer one is still waiting
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"volume:90\",\"ok\":false}"));
    CHECK(!g_ui.media.vol.pending && g_ui.media.volume == 40);
    int s1 = 100, s2 = 150;
    CHECK(ui_model_seek(&s1));
    CHECK(ui_model_seek(&s2));
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"seek:100\",\"ok\":false}"));
    CHECK(g_ui.media.seek.pending && g_ui.media.pos_s == 150);
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"seek:150\",\"ok\":false}"));
    CHECK(!g_ui.media.seek.pending && g_ui.media.pos_s == 10);
}

static void media_modes(const char *modes)
{
    char buf[200];
    snprintf(buf, sizeof(buf), "{\"playing\":true,\"title\":\"Song\"%s}", modes);
    CHECK(send("media", buf));
}

// Shuffle and repeat: shown as asked until the player agrees, refuses or the wait is over.
static void test_shuffle_and_repeat(void)
{
    reset();
    media_modes("");
    CHECK(g_ui.media.shuffle.shown == -1 && ui_model_shuffle() == -1 && ui_model_repeat() == -1);  // not offered
    CHECK(!g_ui.media.shuffle.pending);
    media_modes(",\"shuffle\":false,\"repeat\":\"off\"");
    CHECK(g_ui.media.shuffle.shown == 0 && g_ui.media.repeat.shown == UI_REPEAT_OFF);

    CHECK(ui_model_shuffle() == 1 && g_ui.media.shuffle.pending);
    media_modes(",\"shuffle\":false,\"repeat\":\"off\"");  // was already on its way
    CHECK(g_ui.media.shuffle.shown == 1 && g_ui.media.shuffle.pending);
    media_modes(",\"shuffle\":true,\"repeat\":\"off\"");
    CHECK(g_ui.media.shuffle.shown == 1 && !g_ui.media.shuffle.pending);

    // Off, all, one, off.
    CHECK(ui_model_repeat() == UI_REPEAT_ALL && ui_model_repeat() == UI_REPEAT_ONE && g_ui.media.repeat.pending);
    // The refusal of the first tap leaves the second one's wait alone; its own ends it.
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"repeat:all\",\"ok\":false}"));
    CHECK(g_ui.media.repeat.shown == UI_REPEAT_ONE && g_ui.media.repeat.pending);
    CHECK(send("action_result", "{\"kind\":\"media\",\"id\":\"repeat:one\",\"ok\":false}"));
    CHECK(g_ui.media.repeat.shown == UI_REPEAT_OFF && !g_ui.media.repeat.pending);

    // Never confirmed: back to the player's word, and the pages are told once.
    CHECK(ui_model_shuffle() == 0);
    s_now += UI_MODE_PENDING_MS;
    CHECK(!ui_model_tick(false) && g_ui.media.shuffle.shown == 0);
    s_now += 1;
    CHECK(ui_model_tick(false) && g_ui.media.shuffle.shown == 1 && !g_ui.media.shuffle.pending);
    CHECK(!ui_model_tick(false));

    // Another player that offers neither: gone, whatever was pending.
    CHECK(ui_model_shuffle() == 0);
    media_modes("");
    CHECK(g_ui.media.shuffle.shown == -1 && !g_ui.media.shuffle.pending && g_ui.media.repeat.shown == -1);
    CHECK(strcmp(ui_repeat_word(UI_REPEAT_OFF), "off") == 0 && strcmp(ui_repeat_word(UI_REPEAT_ALL), "all") == 0 &&
          strcmp(ui_repeat_word(UI_REPEAT_ONE), "one") == 0);
}

// The player stops taking seeks (or volume changes) while one is on its way: the asked-for
// value must not stay on screen as if it had been confirmed.
static void test_pending_ends_when_the_player_can_no_longer_do_it(void)
{
    reset();
    media_at(10, 40);
    int want = 120, vol = 70;
    CHECK(ui_model_seek(&want) && ui_model_volume(&vol));
    s_now += 500;
    CHECK(send("media", "{\"playing\":true,\"title\":\"Song\",\"artist\":\"Band\",\"position_s\":11,\"duration_s\":200}"));
    CHECK(!g_ui.media.can_seek && !g_ui.media.seek.pending && g_ui.media.pos_s == 11);
    CHECK(!g_ui.media.can_volume && !g_ui.media.vol.pending && g_ui.media.volume == -1);
    // Nothing left for the timer to drop later.
    s_now += UI_SEEK_PENDING_MS + 1;
    CHECK(!ui_model_tick(false) && g_ui.media.pos_s == 11);
}

static void test_volume_pending(void)
{
    reset();
    media_at(10, 40);
    int want = 130;
    CHECK(ui_model_volume(&want) && want == 100);
    want = 70;
    CHECK(ui_model_volume(&want));
    CHECK(g_ui.media.volume == 70 && g_ui.media.vol.pending && g_ui.media.vol.asked == 70);
    // The old volume is still on its way: keep showing 70.
    media_at(11, 40);
    CHECK(g_ui.media.volume == 70 && g_ui.media.vol.pending && g_ui.media.vol.reported == 40);
    // Within one step of what was asked: agreed.
    media_at(12, 69);
    CHECK(g_ui.media.volume == 69 && !g_ui.media.vol.pending);

    // Never confirmed: back to what the computer last said.
    want = 20;
    CHECK(ui_model_volume(&want));
    s_now += UI_VOL_PENDING_MS + 1;
    CHECK(ui_model_tick(false) && g_ui.media.volume == 69 && !g_ui.media.vol.pending);

    // A computer that can't set the volume: refused, and unknown is -1, never 0.
    CHECK(send("media", "{\"playing\":true,\"title\":\"Song\",\"position_s\":5,\"duration_s\":200}"));
    CHECK(g_ui.media.volume == -1 && !g_ui.media.can_volume);
    CHECK(!ui_model_volume(&want));
}

// Lyrics belong to one track: the same track (a position update) keeps them, another one or none
// drops them, and an instrumental gap ("" line) keeps the page laid out for lyrics.
static void test_lyrics_follow_the_track(void)
{
    reset();
    CHECK(send("media", MEDIA_PLAYING));
    CHECK(send("lyrics", "{\"line\":\"\",\"next\":\"First\"}"));
    CHECK(!g_ui.lyrics.active && strcmp(g_ui.lyrics.next, "First") == 0);  // nothing sung yet
    CHECK(send("lyrics", "{\"line\":\"First\",\"next\":\"Second\"}"));
    CHECK(g_ui.lyrics.active);
    media_at(12, 40);  // same track, a new position
    CHECK(g_ui.lyrics.active && strcmp(g_ui.lyrics.line, "First") == 0);
    CHECK(send("lyrics", "{\"line\":\"\",\"next\":\"\"}"));  // an instrumental gap
    CHECK(g_ui.lyrics.active && !g_ui.lyrics.line[0]);
    CHECK(send("lyrics", "{\"line\":\"Again\"}"));
    CHECK(strcmp(g_ui.lyrics.line, "Again") == 0 && !g_ui.lyrics.next[0]);
    CHECK(send("media", "{\"playing\":true,\"title\":\"Other\",\"artist\":\"Band\"}"));
    CHECK(!g_ui.lyrics.active && !g_ui.lyrics.line[0] && !g_ui.lyrics.next[0]);
    CHECK(send("lyrics", "{\"line\":\"Hey\"}"));
    CHECK(send("media", "{\"playing\":false}"));  // nothing playing
    CHECK(!g_ui.lyrics.active && !g_ui.lyrics.line[0]);
    CHECK(send("lyrics", "{\"line\":5}"));        // a wrong type is an empty line, not a crash
    CHECK(!g_ui.lyrics.active);
}

static void test_tick_advances_a_playing_track(void)
{
    reset();
    media_at(198, 40);
    CHECK(!ui_model_tick(true) && g_ui.media.pos_s == 199);
    CHECK(!ui_model_tick(false) && g_ui.media.pos_s == 199);  // not the 1 s timer: no second added
    ui_model_tick(true);
    ui_model_tick(true);
    CHECK(g_ui.media.pos_s == 200);  // never past the end
    CHECK(send("media", "{\"playing\":false,\"title\":\"Song\",\"position_s\":50,\"duration_s\":200}"));
    ui_model_tick(true);
    CHECK(g_ui.media.pos_s == 50);  // paused
    // No track: nothing is playing, whatever the message said.
    CHECK(send("media", "{\"playing\":false}"));
    CHECK(!g_ui.media.has_track && g_ui.media.title[0] == 0 && g_ui.media.dur_s == 0);
}

// ---- taps on lights (the tap ledger, ui_taps.h) ------------------------------------------------
// What the user sees: a tapped light is pending until the companion shows it the way the tap
// asked, goes back to what was reported when it is refused or nothing comes, and a second tap
// while pending does nothing.
static void lights_msg(const char *json) { CHECK(send("lights", json)); }
#define ID(i) (g_ui.lights[i].id)  // the light at that place now

static const char *DESK_ON =
    "{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":80},"
    "{\"id\":\"strip\",\"name\":\"Strip\",\"on\":false}]}";
static const char *DESK_OFF =
    "{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":false,\"brightness\":80},"
    "{\"id\":\"strip\",\"name\":\"Strip\",\"on\":false}]}";

static void test_taps(void)
{
    reset();
    lights_msg(DESK_ON);
    CHECK(ui_taps_pending_mask() == 0 && !ui_taps_busy());

    // Tapped: pending, wanting "off"; the model still holds what the companion reported.
    const char *act = ui_taps_tap(ID(0), TAP_TOGGLE, 0, 0);
    CHECK(act && strcmp(act, "desk:toggle") == 0);
    CHECK(ui_taps_pending(ID(0)) && !ui_taps_pending(ID(1)) && ui_taps_want(ID(0)) == 0 && ui_taps_busy());
    CHECK(g_ui.lights[0].on == 1);
    // A second tap while it is pending is ignored (it would undo the first)...
    CHECK(ui_taps_tap(ID(0), TAP_TOGGLE, 1, 0) == NULL);
    // ...another light is its own.
    CHECK(ui_taps_tap(ID(1), TAP_SET, 1, 0) != NULL && ui_taps_pending_mask() == 3);
    CHECK(ui_taps_tap(ID(1), TAP_SET, 1, 0) == NULL);  // the same on again: ignored
    CHECK(ui_taps_tap("nobody", TAP_TOGGLE, 0, 0) == NULL && ui_taps_tap(NULL, TAP_TOGGLE, 0, 0) == NULL);

    // A lights message that doesn't match yet keeps it pending.
    s_now += 1000;
    lights_msg(DESK_ON);
    CHECK(ui_taps_pending(ID(0)) && ui_taps_pending(ID(1)));
    // The companion shows the desk lamp off: that one settles, the strip stays.
    lights_msg(DESK_OFF);
    CHECK(!ui_taps_pending(ID(0)) && ui_taps_pending(ID(1)) && ui_tap(ID(0))->state == TAP_NONE);
    CHECK(ui_taps_tap(ID(0), TAP_TOGGLE, 1, 0) != NULL);  // free to tap again

    // No answer: after 5 s it times out to "no response" (back to what was reported), then goes.
    // The strip was tapped 1 s before the desk lamp.
    s_now += TAP_PENDING_MS - 1001;
    CHECK(ui_taps_tick() == 0 && ui_taps_pending_mask() == 3);
    s_now += 1;
    CHECK(ui_taps_tick() == 2 && ui_taps_pending_mask() == 1);
    s_now += 1000;
    CHECK(ui_taps_tick() == 1 && ui_taps_pending_mask() == 0);
    CHECK(ui_tap(ID(0))->state == TAP_FAILED && !ui_tap(ID(0))->refused && g_ui.lights[0].on == 0);
    s_now += TAP_FAILED_MS;
    CHECK(ui_taps_tick() == 3 && !ui_taps_busy());

    // A scene reads "Sent" for a while: until then a second tap is a double tap, and runs nothing.
    lights_msg("{\"lights\":[{\"id\":\"movie\",\"name\":\"Movie time\",\"kind\":\"scene\"}]}");
    act = ui_taps_tap(ID(0), TAP_RUN, -1, 0);
    CHECK(act && strcmp(act, "movie:run") == 0 && ui_tap(ID(0))->state == TAP_SENT && !ui_taps_pending(ID(0)));
    s_now += 300;
    CHECK(ui_taps_tap(ID(0), TAP_RUN, -1, 0) == NULL);
    s_now += TAP_SENT_MS - 300;
    CHECK(ui_taps_tick() == 1 && ui_taps_tap(ID(0), TAP_RUN, -1, 0) != NULL);  // again on purpose
    s_now += TAP_SENT_MS;
    ui_taps_tick();

    // A colour: pending until the light shows it (within the tolerance), refused by the companion.
    lights_msg("{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"can_color\":true,\"color\":\"#FFFFFF\"}]}");
    act = ui_taps_tap(ID(0), TAP_RGB, -1, 0xFF7A00);
    CHECK(act && strcmp(act, "desk:rgb:FF7A00") == 0 && ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"can_color\":true,\"color\":\"#FF8000\"}]}");
    CHECK(!ui_taps_pending(ID(0)));  // within 8 per channel
    ui_action_result_t res = {.kind = UI_ACT_LIGHT, .ok = false};
    snprintf(res.id, sizeof(res.id), "desk:rgb:112233");
    snprintf(res.error, sizeof(res.error), "%s", "unknown id");
    ui_taps_tap(ID(0), TAP_RGB, -1, 0x00FF00);
    CHECK(ui_taps_pending(ID(0)));
    uint32_t refusals = ui_taps_refusals();
    ui_action_result(&res);  // another action's refusal changes nothing...
    CHECK(ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_PENDING && ui_taps_refusals() == refusals);
    snprintf(res.id, sizeof(res.id), "desk:rgb:00FF00");
    res.ok = true;
    ui_action_result(&res);  // ...and an ok changes nothing: the light must show it
    CHECK(ui_taps_pending(ID(0)));
    res.ok = false;
    ui_action_result(&res);  // refused: back to what was reported
    CHECK(!ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_FAILED && ui_tap(ID(0))->refused);
    CHECK(ui_taps_refusals() == refusals + 1);  // pages redraw for this one only
    CHECK(strcmp(ui_tap(ID(0))->reason, "unknown id") == 0);

    // A light that can't report its state only ever gets "Sent", never "On".
    lights_msg("{\"lights\":[{\"id\":\"hall\",\"name\":\"Hall\",\"on\":null,\"can_on_off\":true}]}");
    CHECK(ui_taps_tap(ID(0), TAP_SET, 1, 0) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"hall\",\"name\":\"Hall\",\"on\":null,\"can_on_off\":true}]}");
    CHECK(!ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_SENT);

    // The list changing under a tap drops it; the computer leaving clears everything.
    lights_msg(DESK_ON);
    CHECK(ui_taps_tap(ID(1), TAP_TOGGLE, 1, 0) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true}]}");
    CHECK(ui_taps_pending_mask() == 0);
    CHECK(ui_taps_tap(ID(0), TAP_TOGGLE, 0, 0) != NULL);
    ui_model_forget_pc();
    CHECK(!ui_taps_busy());
}

// An entry belongs to its light by id: a reordered or shortened list keeps it, and a press holds the
// light it began on.
static void test_taps_follow_the_light(void)
{
    reset();
    lights_msg(DESK_ON);
    CHECK(ui_taps_tap(ID(1), TAP_TOGGLE, 1, 0) != NULL);  // the strip
    // The same lights the other way round, nothing else changed: still the strip's, at its new place.
    lights_msg("{\"lights\":[{\"id\":\"strip\",\"name\":\"Strip\",\"on\":false},"
               "{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":80}]}");
    CHECK(ui_taps_pending(ID(0)) && !ui_taps_pending(ID(1)) && ui_taps_pending_mask() == 1 && ui_tap(ID(0))->state == TAP_PENDING);
    CHECK(ui_taps_want(ID(0)) == 1 && ui_tap(ID(1))->state == TAP_NONE);
    // A second toggle is still a double tap, wherever the light is.
    CHECK(ui_taps_tap(ID(0), TAP_TOGGLE, 1, 0) == NULL);
    // The light answers: settled at its new place, the other one untouched.
    lights_msg("{\"lights\":[{\"id\":\"strip\",\"name\":\"Strip\",\"on\":true},"
               "{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":80}]}");
    CHECK(ui_taps_pending_mask() == 0 && !ui_taps_busy());

    // A light in front pushes it down; a refusal and the timeout find it there.
    lights_msg(DESK_ON);
    CHECK(ui_taps_tap(ID(0), TAP_RGB, -1, 0x00FF00) != NULL);  // the desk
    lights_msg("{\"lights\":[{\"id\":\"new\",\"on\":true},{\"id\":\"strip\",\"on\":false},"
               "{\"id\":\"desk\",\"name\":\"Desk\",\"on\":true,\"brightness\":80}]}");
    CHECK(ui_tap(ID(2))->state == TAP_PENDING && ui_tap(ID(0))->state == TAP_NONE);
    ui_action_result_t res = {.kind = UI_ACT_LIGHT, .ok = false};
    snprintf(res.id, sizeof(res.id), "desk:rgb:00FF00");
    snprintf(res.error, sizeof(res.error), "refused");
    CHECK(ui_taps_refuse(&res) == 4 && ui_tap(ID(2))->state == TAP_FAILED && ui_tap(ID(2))->refused);
    s_now += TAP_FAILED_MS;
    CHECK(ui_taps_tick() == 4 && !ui_taps_busy());

    // Dropped only when its light is gone.
    CHECK(ui_taps_tap(ID(2), TAP_TOGGLE, 0, 0) != NULL);
    lights_msg(DESK_ON);
    CHECK(ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"strip\",\"on\":false}]}");
    CHECK(ui_taps_pending_mask() == 0 && !ui_taps_busy());

    // A finger goes down on light 1 (the strip), the list is reordered, the finger lifts: it is still the strip.
    lights_msg(DESK_ON);
    CHECK(ui_taps_held() == NULL);  // nothing held
    ui_taps_hold(ID(1));
    lights_msg("{\"lights\":[{\"id\":\"strip\",\"on\":false},{\"id\":\"desk\",\"on\":true}]}");
    CHECK(ui_taps_held() == &g_ui.lights[0]);
    // ...or shortened so that it is gone: nobody takes its place.
    ui_taps_hold(ID(0));
    lights_msg("{\"lights\":[{\"id\":\"desk\",\"on\":true}]}");
    CHECK(ui_taps_held() == NULL);
    ui_taps_hold(NULL);  // no light there: nothing held
    CHECK(ui_taps_held() == NULL);
    // The computer left and came back between the press and the click: the press is over, also when
    // the same light is there again.
    ui_taps_hold(ID(0));
    CHECK(ui_taps_held() == &g_ui.lights[0]);
    ui_model_forget_pc();
    lights_msg(DESK_ON);
    CHECK(ui_taps_held() == NULL);
}

// A group card: a tap names on or off, and is pending until the group agrees.
static const char *GROUP_MIXED =
    "{\"lights\":[{\"id\":\"living\",\"name\":\"Living\",\"on\":true,\"brightness\":60,\"can_on_off\":true,"
    "\"group\":{\"count\":3,\"on\":1,\"missing\":0}}]}";

static void test_group_taps(void)
{
    reset();
    lights_msg(GROUP_MIXED);
    CHECK(g_ui.lights[0].group_count == 3 && g_ui.lights[0].group_on == 1);
    // Turn on: still mixed is not done, every member on is.
    const char *act = ui_taps_tap(ID(0), TAP_SET, 1, 0);
    CHECK(act && strcmp(act, "living:on") == 0 && ui_taps_pending(ID(0)));
    lights_msg(GROUP_MIXED);
    CHECK(ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"can_on_off\":true,\"group\":{\"count\":3,\"on\":2,\"missing\":0}}]}");
    CHECK(ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"can_on_off\":true,\"group\":{\"count\":3,\"on\":3,\"missing\":0}}]}");
    CHECK(!ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_NONE);
    // Turn off: done only when none is on.
    CHECK(ui_taps_tap(ID(0), TAP_SET, 0, 0) != NULL && ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"can_on_off\":true,\"group\":{\"count\":3,\"on\":1,\"missing\":0}}]}");
    CHECK(ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":false,\"can_on_off\":true,\"group\":{\"count\":3,\"on\":0,\"missing\":0}}]}");
    CHECK(!ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_NONE);
    // A member that doesn't answer is not waited for: 2 of 3 answer, both on.
    CHECK(ui_taps_tap(ID(0), TAP_SET, 1, 0) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"can_on_off\":true,\"group\":{\"count\":3,\"on\":2,\"missing\":1}}]}");
    CHECK(!ui_taps_pending(ID(0)));
    // Nobody answers: it stays pending and times out as "No response".
    CHECK(ui_taps_tap(ID(0), TAP_SET, 0, 0) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":null,\"link\":\"unreachable\",\"can_on_off\":true,"
               "\"group\":{\"count\":3,\"on\":0,\"missing\":3}}]}");
    CHECK(ui_taps_pending(ID(0)));
    s_now += TAP_PENDING_MS;
    CHECK(ui_taps_tick() == 1 && ui_tap(ID(0))->state == TAP_FAILED && !ui_tap(ID(0))->refused);
    // Brightness and colour confirm as for a light.
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"brightness\":60,\"can_color\":true,\"can_on_off\":true,"
               "\"group\":{\"count\":2,\"on\":2,\"missing\":0}}]}");
    CHECK(ui_taps_tap(ID(0), TAP_BRI, -1, 30) != NULL && ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"brightness\":30,\"can_on_off\":true,"
               "\"group\":{\"count\":2,\"on\":2,\"missing\":0}}]}");
    CHECK(!ui_taps_pending(ID(0)));
    CHECK(ui_taps_tap(ID(0), TAP_RGB, -1, 0xFF7A00) != NULL && ui_taps_pending(ID(0)));
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":true,\"color\":\"#FF7A00\",\"can_on_off\":true,"
               "\"group\":{\"count\":2,\"on\":2,\"missing\":0}}]}");
    CHECK(!ui_taps_pending(ID(0)));
}

// A refused request on a group fails at once with the reason ("1 of 2 failed"), whatever it asked.
static void test_group_refusals(void)
{
    reset();
    lights_msg(GROUP_MIXED);
    ui_action_result_t res = {.kind = UI_ACT_LIGHT, .ok = false};
    snprintf(res.error, sizeof(res.error), "%s", "1 of 3 failed");
    CHECK(ui_taps_tap(ID(0), TAP_SET, 1, 0) != NULL);
    snprintf(res.id, sizeof(res.id), "%s", "living:on");
    uint32_t refusals = ui_taps_refusals();
    CHECK(ui_taps_refuse(&res) == 1);
    CHECK(ui_tap(ID(0))->state == TAP_FAILED && ui_tap(ID(0))->refused && !strcmp(ui_tap(ID(0))->reason, "1 of 3 failed"));
    CHECK(ui_taps_refusals() == refusals + 1);
    s_now += TAP_FAILED_MS;
    ui_taps_tick();
    CHECK(ui_taps_tap(ID(0), TAP_BRI, -1, 30) != NULL);
    snprintf(res.id, sizeof(res.id), "%s", "living:bri:30");
    CHECK(ui_taps_refuse(&res) == 1 && ui_tap(ID(0))->refused);
    // A plain light's refused on / off still just waits (nothing says the light ignored it).
    lights_msg(DESK_ON);
    CHECK(ui_taps_tap(ID(0), TAP_SET, 0, 0) != NULL);
    snprintf(res.id, sizeof(res.id), "%s", "desk:off");
    CHECK(ui_taps_refuse(&res) == 0 && ui_taps_pending(ID(0)));
    // A group that can't report (a member without state, link OK): any answer settles it as "Sent".
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":null,\"can_on_off\":true,\"group\":{\"count\":2,\"on\":0,\"missing\":0}}]}");
    CHECK(ui_taps_tap(ID(0), TAP_SET, 1, 0) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"living\",\"on\":null,\"can_on_off\":true,\"group\":{\"count\":2,\"on\":0,\"missing\":0}}]}");
    CHECK(!ui_taps_pending(ID(0)) && ui_tap(ID(0))->state == TAP_SENT);
}

// Hide / show: keyed by the entry's id; pending until a later `all` shows the asked `hidden`.
static const char *ALL_SHOWN =
    "{\"lights\":[{\"id\":\"desk\",\"on\":true},{\"id\":\"mom\",\"on\":false}],"
    "\"all\":[{\"id\":\"desk\",\"name\":\"Desk\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"mom\",\"name\":\"Mom\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"dad\",\"name\":\"Dad\",\"hidden\":true,\"group\":false}]}";
static const char *ALL_MOM_HIDDEN =
    "{\"lights\":[{\"id\":\"desk\",\"on\":true}],"
    "\"all\":[{\"id\":\"desk\",\"name\":\"Desk\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"mom\",\"name\":\"Mom\",\"hidden\":true,\"group\":false},"
    "{\"id\":\"dad\",\"name\":\"Dad\",\"hidden\":true,\"group\":false}]}";
// The same list reordered, with an entry inserted in front and mom still shown.
static const char *ALL_REORDERED =
    "{\"lights\":[{\"id\":\"new\",\"on\":true}],"
    "\"all\":[{\"id\":\"new\",\"name\":\"New\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"dad\",\"name\":\"Dad\",\"hidden\":true,\"group\":false},"
    "{\"id\":\"mom\",\"name\":\"Mom\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"desk\",\"name\":\"Desk\",\"hidden\":false,\"group\":false}]}";
static const char *ALL_REORDERED_MOM_HIDDEN =
    "{\"lights\":[{\"id\":\"new\",\"on\":true}],"
    "\"all\":[{\"id\":\"new\",\"name\":\"New\",\"hidden\":false,\"group\":false},"
    "{\"id\":\"dad\",\"name\":\"Dad\",\"hidden\":true,\"group\":false},"
    "{\"id\":\"mom\",\"name\":\"Mom\",\"hidden\":true,\"group\":false},"
    "{\"id\":\"desk\",\"name\":\"Desk\",\"hidden\":false,\"group\":false}]}";

static void test_visibility_taps(void)
{
    reset();
    lights_msg("{\"lights\":[{\"id\":\"desk\"}]}");
    CHECK(!g_ui.has_light_entries && g_ui.n_light_entries == 0);  // no `all`: no Edit
    CHECK(ui_taps_set_hidden("desk", true) == NULL);               // nothing to ask about
    lights_msg(ALL_SHOWN);
    CHECK(g_ui.has_light_entries && g_ui.n_light_entries == 3 && g_ui.light_entries[2].hidden);
    CHECK(ui_taps_set_hidden("nobody", true) == NULL && ui_taps_set_hidden(NULL, true) == NULL);
    CHECK(ui_taps_set_hidden("desk", false) == NULL && !ui_taps_busy());  // already as asked
    const char *act = ui_taps_set_hidden("mom", true);
    CHECK(act && strcmp(act, "mom:hide") == 0 && ui_vis_pending("mom") && !ui_vis_pending("desk") && ui_taps_busy());
    CHECK(ui_taps_set_hidden("mom", true) == NULL);  // a double tap is one request
    lights_msg(ALL_SHOWN);                           // the old list again: still waiting
    CHECK(ui_vis_pending("mom"));
    lights_msg(ALL_MOM_HIDDEN);
    CHECK(!ui_vis_pending("mom") && ui_vis_tap("mom")->state == TAP_NONE && !ui_taps_busy());

    // Nothing comes: "No response" after 5 s, gone after 6 more; the model still says what the companion said.
    act = ui_taps_set_hidden("mom", false);
    CHECK(act && strcmp(act, "mom:show") == 0);
    s_now += TAP_PENDING_MS - 1;
    CHECK(ui_taps_tick_visibility() == 0 && ui_vis_pending("mom"));
    s_now += 1;
    CHECK(ui_taps_tick_visibility() != 0 && ui_vis_tap("mom")->state == TAP_FAILED && !ui_vis_tap("mom")->refused);
    CHECK(g_ui.light_entries[1].hidden && ui_taps_busy());
    CHECK(ui_taps_set_hidden("mom", false) != NULL && ui_vis_pending("mom"));  // may be tried again at once
    s_now += TAP_PENDING_MS;
    ui_taps_tick_visibility();
    s_now += TAP_FAILED_MS;
    ui_taps_tick_visibility();
    CHECK(!ui_taps_busy());

    // A refusal ("board full") fails it at once, with the companion's reason, and counts for pages.
    CHECK(ui_taps_set_hidden("mom", false) != NULL);
    uint32_t refusals = ui_taps_refusals();
    ui_action_result_t res = {.kind = UI_ACT_LIGHT, .ok = false};
    snprintf(res.id, sizeof(res.id), "%s", "mom:hide");  // not what was asked: ignored
    snprintf(res.error, sizeof(res.error), "%s", "board full");
    ui_taps_refuse(&res);
    CHECK(ui_vis_pending("mom") && ui_taps_refusals() == refusals);
    snprintf(res.id, sizeof(res.id), "%s", "mum:show");  // another entry: ignored
    ui_taps_refuse(&res);
    CHECK(ui_vis_pending("mom") && ui_taps_refusals() == refusals);
    snprintf(res.id, sizeof(res.id), "%s", "mom:show");
    CHECK(ui_taps_refuse(&res) == 0);  // the returned bits are lights only
    CHECK(ui_vis_tap("mom")->state == TAP_FAILED && ui_vis_tap("mom")->refused && !strcmp(ui_vis_reason(), "board full"));
    CHECK(ui_taps_refusals() == refusals + 1);

    // Reordered and extended while pending: the request follows the id, not the place.
    reset();
    lights_msg(ALL_SHOWN);
    CHECK(ui_taps_set_hidden("mom", true) != NULL);
    lights_msg(ALL_REORDERED);  // mom is now third, and still shown: waiting
    CHECK(ui_vis_pending("mom") && !ui_vis_pending("dad") && !ui_vis_pending("new"));
    lights_msg(ALL_REORDERED_MOM_HIDDEN);
    CHECK(!ui_taps_busy());
    // The entry gone from a later list, or `all` gone altogether, or the computer leaving: cleared.
    reset();
    lights_msg(ALL_SHOWN);
    CHECK(ui_taps_set_hidden("dad", false) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"desk\"}],\"all\":[{\"id\":\"desk\",\"name\":\"Desk\"}]}");
    CHECK(!ui_taps_busy());
    lights_msg(ALL_SHOWN);
    CHECK(ui_taps_set_hidden("dad", false) != NULL);
    lights_msg("{\"lights\":[{\"id\":\"desk\"}]}");  // a `lights` without `all` while pending
    CHECK(!ui_taps_busy() && !g_ui.has_light_entries && ui_vis_tap("dad")->state == TAP_NONE);
    lights_msg(ALL_SHOWN);
    CHECK(ui_taps_set_hidden("dad", false) != NULL);
    ui_model_forget_pc();
    CHECK(!ui_taps_busy() && !g_ui.has_light_entries && g_ui.n_light_entries == 0);
    // An empty `all` from a companion that takes hide / show still counts as having entries.
    lights_msg("{\"lights\":[],\"all\":[]}");
    CHECK(g_ui.has_light_entries && g_ui.n_light_entries == 0);

    // Two at once, each settling on its own; a fifth finds every slot busy.
    reset();
    lights_msg(ALL_SHOWN);
    CHECK(ui_taps_set_hidden("mom", true) != NULL && ui_taps_set_hidden("dad", false) != NULL);
    CHECK(ui_vis_pending("mom") && ui_vis_pending("dad"));
    lights_msg(ALL_MOM_HIDDEN);  // mom agrees, dad still hidden
    CHECK(!ui_vis_pending("mom") && ui_vis_pending("dad"));
    reset();
    {
        char all[1024] = "{\"lights\":[],\"all\":[";
        for (int i = 0; i < 5; i++) {
            char one[64];
            snprintf(one, sizeof(one), "%s{\"id\":\"e%d\",\"name\":\"E\",\"hidden\":false}", i ? "," : "", i);
            strcat(all, one);
        }
        strcat(all, "]}");
        lights_msg(all);
        for (int i = 0; i < UI_VIS_SLOTS; i++) {
            char id[16];
            snprintf(id, sizeof(id), "e%d", i);
            CHECK(ui_taps_set_hidden(id, true) != NULL);
        }
        CHECK(ui_taps_set_hidden("e4", true) == NULL);               // all four slots busy
        CHECK(ui_taps_set_hidden("e0", false) != NULL);              // an entry that has a slot may change its mind
    }
}

// A scene the light doesn't have is refused before the tap waiting on that light changes.
static void test_tap_bad_scene(void)
{
    reset();
    lights_msg(DESK_ON);
    CHECK(ui_taps_tap(ID(0), TAP_BRI, -1, 40) != NULL && ui_taps_pending(ID(0)));
    CHECK(ui_taps_tap(ID(0), TAP_SCENE, -1, 0) == NULL && ui_taps_tap(ID(0), TAP_SCENE, -1, -1) == NULL);
    CHECK(ui_taps_pending(ID(0)) && ui_tap(ID(0))->verb == TAP_BRI && ui_tap(ID(0))->arg == 40);
    CHECK(strcmp(ui_tap(ID(0))->sent, "desk:bri:40") == 0 && ui_tap(ID(0))->label[0] == 0);
}

// Each kind tells the pages with its own event. A new kind needs its line here too.
static void test_each_kind_has_its_event(void)
{
    static const struct { int kind, ev; } WANT[] = {
        {UI_PC_STATS, UI_EV_STATS},   {UI_PC_MEDIA, UI_EV_MEDIA},           {UI_PC_LYRICS, UI_EV_MEDIA},
        {UI_PC_SHORTCUTS, UI_EV_SHORTCUTS}, {UI_PC_RESULT, UI_EV_RESULT},   {UI_PC_TRANSIT, UI_EV_TRANSIT},
        {UI_PC_GITHUB, UI_EV_GITHUB}, {UI_PC_CLAUDE, UI_EV_CLAUDE},         {UI_PC_LIGHTS, UI_EV_LIGHTS},
        {UI_PC_COUNTDOWNS, UI_EV_AGENDA},   {UI_PC_SITES, UI_EV_AGENDA},    {UI_PC_MIC, UI_EV_SHORTCUTS},
        {UI_PC_INTERNET, UI_EV_INTERNET},   {UI_PC_DISPLAY, UI_EV_DISPLAY},
    };
    CHECK(sizeof(WANT) / sizeof(WANT[0]) == UI_PC_COUNT);
    for (int i = 0; i < UI_PC_COUNT; i++) CHECK(WANT[i].kind == i && ui_pc_event(i) == WANT[i].ev);
}

// ---- the computer goes away -------------------------------------------------------------------
static void test_forget_pc(void)
{
    test_messages_reach_the_model();  // one of everything
    int want = 120, vol = 70;
    CHECK(ui_model_seek(&want) && ui_model_volume(&vol));
    CHECK(ui_taps_tap(ID(0), TAP_TOGGLE, 0, 0) != NULL);  // a tap waiting when the computer leaves
    uint8_t last_cpu = g_ui.hist[0][UI_CHART_POINTS - 1];
    int stored_before[UI_PC_COUNT];
    memcpy(stored_before, s_stored, sizeof(s_stored));

    uint32_t cleared = ui_model_forget_pc();

    // Nothing stale is left...
    CHECK(!g_ui.have_stats);
    CHECK(!g_ui.media.has_track && !g_ui.media.playing && g_ui.media.title[0] == 0 && g_ui.media.artist[0] == 0);
    CHECK(g_ui.media.pos_s == 0 && g_ui.media.dur_s == 0 && !g_ui.media.has_accent);
    CHECK(!g_ui.media.can_seek && !g_ui.media.can_volume && g_ui.media.volume == -1);
    CHECK(!g_ui.media.seek.pending && !g_ui.media.vol.pending);
    CHECK(!g_ui.lyrics.active && !g_ui.lyrics.line[0] && !g_ui.lyrics.next[0]);
    CHECK(g_ui.transit.n_lines == 0 && g_ui.transit.n_deps == 0 && g_ui.transit_tick == 0);
    CHECK(g_ui.github.user[0] == 0 && g_ui.github.total == 0);
    CHECK(g_ui.claude.n_sessions == 0 && !g_ui.claude.five_hour.known);
    CHECK(g_ui.n_lights == 0 && ui_taps_pending_mask() == 0 && !ui_taps_busy() && g_ui.n_countdowns == 0 && g_ui.n_sites == 0);
    // ...but the last numbers stay for "last seen 4 min ago", and so do the shortcuts and the
    // last answer to an action.
    CHECK(g_ui.stats_ever && g_ui.stats.cpu_load == 42 && g_ui.hist[0][UI_CHART_POINTS - 1] == last_cpu);
    CHECK(g_ui.n_shortcuts == 2 && g_ui.result.id[0] != 0);

    CHECK(g_ui.mic == UI_MIC_UNKNOWN && g_ui.internet_tick == 0 && g_ui.internet.n_hist == 0);
    CHECK(g_ui.media.shuffle.shown == -1 && g_ui.media.repeat.shown == -1);
    // A computer that went to sleep behind its dark monitor must not light the board by leaving.
    CHECK(g_ui.pc_display_off);

    // The pages are told by the caller, not here.
    CHECK(memcmp(stored_before, s_stored, sizeof(s_stored)) == 0);
    // Every kind of data a message stored is either cleared or kept on purpose. A new kind
    // that is neither fails here: add its row in ui_model.c.
    const uint32_t kept = (1u << UI_PC_SHORTCUTS) | (1u << UI_PC_RESULT) | (1u << UI_PC_DISPLAY);
    for (int k = 0; k < UI_PC_COUNT; k++) {
        CHECK(s_stored[k] > 0);  // test_messages_reach_the_model sends one of each kind
        CHECK(((cleared | kept) >> k) & 1u);
        CHECK(!((cleared & kept) >> k & 1u));
    }
    // The order the pages hear about it, with countdowns and sites sharing one event.
    static const int ORDER[] = {UI_EV_STATS, UI_EV_MEDIA, UI_EV_TRANSIT, UI_EV_GITHUB, UI_EV_CLAUDE, UI_EV_LIGHTS, UI_EV_AGENDA,
                                UI_EV_SHORTCUTS, UI_EV_INTERNET};
    int n = 0;
    uint32_t told = 0;
    for (int k = 0; k < UI_PC_COUNT; k++) {
        int ev = ui_pc_event(k);
        if (!(cleared & (1u << k)) || (told & (1u << ev))) continue;
        told |= 1u << ev;
        CHECK(n < (int)(sizeof(ORDER) / sizeof(ORDER[0])) && ORDER[n] == ev);
        n++;
    }
    CHECK(n == (int)(sizeof(ORDER) / sizeof(ORDER[0])));
}

int main(void)
{
    test_messages_reach_the_model();
    test_unknown_and_rejected_messages_change_nothing();
    test_lists_are_capped();
    test_stats_history();
    test_stats_after_an_absence();
    test_stats_every_two_seconds_still_fill_a_minute();
    test_disk_pct();
    test_seek_pending();
    test_seek_never_confirmed();
    test_seek_ends_with_the_track_or_a_refusal();
    test_an_older_refusal_keeps_the_newer_ask();
    test_shuffle_and_repeat();
    test_pending_ends_when_the_player_can_no_longer_do_it();
    test_volume_pending();
    test_tick_advances_a_playing_track();
    test_lyrics_follow_the_track();
    test_taps();
    test_taps_follow_the_light();
    test_countdown_next();
    test_tap_bad_scene();
    test_group_taps();
    test_group_refusals();
    test_visibility_taps();
    test_each_kind_has_its_event();
    test_forget_pc();
    printf("model tests passed (%d checks)\n", checks);
    return 0;
}
