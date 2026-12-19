#include "ui_summary.h"

#include <stdio.h>

#include "ui.h"
#include "ui_agents.h"
#include "ui_light_view.h"

void ui_summary_lights_caption(const ui_model_t *m, char *buf, int n)
{
    ui_lights_tally_t t = ui_lights_tally(m->lights, m->n_lights);
    if (t.known > 0) snprintf(buf, n, "%s · %d %s", "Lights", t.on, "on");
    else if (t.lost > 0) snprintf(buf, n, "%s · %d not responding", "Lights", t.lost);
    else snprintf(buf, n, "%s", "Lights");
}

bool ui_summary_lights_line(const ui_model_t *m, char *buf, int n)
{
    ui_lights_tally_t t = ui_lights_tally(m->lights, m->n_lights);
    buf[0] = 0;
    if (t.on > 0) snprintf(buf, n, "%d on", t.on);
    else if (t.known > 0 && t.known == t.lights) snprintf(buf, n, "All off");
    return buf[0] != 0;
}

ui_sites_t ui_summary_sites(const ui_model_t *m)
{
    ui_sites_t s = {.first_down = -1};
    for (int i = 0; i < m->n_sites; i++) {
        if (m->sites[i].state == UI_SITE_DOWN && s.down++ == 0) s.first_down = i;
        s.up += m->sites[i].state == UI_SITE_UP;
        s.failed += m->sites[i].state == UI_SITE_ERROR;
    }
    return s;
}

int ui_summary_agents_tile(void)
{
    if (!g_ui.online || !ui_tab_available(UI_TAB_CLAUDE)) return -1;
    return ui_claude_waiting(true);
}
