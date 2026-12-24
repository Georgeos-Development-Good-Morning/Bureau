// The tap ledger (ui_taps.h): what was asked of a light and has not come back yet. No LVGL.
#include "ui_taps.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_model.h"

// A pool: an entry is found by its light's id, wherever the light is in the list now.
static ui_tap_t s_tap[UI_MAX_LIGHTS];
static char s_hold[sizeof(((ui_tap_t *)0)->id)];  // the light a finger is down on
static ui_vis_tap_t s_vis[UI_VIS_SLOTS];
static char s_vis_reason[UI_ACT_ERROR_LEN];
static char s_vis_sent[UI_ACT_ID_LEN];
static uint32_t s_refusals;

static void set(ui_tap_t *t, int state) { t->state = (uint8_t)state; t->at = ui_model_now(); }

static bool busy(const ui_tap_t *t) { return t->state != TAP_NONE; }

// Where the light `id` is in g_ui.lights now; -1 when it is not there.
static int place_of(const char *id)
{
    for (int i = 0; id[0] && i < g_ui.n_lights; i++) {
        if (strcmp(g_ui.lights[i].id, id) == 0) return i;
    }
    return -1;
}

static ui_tap_t *slot_of(const char *id)
{
    for (int k = 0; id[0] && k < UI_MAX_LIGHTS; k++) {
        if (busy(&s_tap[k]) && strcmp(s_tap[k].id, id) == 0) return &s_tap[k];
    }
    return NULL;
}

static uint8_t bit_of(const ui_tap_t *t)
{
    int i = place_of(t->id);
    return i >= 0 ? (uint8_t)(1u << i) : 0;
}

bool ui_taps_rgb_near(int32_t a, int32_t b)
{
    for (int s = 0; s < 24; s += 8) {
        if (abs((int)((a >> s) & 0xFF) - (int)((b >> s) & 0xFF)) > TAP_RGB_TOL) return false;
    }
    return true;
}

const ui_tap_t *ui_tap(int i)
{
    static const ui_tap_t none;
    const ui_tap_t *t = i >= 0 && i < g_ui.n_lights ? slot_of(g_ui.lights[i].id) : NULL;
    return t ? t : &none;
}

bool ui_taps_pending(int i) { return ui_tap(i)->state == TAP_PENDING; }

int ui_taps_want(int i)
{
    const ui_tap_t *t = ui_tap(i);
    return t->state == TAP_PENDING ? t->on : -1;
}

uint8_t ui_taps_pending_mask(void)
{
    uint8_t m = 0;
    for (int i = 0; i < g_ui.n_lights && i < UI_MAX_LIGHTS; i++) {
        if (ui_taps_pending(i)) m |= (uint8_t)(1u << i);
    }
    return m;
}

bool ui_taps_busy(void)
{
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        if (busy(&s_tap[i])) return true;
    }
    for (int i = 0; i < UI_VIS_SLOTS; i++) {
        if (s_vis[i].state != TAP_NONE) return true;
    }
    return false;
}

const char *ui_taps_tap(int i, int verb, int on, int32_t arg)
{
    if (i < 0 || i >= UI_MAX_LIGHTS || i >= g_ui.n_lights) return NULL;
    const ui_light_t *l = &g_ui.lights[i];
    ui_tap_t *t = slot_of(l->id);
    for (int k = 0; !t && k < UI_MAX_LIGHTS; k++) {
        if (!busy(&s_tap[k])) t = &s_tap[k];
    }
    if (!t) return NULL;  // every entry is in use (never with a list of UI_MAX_LIGHTS)
    if (t->state == TAP_PENDING) {
        if (verb == TAP_TOGGLE && t->verb == TAP_TOGGLE) return NULL;  // a double tap is one request
        if (verb == TAP_SET && t->verb == TAP_SET && t->on == on) return NULL;
    }
    // A scene is never pending: while it still reads "Sent" a second tap is a double tap.
    if (verb == TAP_RUN && t->state == TAP_SENT && t->verb == TAP_RUN) return NULL;
    // A scene the light doesn't have is refused before anything changes.
    if (verb == TAP_SCENE && (arg < 0 || arg >= l->n_scenes)) return NULL;
    snprintf(t->id, sizeof(t->id), "%s", l->id);
    t->verb = verb;
    t->on = on;
    t->arg = arg;
    t->refused = false;
    t->label[0] = t->reason[0] = 0;
    char what[16];
    int state = TAP_PENDING;
    switch (verb) {
    case TAP_RUN:
        snprintf(what, sizeof(what), "%s", "run");
        state = TAP_SENT;  // a scene reports nothing back: say it was sent, never "done"
        break;
    case TAP_SET: snprintf(what, sizeof(what), "%s", on ? "on" : "off"); break;
    case TAP_BRI: snprintf(what, sizeof(what), "bri:%d", (int)arg); break;
    case TAP_RGB: snprintf(what, sizeof(what), "rgb:%06X", (unsigned)(arg & 0xFFFFFF)); break;
    case TAP_CT: snprintf(what, sizeof(what), "ct:%d", (int)arg); break;
    case TAP_SCENE:  // the light's own scene: no more confirmable than an Apple one
        snprintf(what, sizeof(what), "scene:%s", l->scenes[arg].id);
        snprintf(t->label, sizeof(t->label), "%s", l->scenes[arg].name);
        state = TAP_SENT;
        break;
    default: snprintf(what, sizeof(what), "%s", "toggle"); break;
    }
    snprintf(t->sent, sizeof(t->sent), "%s:%s", l->id, what);
    set(t, state);
    return t->sent;
}

