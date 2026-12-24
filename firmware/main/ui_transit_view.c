// The transit view (see ui_transit_view.h): buses and metro lines in words, without LVGL.
#include "ui_transit_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_age.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

int ui_transit_age_s(const ui_model_t *m, uint32_t now)
{
    if (!m->transit_tick) return -1;
    int since = ui_age_s(now, m->transit_tick);
    return m->transit.age_s > 1000000000 - since ? 1000000000 : m->transit.age_s + since;
}

// ---- buses -----------------------------------------------------------------------------------
const ui_transit_dep_t *ui_transit_next(const ui_model_t *m)
{
    if (!m->set.on[SET_TRANSIT_BUSES]) return NULL;
    const ui_transit_dep_t *best = NULL;
    for (int i = 0; i < m->transit.n_deps; i++) {
        const ui_transit_dep_t *d = &m->transit.deps[i];
        if (d->n_minutes && (!best || d->minutes[0] < best->minutes[0])) best = d;
    }
    return best;
}

bool ui_transit_fresh_text(char *buf, int n, int age_s)
{
    bool stale = age_s >= UI_TRANSIT_STALE_S;
    if (stale) snprintf(buf, n, "%d min old", age_s / 60);
    else snprintf(buf, n, "%s", "Live");
    return stale;
}

void ui_transit_bus(const ui_transit_dep_t *d, int age_s, int later, ui_transit_bus_t *b)
{
    memset(b, 0, sizeof(*b));
    b->stale = ui_transit_fresh_text(b->old, sizeof(b->old), age_s);
    if (!b->stale) b->old[0] = 0;
    b->tone = b->stale || !d->n_minutes ? UI_BUS_TONE_GREY : d->minutes[0] <= 1 ? UI_BUS_TONE_NOW : UI_BUS_TONE_SOON;
    if (!d->n_minutes) {
        snprintf(b->min, sizeof(b->min), "%s", DASH);
        return;
    }
    b->unit = d->minutes[0] >= 1;
    if (b->unit) snprintf(b->min, sizeof(b->min), "%d", d->minutes[0]);
    else snprintf(b->min, sizeof(b->min), "%s", "Now");
    if (later >= 2 && d->n_minutes >= 3) snprintf(b->then, sizeof(b->then), "then %d, %d min", d->minutes[1], d->minutes[2]);
    else if (d->n_minutes >= 2) snprintf(b->then, sizeof(b->then), "then %d min", d->minutes[1]);
}

// ---- metro -----------------------------------------------------------------------------------
const char *const UI_METRO_ID[UI_TRANSIT_LINES] = {"1", "2", "4", "5"};
const char *const UI_METRO_NAME[UI_TRANSIT_LINES] = {"Green", "Orange", "Yellow", "Blue"};

void ui_transit_metro(const ui_transit_t *t, int i, ui_transit_metro_t *v)
{
    v->line = NULL;
    for (int k = 0; k < t->n_lines && !v->line; k++) {
        if (strcmp(t->lines[k].id, UI_METRO_ID[i]) == 0) v->line = &t->lines[k];
    }
    v->status = v->line ? v->line->status : UI_LINE_UNKNOWN;
    v->text = v->status == UI_LINE_ALERT    ? (v->line->text[0] ? v->line->text : "Disrupted")
              : v->status == UI_LINE_NORMAL ? "Normal service"
                                            : "Status unavailable";
}

int ui_transit_alert(const ui_model_t *m)
{
    if (!m->set.on[SET_TRANSIT_METRO]) return -1;
    for (int i = 0; i < m->transit.n_lines; i++) {
        if (m->transit.lines[i].status == UI_LINE_ALERT) return i;
    }
    return -1;
}

void ui_transit_alert_text(const ui_model_t *m, int line, char *buf, int n)
{
    int k = 0;
    while (k < UI_TRANSIT_LINES && strcmp(UI_METRO_ID[k], m->transit.lines[line].id) != 0) k++;
    if (k < UI_TRANSIT_LINES) snprintf(buf, n, "%s line disrupted", UI_METRO_NAME[k]);
    else snprintf(buf, n, "Metro disrupted");
}

bool ui_transit_line(const ui_model_t *m, char *buf, int n)
{
    buf[0] = 0;
    if (ui_transit_alert(m) >= 0) {
        snprintf(buf, n, "Disruption");
        return true;
    }
    if (!m->set.on[SET_TRANSIT_METRO]) return false;
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        ui_transit_metro_t v;
        ui_transit_metro(&m->transit, i, &v);
        if (v.status != UI_LINE_NORMAL) return false;
    }
    snprintf(buf, n, "Normal service");
    return false;
}
