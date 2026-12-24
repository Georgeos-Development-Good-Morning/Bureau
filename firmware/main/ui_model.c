// The model and the rules for what the computer sends. See ui_model.h. No LVGL here: this
// file is also built by firmware/tests (test_model.c).
#include "ui_model.h"

#include <stdio.h>
#include <string.h>

#include "hub_proto.h"
#include "ui_actions.h"
#include "ui.h"
#include "ui_age.h"
#include "ui_held.h"
#include "ui_taps.h"
#include "ui_text.h"

ui_model_t g_ui;

// Safe from any task: one aligned bool, read atomically (the web server task reads Debug pages
// and Confirm updates while the UI task may toggle them).
bool settings_on(int key)
{
    if (key < 0 || key >= SET_COUNT) return false;
    return __atomic_load_n(&g_ui.set.on[key], __ATOMIC_ACQUIRE);
}

static uint32_t elapsed(uint32_t since) { return ui_model_now() - since; }

// ---- stats ------------------------------------------------------------------------------------
// One second of the charts' last minute: the model's last UI_CHART_POINTS samples move on by one.
static void chart_second(const ui_stats_t *s)
{
    const float net[2] = {s->net_down_kbps, s->net_up_kbps};
    for (int i = 0; i < 2; i++) {
        memmove(g_ui.net_hist[i], g_ui.net_hist[i] + 1, (UI_CHART_POINTS - 1) * sizeof(float));
        g_ui.net_hist[i][UI_CHART_POINTS - 1] = net[i] >= 0 ? net[i] : -1;
    }
    const float pct[3] = {s->cpu_load, s->ram_pct, s->gpu_load};
    for (int i = 0; i < 3; i++) {
        memmove(g_ui.hist[i], g_ui.hist[i] + 1, UI_CHART_POINTS - 1);
        int v = pct[i] < 0 ? 255 : (int)(pct[i] + 0.5f);
        g_ui.hist[i][UI_CHART_POINTS - 1] = (uint8_t)(v > 100 && v != 255 ? 100 : v);
    }
}

void ui_set_stats(const ui_stats_t *s)
{
    // Every second, or every 2 s while the screen is dark (PROTOCOL.md `screen`): then it stands
    // for both seconds. A longer gap is a computer that was away, not a slower one: once it was gone
    // long enough to be forgotten, the seconds without it are left empty.
    uint32_t gap = elapsed(g_ui.stats_tick);
    if (!g_ui.have_stats && g_ui.stats_ever) {
        static const ui_stats_t none = {.cpu_load = -1, .ram_pct = -1, .gpu_load = -1, .net_down_kbps = -1, .net_up_kbps = -1};
        for (uint32_t s = 1; s <= UI_CHART_POINTS && s * 1000 + 500 <= gap; s++) chart_second(&none);
    }
    bool two = g_ui.have_stats && gap >= 1700 && gap <= 3000;
    g_ui.stats = *s;
    g_ui.have_stats = true;
    g_ui.stats_ever = true;
    g_ui.stats_tick = ui_model_now();
    if (two) chart_second(s);
    chart_second(s);
    ui_model_stored(UI_PC_STATS);
}

void ui_model_forget_stats(void)
{
    g_ui.have_stats = g_ui.stats_ever = false;
    memset(g_ui.hist, 255, sizeof(g_ui.hist));
    for (int i = 0; i < UI_CHART_POINTS; i++) g_ui.net_hist[0][i] = g_ui.net_hist[1][i] = -1;
}

static void clear_stats(void) { g_ui.have_stats = false; }  // the last numbers stay: "last seen"

// ---- media ------------------------------------------------------------------------------------
// A seek asked for here that isn't coming (never confirmed, refused, or the player can't do it
// any more; ui_pending.h has ended the ask): show what the player last reported again. The
// position has moved on by the time since if it is playing.
static void seek_revert(void)
{
    int pos = g_ui.media.reported_pos;
    if (g_ui.media.playing) pos += ui_age_s(ui_model_now(), g_ui.media.reported_tick);
    g_ui.media.pos_s = pos > g_ui.media.dur_s ? g_ui.media.dur_s : pos;
}

