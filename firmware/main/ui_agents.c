// The attention rules (ui_agents.h). No LVGL.
#include "ui_agents.h"

#include <stdio.h>
#include <string.h>

#include "ui.h"  // UI_TAB_*
#include "ui_age.h"
#include "ui_github_view.h"
#include "ui_text.h"
#include "ui_transit_view.h"

int ui_claude_since_msg(void) { return ui_age_s(ui_model_now(), g_ui.claude_tick); }

int ui_claude_age(int age_s)
{
    if (age_s < 0) return -1;
    int more = ui_claude_since_msg();
    return age_s > 1000000000 - more ? 1000000000 : age_s + more;
}

int ui_claude_waiting(bool with_input)
{
    int input = -1;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (ui_claude_blocked(s->state)) return i;  // sent most urgent first: a permission prompt wins
        int age = ui_claude_age(s->age_s);
        if (s->state == UI_CLAUDE_INPUT && input < 0 && age <= UI_CLAUDE_INPUT_FRESH_S) input = i;  // -1: unknown, counts
    }
    return with_input ? input : -1;
}

const char *ui_claude_name(int i)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    return s->project[0] ? s->project : s->agent[0] ? s->agent : "An agent";
}

void ui_claude_alert_text(char *buf, int n, int i, bool detail)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    if (s->state == UI_CLAUDE_QUESTION) snprintf(buf, n, "%s has a question", ui_claude_name(i));
    else if (detail && s->detail[0]) snprintf(buf, n, "%s needs approval · %s", ui_claude_name(i), s->detail);
    else snprintf(buf, n, "%s needs approval", ui_claude_name(i));
}

// Sessions that were blocked in the last message.
static char s_blocked[UI_CLAUDE_SESSIONS][UI_CLAUDE_KEY_LEN];
static int s_n_blocked;
static uint32_t s_session;  // the session they were noted in

const char *ui_claude_key(const ui_claude_session_t *s)
{
    return s->id[0] ? s->id : s->project;
}

int ui_agents_observe(uint32_t session)
{
    if (session != s_session) s_n_blocked = 0;  // a new computer session: everything it says is new
    s_session = session;
    char now[UI_CLAUDE_SESSIONS][UI_CLAUDE_KEY_LEN] = {{0}};  // rows past n are copied too
    int n = 0, fresh = -1;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (!ui_claude_blocked(s->state)) continue;
        snprintf(now[n], sizeof(now[n]), "%s", ui_claude_key(s));
        bool seen = false;
        for (int k = 0; k < s_n_blocked; k++) seen |= strcmp(s_blocked[k], now[n]) == 0;
        if (!seen && fresh < 0) fresh = i;
        n++;
    }
    memcpy(s_blocked, now, sizeof(now));
    s_n_blocked = n;
    return fresh;
}

// A site that answered badly. A failed check (UI_SITE_ERROR) is not news worth a dot.
static int site_down(void)
{
    for (int i = 0; i < g_ui.n_sites; i++) {
        if (g_ui.sites[i].state == UI_SITE_DOWN) return i;
    }
    return -1;
}

bool ui_attention(int tab)
{
    if (!g_ui.online || !ui_tab_available(tab)) return false;
    switch (tab) {
    case UI_TAB_AGENDA: return site_down() >= 0;
    case UI_TAB_GITHUB: return ui_github_failing(&g_ui.github, NULL) > 0;
    case UI_TAB_TRANSIT: return ui_transit_alert(&g_ui) >= 0;
    case UI_TAB_CLAUDE: return ui_claude_waiting(false) >= 0;
    default: return false;
    }
}

const char *ui_attention_text(int *tab)
{
    static char buf[80];
    const char *repo;
    int i;
    // A Claude session blocked on a permission prompt or a question comes first: someone has
    // to answer it.
    if (ui_attention(UI_TAB_CLAUDE) && (i = ui_claude_waiting(false)) >= 0) {
        ui_claude_alert_text(buf, sizeof(buf), i, false);
        *tab = UI_TAB_CLAUDE;
    } else if (ui_attention(UI_TAB_AGENDA) && (i = site_down()) >= 0) {
        snprintf(buf, sizeof(buf), "%s is down", g_ui.sites[i].name);
        *tab = UI_TAB_AGENDA;
    } else if (ui_attention(UI_TAB_GITHUB) && ui_github_failing(&g_ui.github, &repo) > 0) {
        snprintf(buf, sizeof(buf), "CI failing: %s", repo);
        *tab = UI_TAB_GITHUB;
    } else if (ui_attention(UI_TAB_TRANSIT) && (i = ui_transit_alert(&g_ui)) >= 0) {
        ui_transit_alert_text(&g_ui, i, buf, sizeof(buf));
        *tab = UI_TAB_TRANSIT;
    } else if (g_ui.online && ui_tab_available(UI_TAB_CLAUDE) && (i = ui_claude_waiting(true)) >= 0) {
        // Finished and waiting for a reply: worth a line, not a dot.
        snprintf(buf, sizeof(buf), "%s is waiting for you", ui_claude_name(i));
        *tab = UI_TAB_CLAUDE;
    } else {
        return NULL;
    }
    return buf;
}

