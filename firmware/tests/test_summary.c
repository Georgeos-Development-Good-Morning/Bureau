// Tests for the one summary per app (main/ui_summary.h): lights, websites and the agents tile.
// No LVGL; the model's clock is this file's. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui.h"
#include "ui_agents.h"
#include "ui_claude_view.h"
#include "ui_light_view.h"
#include "ui_model.h"
#include "ui_summary.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static uint32_t s_now = 1000;
uint32_t ui_model_now(void) { return s_now; }
void ui_model_stored(int kind) { (void)kind; }
void hub_session_send_action(const char *kind, const char *id) { (void)kind; (void)id; }
static bool s_avail = true;
bool ui_tab_available(int tab) { (void)tab; return s_avail; }

static void reset(void)
{
    memset(&g_ui, 0, sizeof(g_ui));
    g_ui.online = true;
    s_avail = true;
    s_now = 1000;
}

static void light(int i, int on, int link)
{
    memset(&g_ui.lights[i], 0, sizeof(g_ui.lights[i]));
    snprintf(g_ui.lights[i].name, sizeof(g_ui.lights[i].name), "L%d", i);
    g_ui.lights[i].on = on;
    g_ui.lights[i].link = link;
    if (i >= g_ui.n_lights) g_ui.n_lights = i + 1;
}

static void test_lights(void)
{
    reset();
    char b[64];
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights") == 0);  // no light: no number
    light(0, 1, UI_LINK_OK);
    light(1, 0, UI_LINK_OK);
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights · 1 on") == 0);
    light(0, 0, UI_LINK_OK);
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights · 0 on") == 0);  // they can say, and none is
    CHECK(ui_summary_lights_line(&g_ui, b, sizeof(b)) && strcmp(b, "All off") == 0);
    // Apple Home: a switch that never says. It is not counted and it does not make "0 on".
    light(2, -1, UI_LINK_OK);
    CHECK(!ui_summary_lights_line(&g_ui, b, sizeof(b)));  // the one nobody can read might be on
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights · 0 on") == 0);
    light(0, 1, UI_LINK_OK);
    CHECK(ui_summary_lights_line(&g_ui, b, sizeof(b)) && strcmp(b, "1 on") == 0);
    ui_lights_tally_t t = ui_lights_tally(g_ui.lights, g_ui.n_lights);
    CHECK(t.lights == 3 && t.known == 2 && t.on == 1 && t.lost == 0);

    // Only lights that cannot say: never "0 on".
    reset();
    light(0, -1, UI_LINK_OK);
    light(1, -1, UI_LINK_OK);
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights") == 0);
    CHECK(!ui_summary_lights_line(&g_ui, b, sizeof(b)));
    light(1, -1, UI_LINK_UNREACHABLE);
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights · 1 not responding") == 0);
    light(0, -1, UI_LINK_SEARCHING);  // being looked for: not yet "not responding"
    light(1, -1, UI_LINK_SEARCHING);
    ui_summary_lights_caption(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "Lights") == 0);
    // A scene is not a light.
    light(2, -1, UI_LINK_OK);
    g_ui.lights[2].scene = true;
    ui_lights_tally_t s = ui_lights_tally(g_ui.lights, g_ui.n_lights);
    CHECK(s.lights == 2 && s.scenes == 1);
}

static void test_sites(void)
{
    reset();
    ui_sites_t s = ui_summary_sites(&g_ui);
    CHECK(s.down == 0 && s.up == 0 && s.failed == 0 && s.first_down == -1);
    g_ui.n_sites = 4;
    g_ui.sites[0].state = UI_SITE_UP;
    g_ui.sites[1].state = UI_SITE_ERROR;
    g_ui.sites[2].state = UI_SITE_DOWN;
    g_ui.sites[3].state = UI_SITE_DOWN;
    s = ui_summary_sites(&g_ui);
    CHECK(s.down == 2 && s.up == 1 && s.failed == 1 && s.first_down == 2);
    // The dot, the status line and All apps read the same count.
    char b[64];
    s_avail = true;
    CHECK(ui_app_line(UI_TAB_AGENDA, 0, b, sizeof(b)) && strcmp(b, "2 down") == 0);
    CHECK(ui_attention(UI_TAB_AGENDA));
}

static void test_agents_tile(void)
{
    reset();
    CHECK(ui_summary_agents_tile() < 0);
    g_ui.claude.n_sessions = 1;
    g_ui.claude.sessions[0].state = UI_CLAUDE_INPUT;
    g_ui.claude.sessions[0].age_s = 10;
    CHECK(ui_summary_agents_tile() == 0);
    g_ui.online = false;
    CHECK(ui_summary_agents_tile() < 0);
    g_ui.online = true;
    s_avail = false;
    CHECK(ui_summary_agents_tile() < 0);  // no Agents capability: no tile
    s_avail = true;
    g_ui.claude.sessions[0].state = UI_CLAUDE_WORKING;
    CHECK(ui_summary_agents_tile() < 0);
    g_ui.claude.sessions[0].state = UI_CLAUDE_PERMISSION;
    CHECK(ui_summary_agents_tile() == 0);
}

// Home's agents tile and the Agents line on "All apps" say the same thing about the same session,
// but for a finished turn while others work: the line then counts the working ones.
static void test_tile_and_line_agree(void)
{
    static const int STATES[] = {UI_CLAUDE_WORKING, UI_CLAUDE_PERMISSION, UI_CLAUDE_INPUT, UI_CLAUDE_DONE,
                                 UI_CLAUDE_QUESTION};
    static const int AGES[] = {10, UI_CLAUDE_INPUT_FRESH_S + 60};  // a fresh and a stale finished turn
    char b[32];
    for (int a = 0; a < 5; a++)
        for (int k = 0; k < 5; k++)
            for (int age = 0; age < 2; age++) {
                reset();
                g_ui.claude.n_sessions = 2;
                g_ui.claude.sessions[0].state = STATES[a];
                g_ui.claude.sessions[1].state = STATES[k];
                g_ui.claude.sessions[0].age_s = g_ui.claude.sessions[1].age_s = AGES[age];
                int i = ui_summary_agents_tile();
                ui_app_line(UI_TAB_CLAUDE, 0, b, sizeof(b));
                if (i < 0) {
                    CHECK(strcmp(b, "Needs you") != 0 && strcmp(b, "Your turn") != 0);
                    continue;
                }
                ui_claude_tile_view_t t;
                ui_claude_tile_view(&g_ui.claude.sessions[i], ui_claude_age(g_ui.claude.sessions[i].age_s), &t);
                int working = (STATES[a] == UI_CLAUDE_WORKING) + (STATES[k] == UI_CLAUDE_WORKING);
                char want[16];
                snprintf(want, sizeof(want), "%d working", working);  // a finished turn hides no work
                CHECK(strcmp(b, t.blocked ? "Needs you" : working ? want : "Your turn") == 0);
            }
}

int main(void)
{
    test_lights();
    test_sites();
    test_agents_tile();
    test_tile_and_line_agree();
    printf("summary: %d checks passed\n", checks);
    return 0;
}