static int mode_ask(ui_pending_t *m, int n)
{
    if (m->shown < 0) return -1;
    ui_pending_ask(m, (m->shown + 1) % n, ui_model_now());
    return m->shown;
}

int ui_model_shuffle(void) { return mode_ask(&g_ui.media.shuffle, 2); }
int ui_model_repeat(void) { return mode_ask(&g_ui.media.repeat, UI_REPEAT_COUNT); }

const char *ui_repeat_word(int repeat)
{
    return repeat == UI_REPEAT_ALL ? "all" : repeat == UI_REPEAT_ONE ? "one" : "off";
}

// What the player says of shuffle or repeat (-1: no word, so it is not offered).
static void mode_report(ui_pending_t *p, int said)
{
    ui_pending_report(p, said, p->asked, said >= 0, 0, UI_MODE_PENDING_MS, ui_model_now());
}

void ui_set_media(const ui_media_t *m)
{
    bool has_track = m && m->title && *m->title;
    // The parser keeps HUB_MEDIA_TEXT_LEN; the model keeps less: cut at a whole character.
    char title[UI_TITLE_LEN];
    hub_utf8_copy(title, sizeof(title), has_track ? m->title : "");
    bool same_track = has_track && g_ui.media.has_track && strcmp(title, g_ui.media.title) == 0;
    int pos = has_track ? m->position_s : 0;
    if (pos < 0) pos = 0;
    // Lyrics belong to one track: another track (or none) starts without any.
    if (!same_track) {
        g_ui.lyrics.active = false;
        g_ui.lyrics.line[0] = g_ui.lyrics.next[0] = 0;
    }
    g_ui.media.reported_pos = pos;
    g_ui.media.reported_tick = ui_model_now();
    bool can_seek = has_track && m->can_seek;
    // A seek asked for here: keep showing it until the player reports a position near it
    // (a message already on its way still has the old one), or until it's clearly not coming
    // (another track, a player that no longer seeks, or the wait is over).
    if (ui_pending_report(&g_ui.media.seek, pos, g_ui.media.pos_s, same_track && can_seek, 3, UI_SEEK_PENDING_MS,
                          ui_model_now())) {
        pos = g_ui.media.pos_s;
    }
    g_ui.media.has_track = has_track;
    memcpy(g_ui.media.title, title, sizeof(title));
    hub_utf8_copy(g_ui.media.artist, sizeof(g_ui.media.artist), has_track && m->artist ? m->artist : "");
    g_ui.media.pos_s = pos;
    g_ui.media.dur_s = has_track ? m->duration_s : 0;
    // Volume is the computer's, so it is known with or without a track.
    g_ui.media.can_seek = can_seek;
    g_ui.media.can_volume = m && m->can_volume;
    int vol = m && m->can_volume ? m->volume : -1;
    ui_pending_report(&g_ui.media.vol, vol, g_ui.media.vol.asked, g_ui.media.can_volume, 1, UI_VOL_PENDING_MS,
                      ui_model_now());
    g_ui.media.volume = g_ui.media.vol.shown;
    mode_report(&g_ui.media.shuffle, has_track ? m->shuffle : -1);
    mode_report(&g_ui.media.repeat, has_track ? m->repeat : -1);
    g_ui.media.playing = m && m->playing;
    g_ui.media.has_accent = has_track && m->has_accent;
    g_ui.media.accent = has_track ? m->accent : 0;
    ui_model_stored(UI_PC_MEDIA);
}

void ui_set_lyrics(const ui_lyrics_t *l)
{
    snprintf(g_ui.lyrics.line, sizeof(g_ui.lyrics.line), "%s", l && l->line ? l->line : "");
    snprintf(g_ui.lyrics.next, sizeof(g_ui.lyrics.next), "%s", l && l->next ? l->next : "");
    if (g_ui.lyrics.line[0]) g_ui.lyrics.active = true;
    ui_model_stored(UI_PC_LYRICS);
}

static void clear_lyrics(void)
{
    g_ui.lyrics.active = false;
    g_ui.lyrics.line[0] = g_ui.lyrics.next[0] = 0;
}

