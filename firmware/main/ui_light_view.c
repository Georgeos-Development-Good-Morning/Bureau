// The light view (ui_light_view.h): how a light reads on the board. No LVGL.
#include "ui_light_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_text.h"

// Every member of the group that answers is on (and some answer).
static bool group_all_on(const ui_light_t *l)
{
    return l->group_on > 0 && l->group_on >= l->group_count - l->group_missing;
}

int ui_light_scene_count(const ui_light_t *l) { return l->group_count ? 0 : l->n_scenes; }

bool ui_light_has_looks(const ui_light_t *l, bool online)
{
    return online && !l->scene && l->link == UI_LINK_OK && (l->can_color || ui_light_scene_count(l) > 0);
}

// The line under the name: what is being asked, what became of it, else what the companion says.
static void caption(const ui_light_t *l, const ui_tap_t *t, ui_light_view_t *v)
{
    char *s = v->caption;
    int n = (int)sizeof(v->caption);
    v->tone = UI_LIGHT_TONE_PLAIN;
    if (t->state == TAP_PENDING) {
        if (t->verb == TAP_BRI) snprintf(s, n, "Setting %d %%…", (int)t->arg);
        else if (t->verb == TAP_RGB) snprintf(s, n, "%s", "Setting colour…");
        else if (t->verb == TAP_CT) snprintf(s, n, "%s", "Setting white…");
        else snprintf(s, n, "%s", t->on == 1 ? "Turning on…" : t->on == 0 ? "Turning off…" : "Sending…");
        v->tone = UI_LIGHT_TONE_PENDING;
    } else if (t->state == TAP_FAILED) {
        // No confirmation in time, or the companion said the light didn't take it.
        if (!t->refused) snprintf(s, n, "%s", "No response");
        else if (t->reason[0]) snprintf(s, n, "%s · %s", "Failed", ui_reason_text(t->reason));
        else snprintf(s, n, "%s", "Failed");
        v->tone = UI_LIGHT_TONE_FAILED;
    } else if (t->state == TAP_SENT) {
        if (t->verb == TAP_SCENE) snprintf(s, n, "%s · %s", t->label, "Sent");
        else snprintf(s, n, "%s", "Sent");
    } else if (v->unknown && l->link == UI_LINK_SEARCHING) {
        snprintf(s, n, "%s", "Searching…");
        v->tone = UI_LIGHT_TONE_STALE;
    } else if (v->unknown && l->link == UI_LINK_UNREACHABLE) {
        snprintf(s, n, "%s", "Not responding");
        v->tone = UI_LIGHT_TONE_STALE;
    } else if (v->unknown) {
        snprintf(s, n, "%s", "Unverifiable");
        v->tone = UI_LIGHT_TONE_UNKNOWN;
    } else if (l->group_count && l->group_missing > 0 && l->group_missing < l->group_count) {
        // Some members don't answer; the card still controls the others.
        snprintf(s, n, "%d not responding", (int)l->group_missing);
        v->tone = UI_LIGHT_TONE_STALE;
    } else if (l->group_count && l->group_on > 0 && l->group_on < l->group_count) {
        snprintf(s, n, "%d of %d on", (int)l->group_on, (int)l->group_count);
        v->tone = UI_LIGHT_TONE_HI;
    } else if (v->lit && l->brightness >= 0) {
        snprintf(s, n, "%s · %d %%", "On", l->brightness);
        v->tone = UI_LIGHT_TONE_HI;
    } else {
        snprintf(s, n, "%s", v->lit ? "On" : "Off");
        if (v->lit) v->tone = UI_LIGHT_TONE_HI;
    }
}

void ui_light_view(const ui_light_t *l, const ui_tap_t *t, bool online, ui_light_view_t *v)
{
    memset(v, 0, sizeof(*v));
    v->lit = !l->scene && l->on == 1;
    v->unknown = !l->scene && l->on < 0;
    v->away = v->unknown && l->link != UI_LINK_OK;
    v->mark = v->unknown && l->link == UI_LINK_UNREACHABLE;
    v->pending = t->state == TAP_PENDING;
    v->asked = -1;
    caption(l, t, v);
    if (v->away) {
        // A Bluetooth light (through the computer) has no LAN Control to check.
        v->hint = l->link == UI_LINK_SEARCHING
                      ? (l->bluetooth ? "Looking for it over Bluetooth." : "Looking for it on your network.")
                  : l->bluetooth ? "Check it's on, near the computer, and not in use by the Govee app."
                                 : "Check it's plugged in and LAN Control is on in the Govee app.";
    }
    bool two = v->unknown && !v->away && l->can_on_off;  // On / Off rather than a guess
    bool dimmable = l->brightness >= 0;
    v->control = two ? UI_LIGHT_CTRL_ON_OFF
                 : v->away ? UI_LIGHT_CTRL_NONE
                 : dimmable ? UI_LIGHT_CTRL_BAR
                            : UI_LIGHT_CTRL_POWER;
    // The colour button sits beside the bar or the power button, never beside On / Off.
    v->looks = !two && ui_light_has_looks(l, online);
    v->look_pending = v->pending && (t->verb == TAP_RGB || t->verb == TAP_CT);
    // The one just asked for stands out while its request is out.
    if (two && (v->pending || t->state == TAP_SENT) && t->verb == TAP_SET && (t->on == 0 || t->on == 1)) {
        v->asked = (int8_t)t->on;
    }
    // Off: the bar keeps the level the light will come back at; while a level is pending, the asked one.
    bool bri = v->pending && t->verb == TAP_BRI;
    v->level_lit = v->lit || bri;
    v->level = bri ? (int)t->arg : l->brightness;
    if (v->level < 1) v->level = 1;
    // A group is never toggled: its button says what a tap will ask.
    v->power_text = v->lit && (!l->group_count || group_all_on(l)) ? "Turn off" : v->unknown ? "Switch" : "Turn on";
}

