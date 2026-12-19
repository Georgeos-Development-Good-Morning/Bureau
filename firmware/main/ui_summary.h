// One summary per app: what Home's tiles, "All apps" and the status line say about lights,
// websites and agents, answered once here, so the numbers cannot disagree.
//
// No LVGL (the host tests drive it, firmware/tests/test_summary.c). Lights are counted by
// ui_lights_tally (ui_light_view.h): a light that cannot say (its state is unknown) is not
// in "N of M on", and when none can say there is no "0 on", because nobody knows.
#pragma once

#include <stdbool.h>

#include "ui_model.h"

// Home's Lights tile: "Lights · 2 on"; "Lights" when no light can say; "Lights · 1 not
// responding" when none can say and some don't answer.
void ui_summary_lights_caption(const ui_model_t *m, char *buf, int n);
// "All apps": "2 on", or "All off" when every light can say and none is on; false (and "")
// otherwise (one that can't be read might be on).
bool ui_summary_lights_line(const ui_model_t *m, char *buf, int n);

// The watched websites: how many are down, answering, or could not be checked (not down, not
// answering), and the first one down (-1 when none).
typedef struct {
    int down, up, failed, first_down;
} ui_sites_t;
ui_sites_t ui_summary_sites(const ui_model_t *m);

// Whether Home has an agents tile, and for which session: the first waiting on the user (a
// prompt, a question, or a fresh finished turn, ui_claude_waiting) while the computer is
// connected and the Agents page exists; -1 when no tile. (Reads g_ui, like ui_claude_waiting.)
int ui_summary_agents_tile(void);