static void clear_media(void)
{
    g_ui.media.has_track = g_ui.media.playing = false;
    g_ui.media.title[0] = g_ui.media.artist[0] = 0;
    g_ui.media.pos_s = g_ui.media.dur_s = 0;
    g_ui.media.has_accent = false;
    g_ui.media.can_seek = g_ui.media.can_volume = false;
    g_ui.media.volume = -1;
    g_ui.media.seek.pending = g_ui.media.vol.pending = false;
    g_ui.media.vol.shown = g_ui.media.vol.reported = -1;
    ui_pending_clear(&g_ui.media.shuffle);
    ui_pending_clear(&g_ui.media.repeat);
}

bool ui_model_seek(int *seconds)
{
    if (!g_ui.media.can_seek || g_ui.media.dur_s <= 0) return false;
    if (*seconds < 0) *seconds = 0;
    if (*seconds > g_ui.media.dur_s) *seconds = g_ui.media.dur_s;
    g_ui.media.pos_s = *seconds;
    ui_pending_ask(&g_ui.media.seek, *seconds, ui_model_now());
    return true;
}

bool ui_model_volume(int *pct)
{
    if (!g_ui.media.can_volume) return false;
    *pct = *pct < 0 ? 0 : *pct > 100 ? 100 : *pct;
    ui_pending_ask(&g_ui.media.vol, *pct, ui_model_now());
    g_ui.media.volume = *pct;
    return true;
}

// The ages read from these never come round with the clock (ui_age.h). A transit_tick of 0 is "none".
static void hold_ages(void)
{
    uint32_t now = ui_model_now();
    ui_age_hold(now, &g_ui.stats_tick);
    ui_age_hold(now, &g_ui.media.reported_tick);
    ui_age_hold(now, &g_ui.github_tick);
    ui_age_hold(now, &g_ui.claude_tick);
    if (g_ui.transit_tick) ui_age_hold(now, &g_ui.transit_tick);
    if (g_ui.internet_tick) ui_age_hold(now, &g_ui.internet_tick);
}

bool ui_model_tick(bool second)
{
    hold_ages();
    // The companion only sends `media` when something changes, so the board
    // advances the position itself between messages.
    if (second && g_ui.media.playing && g_ui.media.dur_s > 0 && g_ui.media.pos_s < g_ui.media.dur_s) {
        g_ui.media.pos_s++;
    }
    // A seek or volume change the computer never confirmed (a paused player that ignored
    // it sends nothing new): back to what it last reported.
    const uint32_t now = ui_model_now();
    bool reverted = false;
    if (ui_pending_expired(&g_ui.media.seek, now, UI_SEEK_PENDING_MS)) {
        seek_revert();
        reverted = true;
    }
    if (ui_pending_expired(&g_ui.media.vol, now, UI_VOL_PENDING_MS)) {
        g_ui.media.volume = g_ui.media.vol.shown;
        reverted = true;
    }
    reverted |= ui_pending_expired(&g_ui.media.shuffle, now, UI_MODE_PENDING_MS);
    reverted |= ui_pending_expired(&g_ui.media.repeat, now, UI_MODE_PENDING_MS);
    return reverted;
}

// ---- the answer to an action ------------------------------------------------------------------
void ui_action_result(const ui_action_result_t *r)
{
    if (!r || !r->id[0]) return;
    g_ui.result = *r;
    ui_taps_refuse(r);    // a light: the tap ledger
    ui_actions_settle(r);  // any other kind: the action ledger (the pages read ui_actions_answer())
    if (r->kind == UI_ACT_MEDIA && !r->ok) {
        // The player didn't take it: stop pretending and go back to its last word. Waiting
        // for the next `media` message isn't enough: a paused player sends none. A seek or
        // volume shown pending is the model's (settled by `media`), so the refusal ends it here,
        // as before the action ledger, whether or not the ledger still had it waiting.
        // Each is refused by the value in its id: an older ask refused after a newer one leaves
        // the newer one (and what was asked for since) as it is.
        int v;
        if (sscanf(r->id, "seek:%d", &v) == 1 && ui_pending_refused(&g_ui.media.seek, v)) seek_revert();
        if (sscanf(r->id, "volume:%d", &v) == 1 && ui_pending_refused(&g_ui.media.vol, v)) {
            g_ui.media.volume = g_ui.media.vol.shown;
        }
        if (strcmp(r->id, "shuffle:on") == 0) ui_pending_refused(&g_ui.media.shuffle, 1);
        if (strcmp(r->id, "shuffle:off") == 0) ui_pending_refused(&g_ui.media.shuffle, 0);
        if (strncmp(r->id, "repeat:", 7) == 0) {
            for (int k = 0; k < UI_REPEAT_COUNT; k++) {
                if (strcmp(r->id + 7, ui_repeat_word(k)) == 0) ui_pending_refused(&g_ui.media.repeat, k);
            }
        }
    }
    ui_model_stored(UI_PC_RESULT);
}