ui_light_tap_t ui_light_tap(const ui_light_t *l)
{
    if (l->on < 0 && l->link != UI_LINK_OK) return (ui_light_tap_t){.what = UI_LIGHT_TAP_EXPLAIN, .on = -1};
    if (l->on < 0 && l->can_on_off) return (ui_light_tap_t){.what = UI_LIGHT_TAP_CHOOSE, .on = -1};
    return (ui_light_tap_t){.what = UI_LIGHT_TAP_ASK, .verb = TAP_TOGGLE, .on = l->on < 0 ? -1 : !l->on};
}

void ui_light_group_rule(const ui_light_t *l, int *verb, int *on)
{
    if (*verb != TAP_TOGGLE || !l->group_count) return;
    *verb = TAP_SET;  // "off" when all that answer are on, else "on"
    *on = !group_all_on(l);
}

bool ui_light_all_off(const ui_light_t *l, bool pending, int *verb)
{
    if (l->scene || pending) return false;
    // "off" where the companion takes it: never flips a light that turned off meanwhile, and
    // reaches switches whose state isn't known. A group is never toggled.
    if (l->group_count) {
        *verb = TAP_SET;
        return l->on == 1;
    }
    if (l->can_on_off && (l->on == 1 || (l->on < 0 && l->link == UI_LINK_OK))) {
        *verb = TAP_SET;
        return true;
    }
    *verb = TAP_TOGGLE;
    return l->on == 1;
}

bool ui_light_explain(const ui_light_t *l, char *buf, int n, bool *searching)
{
    if (l->on >= 0 || l->link == UI_LINK_OK) return false;
    *searching = l->link == UI_LINK_SEARCHING;
    if (*searching) snprintf(buf, n, "Still looking for %s", l->name);
    else snprintf(buf, n, "%s isn't responding", l->name);
    return true;
}

ui_lights_tally_t ui_lights_tally(const ui_light_t *ls, int n)
{
    ui_lights_tally_t t = {0};
    for (int i = 0; i < n; i++) {
        const ui_light_t *l = &ls[i];
        if (l->scene) {
            t.scenes++;
            continue;
        }
        t.lights++;
        t.on += l->on == 1;
        t.known += l->on >= 0;  // a light that can't say (away, or a switch that never does) is not counted
        t.lost += l->on < 0 && l->link == UI_LINK_UNREACHABLE;
    }
    return t;
}

// How many are on (of those that can say) and how many aren't responding.
void ui_lights_tally_text(const ui_lights_tally_t *t, char *buf, int n)
{
    char head[32] = "", tail[32] = "";
    if (t->known > 0) snprintf(head, sizeof(head), "%d of %d on", t->on, t->known);
    if (t->lost > 0) snprintf(tail, sizeof(tail), "%d not responding", t->lost);
    snprintf(buf, n, "%s%s%s", head, head[0] && tail[0] ? " · " : "", tail);
}

bool ui_light_entry_shown(const ui_light_entry_t *e, const ui_vis_tap_t *v)
{
    return v->state == TAP_PENDING ? !v->want_hidden : !e->hidden;
}

void ui_light_entry_view(const ui_light_entry_t *e, const ui_vis_tap_t *v, const char *reason,
                         ui_light_entry_view_t *out)
{
    memset(out, 0, sizeof(*out));
    out->shown = ui_light_entry_shown(e, v);
    out->pending = v->state == TAP_PENDING;
    out->tone = UI_LIGHT_TONE_PLAIN;
    char *s = out->detail;
    int n = (int)sizeof(out->detail);
    if (out->pending) {
        snprintf(s, n, "%s", v->want_hidden ? "Hiding…" : "Showing…");
        out->tone = UI_LIGHT_TONE_PENDING;
    } else if (v->state == TAP_FAILED) {
        const char *why = v->refused ? ui_reason_text(reason) : "";
        if (!v->refused) snprintf(s, n, "%s", "No response");
        else if (why[0]) snprintf(s, n, "%s", why);
        else snprintf(s, n, "%s", "Failed");
        if (s[0] >= 'a' && s[0] <= 'z') s[0] = (char)(s[0] - 'a' + 'A');
        out->tone = UI_LIGHT_TONE_FAILED;
    }
}