// Does the light now look the way the tap asked?
static bool satisfied(const ui_tap_t *t, const ui_light_t *l)
{
    // Searching for it / not responding: only the light's own report can settle this,
    // so a request to it ends as "No response", never "Sent".
    if (l->link != UI_LINK_OK) return false;
    // A light that can't report (an Apple switch): any answer from the companion settles it, as "Sent".
    if ((t->verb == TAP_TOGGLE || t->verb == TAP_SET) && l->group_count && t->on >= 0 && l->on >= 0) {
        // A group is on when every member that answers is (those that don't can't be asked), off when none is.
        return t->on ? l->group_on == l->group_count - l->group_missing : l->group_on == 0;
    }
    if (t->verb == TAP_TOGGLE || t->verb == TAP_SET) return t->on < 0 || l->on < 0 || l->on == t->on;
    if (t->verb == TAP_BRI) return l->on != 0 && (l->brightness < 0 || abs(l->brightness - (int)t->arg) <= 2);
    if (t->verb == TAP_RGB) return l->on != 0 && l->color >= 0 && ui_taps_rgb_near(l->color, t->arg);
    if (t->verb == TAP_CT) return l->on != 0 && l->kelvin > 0 && abs(l->kelvin - (int)t->arg) <= TAP_CT_TOL;
    return true;
}

uint8_t ui_taps_settle(void)
{
    uint8_t changed = 0;
    for (int k = 0; k < UI_MAX_LIGHTS; k++) {
        ui_tap_t *t = &s_tap[k];
        if (!busy(t)) continue;
        int i = place_of(t->id);
        if (i < 0) {
            t->state = TAP_NONE;  // its light is gone
            continue;
        }
        if (t->state != TAP_PENDING) continue;
        const ui_light_t *l = &g_ui.lights[i];
        // Confirmed. A light that can't report its state only gets "Sent".
        if (satisfied(t, l)) {
            set(t, l->on < 0 ? TAP_SENT : TAP_NONE);
            changed |= (uint8_t)(1u << i);
        }
    }
    return changed;
}

uint8_t ui_taps_refuse(const ui_action_result_t *res)
{
    uint8_t changed = 0;
    // Only a refusal changes anything: a colour still waits for the light to show it, and a
    // scene stays "Sent".
    if (!res || res->kind != UI_ACT_LIGHT || res->ok) return 0;
    for (int k = 0; k < UI_MAX_LIGHTS; k++) {
        ui_tap_t *t = &s_tap[k];
        if (!busy(t) || t->state == TAP_FAILED) continue;
        int i = place_of(t->id);
        // A group's action can fail on some members whatever it asked ("1 of 2 failed"): any verb fails it.
        bool group = i >= 0 && g_ui.lights[i].group_count;
        if ((!group && t->verb != TAP_RGB && t->verb != TAP_CT && t->verb != TAP_SCENE) || strcmp(t->sent, res->id) != 0) continue;
        set(t, TAP_FAILED);
        t->refused = true;
        snprintf(t->reason, sizeof(t->reason), "%s", res->error);
        changed |= bit_of(t);
    }
    // A refused hide / show ("<id>:hide|show"): the companion keeps what it had, so the switch goes back with a reason.
    bool vis_changed = false;
    const char *colon = strrchr(res->id, ':');
    bool hide = colon && strcmp(colon + 1, "hide") == 0;
    if (colon && (hide || strcmp(colon + 1, "show") == 0)) {
        for (int i = 0; i < UI_VIS_SLOTS; i++) {
            ui_vis_tap_t *v = &s_vis[i];
            if (v->state != TAP_PENDING || v->want_hidden != hide) continue;
            if (strlen(v->id) != (size_t)(colon - res->id) || strncmp(v->id, res->id, strlen(v->id)) != 0) continue;
            v->state = TAP_FAILED;
            v->at = ui_model_now();
            v->refused = true;
            snprintf(s_vis_reason, sizeof(s_vis_reason), "%s", res->error);
            vis_changed = true;
        }
    }
    if (changed || vis_changed) s_refusals++;
    return changed;
}