// ---- "All apps": one line per app -------------------------------------------------------------
static int lights_line(char *buf, int n)
{
    int on = 0, off = 0, unknown = 0;
    for (int i = 0; i < g_ui.n_lights; i++) {
        const ui_light_t *l = &g_ui.lights[i];
        if (l->scene) continue;
        if (l->on < 0) unknown++;
        else if (l->on) on++;
        else off++;
    }
    if (on) return snprintf(buf, n, "%d on", on);
    if (off && !unknown) return snprintf(buf, n, "All off");  // one that can't be read might be on
    return 0;
}

static int agenda_line(char *buf, int n)
{
    int down = 0;
    for (int i = 0; i < g_ui.n_sites; i++) down += g_ui.sites[i].state == UI_SITE_DOWN;
    if (down) return snprintf(buf, n, "%d down", down);
    const ui_countdown_t *c = ui_countdown_next();
    if (!c || c->days < 0) return 0;
    if (c->days < 2) return snprintf(buf, n, c->days ? "Tomorrow" : "Today");
    return snprintf(buf, n, "In %d days", c->days);
}

static int github_line(char *buf, int n)
{
    const ui_github_t *g = &g_ui.github;
    if (ui_github_failing(g, NULL) > 0) return snprintf(buf, n, "CI failing");
    int prs = 0, passing = 0;
    for (int i = 0; i < g->n_repos; i++) {
        if (g->repos[i].prs_need_you > 0) prs += g->repos[i].prs_need_you;
        passing += ui_github_repo_ci(&g->repos[i]) == UI_CI_SUCCESS;
    }
    if (prs) return snprintf(buf, n, prs == 1 ? "1 PR for you" : "%d PRs for you", prs);
    if (g->n_repos) return passing == g->n_repos ? snprintf(buf, n, "CI passing") : 0;
    return g->prs > 0 ? snprintf(buf, n, g->prs == 1 ? "1 open PR" : "%d open PRs", g->prs) : 0;
}

static int transit_line(char *buf, int n)
{
    if (ui_transit_alert(&g_ui) >= 0) return snprintf(buf, n, "Disruption");
    if (!g_ui.set.on[SET_TRANSIT_METRO] || !g_ui.transit.n_lines) return 0;
    for (int i = 0; i < g_ui.transit.n_lines; i++) {
        if (g_ui.transit.lines[i].status != UI_LINE_NORMAL) return 0;
    }
    return snprintf(buf, n, "Normal service");
}

static int agents_line(char *buf, int n)
{
    if (ui_claude_waiting(false) >= 0) return snprintf(buf, n, "Needs you");
    int working = 0;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) working += g_ui.claude.sessions[i].state == UI_CLAUDE_WORKING;
    if (working) return snprintf(buf, n, "%d working", working);
    return ui_claude_waiting(true) >= 0 ? snprintf(buf, n, "Your turn") : 0;
}

bool ui_app_line(int tab, int to_buy, char *buf, int n)
{
    buf[0] = 0;
    // What lives on the board needs no computer.
    if (tab == UI_TAB_SHOPPING) {
        if (to_buy > 0) snprintf(buf, n, "%d to buy", to_buy);
        else snprintf(buf, n, "Nothing to buy");
        return false;
    }
    if (tab == UI_TAB_WEATHER) {
        if (!g_ui.weather.valid) return false;
        char t[16];
        int kind = ui_wx_kind(g_ui.weather.code);
        ui_degrees_text(t, sizeof(t), g_ui.weather.temp);
        if (kind == UI_WX_UNKNOWN) snprintf(buf, n, "%s", t);
        else snprintf(buf, n, "%s %s", t, ui_wx_text(kind));
        return false;
    }
    if (!g_ui.online) return false;
    switch (tab) {
    case UI_TAB_SYSTEM:
        if ((g_ui.caps & CAP_INTERNET) && g_ui.internet_tick && g_ui.internet.online == 0) {
            snprintf(buf, n, "No internet");
            return true;
        }
        if (g_ui.have_stats && g_ui.stats.cpu_load >= 0) snprintf(buf, n, "CPU %d %%", (int)(g_ui.stats.cpu_load + 0.5f));
        break;
    case UI_TAB_MUSIC:
        if (g_ui.media.has_track) snprintf(buf, n, "%s", g_ui.media.playing ? g_ui.media.title : "Paused");
        break;
    case UI_TAB_SHORTCUTS:
        for (int i = 0; i < g_ui.n_shortcuts; i++) {
            if (g_ui.shortcuts[i].shows_mic && g_ui.mic == UI_MIC_MUTED) snprintf(buf, n, "Mic muted");
        }
        break;
    case UI_TAB_LIGHTS: lights_line(buf, n); break;
    case UI_TAB_AGENDA: agenda_line(buf, n); break;
    case UI_TAB_GITHUB: github_line(buf, n); break;
    case UI_TAB_TRANSIT: transit_line(buf, n); break;
    case UI_TAB_CLAUDE: agents_line(buf, n); break;
    default: break;
    }
    return ui_attention(tab);
}
