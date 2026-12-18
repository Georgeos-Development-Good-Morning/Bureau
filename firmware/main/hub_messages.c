// One row per message type the computer sends once signed in. See hub_messages.h.
//
// Adding a message: its hub_parse_*() (hub_proto.c, with host tests), its ui_set_*()
// (ui_model.c: the UI_PC_* row there says how it is cleared when the computer goes away),
// and a row here.
#include "hub_messages.h"

#include <string.h>

#include "cJSON.h"
#include "hub_proto.h"
#include "ui.h"

// display.h, which needs ESP-IDF headers; the host tests supply their own.
void display_lock(void);
void display_unlock(void);

// Messages are handled one at a time, so one buffer serves them all: several are too big
// for the web server task's stack.
static union {
    ui_stats_t stats;
    struct {
        ui_media_t m;
        char title[HUB_MEDIA_TEXT_LEN], artist[HUB_MEDIA_TEXT_LEN];
    } media;
    struct {
        ui_lyrics_t l;
        char line[HUB_LYRIC_TEXT_LEN], next[HUB_LYRIC_TEXT_LEN];
    } lyrics;
    struct {
        ui_shortcut_t items[UI_MAX_SHORTCUTS];
        int n;
    } shortcuts;
    ui_transit_t transit;
    ui_github_t github;
    struct {
        ui_light_t items[UI_MAX_LIGHTS];
        int n;
        ui_light_entry_t entries[UI_MAX_LIGHT_ENTRIES];
        int n_entries;
    } lights;
    struct {
        ui_countdown_t items[UI_MAX_COUNTDOWNS];
        int n;
    } countdowns;
    struct {
        ui_site_t items[UI_MAX_SITES];
        int n;
    } sites;
    ui_claude_t claude;
    ui_internet_t internet;
    int mic;
    bool display_on;
    ui_action_result_t result;
} s_in;

// parse: `data` into s_in; false = nothing worth storing. store: s_in into the UI.
static bool parse_stats(const cJSON *d) { hub_parse_stats(d, &s_in.stats); return true; }
static void store_stats(void) { ui_set_stats(&s_in.stats); }

static bool parse_media(const cJSON *d)
{
    hub_parse_media(d, &s_in.media.m, s_in.media.title, s_in.media.artist);
    return true;
}
static void store_media(void) { ui_set_media(&s_in.media.m); }

static bool parse_lyrics(const cJSON *d)
{
    hub_parse_lyrics(d, &s_in.lyrics.l, s_in.lyrics.line, s_in.lyrics.next);
    return true;
}
static void store_lyrics(void) { ui_set_lyrics(&s_in.lyrics.l); }

// `config`: the shortcuts. ("lang" is no longer used: the UI is English only.)
static bool parse_config(const cJSON *d) { s_in.shortcuts.n = hub_parse_shortcuts(d, s_in.shortcuts.items); return true; }
static void store_config(void) { ui_set_shortcuts(s_in.shortcuts.items, s_in.shortcuts.n); }

static bool parse_transit(const cJSON *d) { hub_parse_transit(d, &s_in.transit); return true; }
static void store_transit(void) { ui_set_transit(&s_in.transit); }

static bool parse_github(const cJSON *d) { hub_parse_github(d, &s_in.github); return true; }
static void store_github(void) { ui_set_github(&s_in.github); }

static bool parse_lights(const cJSON *d)
{
    s_in.lights.n = hub_parse_lights(d, s_in.lights.items);
    s_in.lights.n_entries = hub_parse_light_entries(d, s_in.lights.entries);
    return true;
}
static void store_lights(void)
{
    ui_set_light_entries(s_in.lights.entries, s_in.lights.n_entries);
    ui_set_lights(s_in.lights.items, s_in.lights.n);
}

static bool parse_countdowns(const cJSON *d) { s_in.countdowns.n = hub_parse_countdowns(d, s_in.countdowns.items); return true; }
static void store_countdowns(void) { ui_set_countdowns(s_in.countdowns.items, s_in.countdowns.n); }

static bool parse_uptime(const cJSON *d) { s_in.sites.n = hub_parse_sites(d, s_in.sites.items); return true; }
static void store_uptime(void) { ui_set_sites(s_in.sites.items, s_in.sites.n); }

static bool parse_claude(const cJSON *d) { hub_parse_claude(d, &s_in.claude); return true; }
static void store_claude(void) { ui_set_claude(&s_in.claude); }

static bool parse_internet(const cJSON *d) { hub_parse_internet(d, &s_in.internet); return true; }
static void store_internet(void) { ui_set_internet(&s_in.internet); }

static bool parse_mic(const cJSON *d) { s_in.mic = hub_parse_mic(d); return true; }
static void store_mic(void) { ui_set_mic(s_in.mic); }

static bool parse_display(const cJSON *d) { return hub_parse_display(d, &s_in.display_on); }
static void store_display(void) { ui_set_display(s_in.display_on); }

static bool parse_action_result(const cJSON *d) { return hub_parse_action_result(d, &s_in.result); }
static void store_action_result(void) { ui_action_result(&s_in.result); }

static const struct {
    const char *type;
    bool (*parse)(const cJSON *data);
    void (*store)(void);
} MESSAGES[] = {
    {"stats", parse_stats, store_stats},
    {"media", parse_media, store_media},
    {"lyrics", parse_lyrics, store_lyrics},
    {"config", parse_config, store_config},
    {"transit", parse_transit, store_transit},
    {"github", parse_github, store_github},
    {"lights", parse_lights, store_lights},
    {"countdowns", parse_countdowns, store_countdowns},
    {"uptime", parse_uptime, store_uptime},
    {"claude", parse_claude, store_claude},
    {"internet", parse_internet, store_internet},
    {"mic", parse_mic, store_mic},
    {"display", parse_display, store_display},
    {"action_result", parse_action_result, store_action_result},
};

bool hub_message_apply(const char *type, const cJSON *data)
{
    for (size_t i = 0; i < sizeof(MESSAGES) / sizeof(MESSAGES[0]); i++) {
        if (strcmp(type, MESSAGES[i].type) != 0) continue;
        if (!MESSAGES[i].parse(data)) return false;
        display_lock();
        MESSAGES[i].store();
        display_unlock();
        return true;
    }
    return false;
}
