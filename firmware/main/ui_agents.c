// The attention rules (ui_agents.h). No LVGL.
#include "ui_agents.h"
#include "ui_transit_view.h"

#include <stdio.h>
#include <string.h>

#include "ui.h"  // UI_TAB_*

int ui_claude_since_msg(void) { return (int)((ui_model_now() - g_ui.claude_tick) / 1000); }

int ui_claude_age(int age_s)
{
    if (age_s < 0) return -1;
    uint32_t more = (ui_model_now() - g_ui.claude_tick) / 1000;
    return age_s > 1000000000 - (int)more ? 1000000000 : age_s + (int)more;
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
static char s_blocked[UI_CLAUDE_SESSIONS][32];
static int s_n_blocked;

static const char *session_key(const ui_claude_session_t *s) { return s->id[0] ? s->id : s->project; }

int ui_agents_observe(void)
{
    char now[UI_CLAUDE_SESSIONS][32] = {{0}};  // rows past n are copied too
    int n = 0, fresh = -1;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (!ui_claude_blocked(s->state)) continue;
        snprintf(now[n], sizeof(now[n]), "%s", session_key(s));
        bool seen = false;
        for (int k = 0; k < s_n_blocked; k++) seen |= strcmp(s_blocked[k], now[n]) == 0;
        if (!seen && fresh < 0) fresh = i;
        n++;
    }
    memcpy(s_blocked, now, sizeof(now));
    s_n_blocked = n;
    return fresh;
}

void ui_agents_forget(void) { s_n_blocked = 0; }

// A site that answered badly. A failed check (UI_SITE_ERROR) is not news worth a dot.
static int site_down(void)
{
    for (int i = 0; i < g_ui.n_sites; i++) {
        if (g_ui.sites[i].state == UI_SITE_DOWN) return i;
    }
    return -1;
}

static int ci_failing(void)
{
    for (int i = 0; i < g_ui.github.n_ci; i++) {
        if (g_ui.github.ci[i].status == UI_CI_FAILURE) return i;
    }
    return -1;
}

bool ui_attention(int tab)
{
    if (!g_ui.online || !ui_tab_available(tab)) return false;
    switch (tab) {
    case UI_TAB_AGENDA: return site_down() >= 0;
    case UI_TAB_GITHUB: return ci_failing() >= 0;
    case UI_TAB_TRANSIT: return ui_transit_alert(&g_ui) >= 0;
    case UI_TAB_CLAUDE: return ui_claude_waiting(false) >= 0;
    default: return false;
    }
}

const char *ui_attention_text(int *tab)
{
    static char buf[80];
    int i;
    // A Claude session blocked on a permission prompt or a question comes first: someone has
    // to answer it.
    if (ui_attention(UI_TAB_CLAUDE) && (i = ui_claude_waiting(false)) >= 0) {
        ui_claude_alert_text(buf, sizeof(buf), i, false);
        *tab = UI_TAB_CLAUDE;
    } else if (ui_attention(UI_TAB_AGENDA) && (i = site_down()) >= 0) {
        snprintf(buf, sizeof(buf), "%s is down", g_ui.sites[i].name);
        *tab = UI_TAB_AGENDA;
    } else if (ui_attention(UI_TAB_GITHUB) && (i = ci_failing()) >= 0) {
        snprintf(buf, sizeof(buf), "CI failing: %s", g_ui.github.ci[i].repo);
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