// ---- lists ------------------------------------------------------------------------------------
void ui_new_session(void)
{
    ui_held_new_session();
    ui_actions_clear();
    memset(&g_ui.result, 0, sizeof(g_ui.result));
    if (g_ui.n_shortcuts) ui_set_shortcuts(NULL, 0);
}

void ui_set_shortcuts(const ui_shortcut_t *items, int n)
{
    if (n > UI_MAX_SHORTCUTS) n = UI_MAX_SHORTCUTS;
    if (!items || n < 0) n = 0;
    for (int i = 0; i < n; i++) g_ui.shortcuts[i] = items[i];
    g_ui.n_shortcuts = n;
    ui_model_stored(UI_PC_SHORTCUTS);
}

void ui_set_countdowns(const ui_countdown_t *events, int n)
{
    if (n > UI_MAX_COUNTDOWNS) n = UI_MAX_COUNTDOWNS;
    if (!events || n < 0) n = 0;
    for (int i = 0; i < n; i++) g_ui.countdowns[i] = events[i];
    g_ui.n_countdowns = n;
    ui_model_stored(UI_PC_COUNTDOWNS);
}

static void clear_countdowns(void) { g_ui.n_countdowns = 0; }

const ui_countdown_t *ui_countdown_next(void)
{
    const ui_countdown_t *best = NULL;
    int best_days = -1;
    for (int i = 0; i < g_ui.n_countdowns; i++) {
        const ui_countdown_t *e = &g_ui.countdowns[i];
        int days = ui_countdown_left(e);
        if (!best || (days >= 0 && (best_days < 0 || days < best_days))) {
            best = e;
            best_days = days;
        }
    }
    return best;
}

void ui_set_sites(const ui_site_t *sites, int n)
{
    if (n > UI_MAX_SITES) n = UI_MAX_SITES;
    if (!sites || n < 0) n = 0;
    for (int i = 0; i < n; i++) g_ui.sites[i] = sites[i];
    g_ui.n_sites = n;
    ui_model_stored(UI_PC_SITES);
}

static void clear_sites(void) { g_ui.n_sites = 0; }

void ui_set_lights(const ui_light_t *lights, int n)
{
    if (n > UI_MAX_LIGHTS) n = UI_MAX_LIGHTS;
    if (!lights || n < 0) n = 0;
    for (int i = 0; i < n; i++) g_ui.lights[i] = lights[i];
    g_ui.n_lights = n;
    ui_taps_settle();  // the companion's word settles the taps it answers
    ui_model_stored(UI_PC_LIGHTS);
}

// The entries come first (same message): they settle hide/show taps, and ui_set_lights() then
// sends the event. n < 0: no `all` in the message.
void ui_set_light_entries(const ui_light_entry_t *entries, int n)
{
    g_ui.has_light_entries = entries && n >= 0;
    if (!g_ui.has_light_entries) n = 0;
    if (n > UI_MAX_LIGHT_ENTRIES) n = UI_MAX_LIGHT_ENTRIES;
    for (int i = 0; i < n; i++) g_ui.light_entries[i] = entries[i];
    g_ui.n_light_entries = n;
    ui_taps_settle_visibility();
}

static void clear_lights(void)
{
    g_ui.n_lights = 0;
    g_ui.n_light_entries = 0;
    g_ui.has_light_entries = false;
    ui_taps_clear();
}

// ---- GitHub, transit, AI agents ---------------------------------------------------------------
static void clear_github(void)
{
    memset(&g_ui.github, 0, sizeof(g_ui.github));
    g_ui.github.actions_used = g_ui.github.actions_included = -1;
}

void ui_set_github(const ui_github_t *g)
{
    if (g) g_ui.github = *g;
    else clear_github();
    // Ages arrive as of sending; the page adds the time since now (ui_github_age_text).
    g_ui.github_tick = ui_model_now();
    ui_model_stored(UI_PC_GITHUB);
}