uint32_t ui_taps_refusals(void) { return s_refusals; }

uint8_t ui_taps_tick(void)
{
    static const struct {
        uint32_t ms;
        uint8_t next;
    } RULE[] = {[TAP_NONE] = {0, TAP_NONE},
                [TAP_PENDING] = {TAP_PENDING_MS, TAP_FAILED},
                [TAP_SENT] = {TAP_SENT_MS, TAP_NONE},
                [TAP_FAILED] = {TAP_FAILED_MS, TAP_NONE}};
    uint8_t changed = 0;
    uint32_t now = ui_model_now();
    for (int k = 0; k < UI_MAX_LIGHTS; k++) {
        ui_tap_t *t = &s_tap[k];
        if (!busy(t) || now - t->at < RULE[t->state].ms) continue;
        set(t, RULE[t->state].next);
        changed |= bit_of(t);
    }
    return changed;
}

void ui_taps_hold(int i)
{
    s_hold[0] = 0;
    if (i >= 0 && i < g_ui.n_lights) snprintf(s_hold, sizeof(s_hold), "%s", g_ui.lights[i].id);
}

int ui_taps_held(int fallback)
{
    return s_hold[0] ? place_of(s_hold) : fallback;
}

void ui_taps_clear(void)
{
    memset(s_hold, 0, sizeof(s_hold));
    memset(s_tap, 0, sizeof(s_tap));
    memset(s_vis, 0, sizeof(s_vis));
    s_vis_reason[0] = 0;
}

// ---- hide / show ------------------------------------------------------------------------------
static ui_vis_tap_t *vis_slot(const char *id)
{
    for (int i = 0; id && i < UI_VIS_SLOTS; i++) {
        if (s_vis[i].state != TAP_NONE && strcmp(s_vis[i].id, id) == 0) return &s_vis[i];
    }
    return NULL;
}

static const ui_light_entry_t *entry_of(const char *id)
{
    for (int i = 0; id && i < g_ui.n_light_entries; i++) {
        if (strcmp(g_ui.light_entries[i].id, id) == 0) return &g_ui.light_entries[i];
    }
    return NULL;
}

const ui_vis_tap_t *ui_vis_tap(const char *id)
{
    static const ui_vis_tap_t none;
    const ui_vis_tap_t *v = vis_slot(id);
    return v ? v : &none;
}

bool ui_vis_pending(const char *id) { return ui_vis_tap(id)->state == TAP_PENDING; }

const char *ui_vis_reason(void) { return s_vis_reason; }

const char *ui_taps_set_hidden(const char *id, bool hidden)
{
    const ui_light_entry_t *e = entry_of(id);
    if (!e) return NULL;
    ui_vis_tap_t *v = vis_slot(id);
    if (v && v->state == TAP_PENDING && v->want_hidden == hidden) return NULL;  // a double tap is one request
    if (!v) {
        if (e->hidden == hidden) return NULL;  // nothing to ask
        for (int i = 0; i < UI_VIS_SLOTS && !v; i++) {
            if (s_vis[i].state == TAP_NONE) v = &s_vis[i];
        }
        if (!v) return NULL;  // every slot is busy with another entry
    }
    snprintf(v->id, sizeof(v->id), "%s", e->id);
    v->want_hidden = hidden;
    v->refused = false;
    v->state = TAP_PENDING;
    v->at = ui_model_now();
    s_vis_reason[0] = 0;
    snprintf(s_vis_sent, sizeof(s_vis_sent), "%s:%s", e->id, hidden ? "hide" : "show");
    return s_vis_sent;
}

uint8_t ui_taps_settle_visibility(void)
{
    uint8_t changed = 0;
    for (int i = 0; i < UI_VIS_SLOTS; i++) {
        ui_vis_tap_t *v = &s_vis[i];
        if (v->state == TAP_NONE) continue;
        const ui_light_entry_t *e = entry_of(v->id);
        if (!e || (v->state == TAP_PENDING && e->hidden == v->want_hidden)) {
            v->state = TAP_NONE;  // answered, or the entry is gone
            changed |= (uint8_t)(1u << i);
        }
    }
    return changed;
}

uint8_t ui_taps_tick_visibility(void)
{
    uint8_t changed = 0;
    uint32_t now = ui_model_now();
    for (int i = 0; i < UI_VIS_SLOTS; i++) {
        ui_vis_tap_t *v = &s_vis[i];
        if (v->state == TAP_PENDING && now - v->at >= TAP_PENDING_MS) {
            v->state = TAP_FAILED;  // "No response": back to what the companion last said
            v->at = now;
            s_vis_reason[0] = 0;
        } else if (v->state == TAP_FAILED && now - v->at >= TAP_FAILED_MS) {
            v->state = TAP_NONE;
        } else {
            continue;
        }
        changed |= (uint8_t)(1u << i);
    }
    return changed;
}