static void clear_transit(void)
{
    memset(&g_ui.transit, 0, sizeof(g_ui.transit));
    g_ui.transit_tick = 0;  // what comes after reconnecting is "waiting", not "unavailable"
}

void ui_set_transit(const ui_transit_t *t)
{
    if (t) {
        g_ui.transit = *t;
        g_ui.transit_tick = ui_model_now() | 1;
    } else {
        clear_transit();
    }
    ui_model_stored(UI_PC_TRANSIT);
}

static void clear_claude(void) { memset(&g_ui.claude, 0, sizeof(g_ui.claude)); }

void ui_set_claude(const ui_claude_t *c)
{
    if (c) g_ui.claude = *c;
    else clear_claude();
    if (g_ui.claude.n_sessions < 0 || g_ui.claude.n_sessions > UI_CLAUDE_SESSIONS) g_ui.claude.n_sessions = 0;
    g_ui.claude_tick = ui_model_now();
    ui_model_stored(UI_PC_CLAUDE);
}

// ---- the computer itself: its connection, microphone and monitor --------------------------------
static void clear_internet(void)
{
    memset(&g_ui.internet, 0, sizeof(g_ui.internet));
    g_ui.internet_tick = 0;  // the page says "waiting" until it comes
}

void ui_set_internet(const ui_internet_t *n)
{
    if (n) {
        g_ui.internet = *n;
        g_ui.internet_tick = ui_model_now() | 1;
    } else {
        clear_internet();
    }
    ui_model_stored(UI_PC_INTERNET);
}

static void clear_mic(void) { g_ui.mic = UI_MIC_UNKNOWN; }

void ui_set_mic(int state)
{
    g_ui.mic = (uint8_t)state;
    ui_model_stored(UI_PC_MIC);
}

void ui_set_display(bool on)
{
    g_ui.pc_display_off = !on;
    ui_model_stored(UI_PC_DISPLAY);
}

// ---- one row per kind of data the computer sends ----------------------------------------------
// A new kind needs its row here: the event that tells the pages, and how it is cleared when
// the computer goes away (NULL = kept on purpose).
static const struct {
    uint8_t ev;
    void (*clear)(void);
} KINDS[] = {
    [UI_PC_STATS]      = {UI_EV_STATS, clear_stats},
    [UI_PC_MEDIA]      = {UI_EV_MEDIA, clear_media},
    [UI_PC_LYRICS]     = {UI_EV_MEDIA, clear_lyrics},
    [UI_PC_SHORTCUTS]  = {UI_EV_SHORTCUTS, NULL},
    [UI_PC_RESULT]     = {UI_EV_RESULT, NULL},
    [UI_PC_TRANSIT]    = {UI_EV_TRANSIT, clear_transit},
    [UI_PC_GITHUB]     = {UI_EV_GITHUB, clear_github},
    [UI_PC_CLAUDE]     = {UI_EV_CLAUDE, clear_claude},
    [UI_PC_LIGHTS]     = {UI_EV_LIGHTS, clear_lights},
    [UI_PC_COUNTDOWNS] = {UI_EV_AGENDA, clear_countdowns},
    [UI_PC_SITES]      = {UI_EV_AGENDA, clear_sites},
    [UI_PC_MIC]        = {UI_EV_SHORTCUTS, clear_mic},
    [UI_PC_INTERNET]   = {UI_EV_INTERNET, clear_internet},
    [UI_PC_DISPLAY]    = {UI_EV_DISPLAY, NULL},
};
// Catches a last kind without a row; one missing in the middle would tell the pages about stats
// (event 0), which test_model.c catches.
_Static_assert(sizeof(KINDS) / sizeof(KINDS[0]) == UI_PC_COUNT, "every UI_PC_* has a row in KINDS");

int ui_pc_event(int kind) { return KINDS[kind].ev; }

uint32_t ui_model_forget_pc(void)
{
    uint32_t cleared = 0;
    for (int k = 0; k < UI_PC_COUNT; k++) {
        if (!KINDS[k].clear) continue;
        KINDS[k].clear();
        cleared |= 1u << k;
    }
    return cleared;
}
