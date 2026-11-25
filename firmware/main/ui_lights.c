// Lights: up to six cards. Tap a card to switch the light (or run the scene),
// drag its slider to dim it.
#include <stdio.h>

#include "hub_server.h"
#include "ui_internal.h"

typedef struct {
    lv_obj_t *card, *lamp, *halo, *bulb, *scene, *name, *state, *slider;
} light_card_t;

static light_card_t s_card[UI_MAX_LIGHTS];
static lv_obj_t *s_waiting;

static void light_send(const ui_light_t *l, const char *what)
{
    char id[48];
    snprintf(id, sizeof(id), "%s:%s", l->id, what);
    hub_server_send_action("light", id);
}

static void card_show(int i)
{
    const ui_light_t *l = &g_ui.lights[i];
    light_card_t *c = &s_card[i];
    bool lit = l->scene || l->on == 1;
    uint32_t ident = TK.id[UI_ID_LIGHTS];
    uint32_t color = l->scene ? TK.accent : ident;
    bool pending = (g_ui.lights_pending >> i) & 1;
    // A scene is a button, not a lamp: a sparkle instead of a bulb.
    ui_show(c->lamp, !l->scene);
    ui_show(c->scene, l->scene);
    ui_bg(c->bulb, lit ? color : TK.surface2);
    lv_obj_set_style_border_color(c->halo, UI_HEX(lit ? ui_mix(color, TK.surface, 35) : TK.surface), 0);
    // Tapped here but not confirmed by the companion yet: the bulb breathes.
    ui_pulse(c->bulb, pending, 500);
    // A lit lamp's card glows faintly.
    uint32_t bg = lit && !l->scene ? ui_mix(ident, TK.surface, TK.dark ? 9 : 10) : TK.surface;
    ui_press_style(c->card, bg, TK.press);
    lv_label_set_text(c->name, l->name);
    if (l->scene) lv_label_set_text(c->state, TR("Scene", "Scène"));
    else if (l->on < 0) lv_label_set_text(c->state, UI_DASH);
    else if (l->on && l->brightness >= 0) lv_label_set_text_fmt(c->state, "%s · %d %%", TR("On", "Allumée"), l->brightness);
    else lv_label_set_text(c->state, l->on ? TR("On", "Allumée") : TR("Off", "Éteinte"));
    ui_text_color(c->state, lit && !l->scene ? ident : l->on < 0 && !l->scene ? TK.text3 : TK.text2);
    // Off: the slider keeps the level it will come back at, but in grey.
    lv_obj_set_style_bg_color(c->slider, UI_HEX(lit ? ident : TK.text3), LV_PART_INDICATOR);

    bool dimmable = !l->scene && l->brightness >= 0;
    ui_show(c->slider, dimmable);
    // Leave the slider alone while a finger is dragging it.
    if (dimmable && !lv_obj_has_state(c->slider, LV_STATE_PRESSED)) {
        lv_slider_set_value(c->slider, l->brightness, LV_ANIM_OFF);
    }
}

// Tapping a card switches the light (or runs the scene). The card changes at
// once; the companion's next message confirms or corrects it.
static void tap_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i >= g_ui.n_lights) return;
    ui_light_t *l = &g_ui.lights[i];
    if (l->scene) {
        light_send(l, "run");
        ui_toast(l->name, TK.accent);
        return;
    }
    l->on = l->on == 1 ? 0 : 1;
    g_ui.lights_pending |= 1u << i;
    light_send(l, "toggle");
    ui_nav_broadcast(UI_EV_LIGHTS);
}

// Letting go of the slider sets the brightness (and turns the light on).
static void slider_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i >= g_ui.n_lights) return;
    ui_light_t *l = &g_ui.lights[i];
    char what[16];
    l->brightness = (int)lv_slider_get_value(s_card[i].slider);
    l->on = 1;
    g_ui.lights_pending |= 1u << i;
    snprintf(what, sizeof(what), "bri:%d", l->brightness);
    light_send(l, what);
    ui_nav_broadcast(UI_EV_LIGHTS);
}

static void refresh(void)
{
    ui_show(s_waiting, g_ui.n_lights == 0);
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        ui_show(s_card[i].card, i < g_ui.n_lights);
        if (i < g_ui.n_lights) card_show(i);
    }
}

static void build(lv_obj_t *body)
{
    s_waiting = ui_empty(body, LV_SYMBOL_POWER, TR("Waiting for your lights", "En attente de vos lumières"), NULL);

    // Up to six cards, three across.
    lv_obj_t *grid = ui_box(body);
    lv_obj_set_size(grid, LV_PCT(100), LV_PCT(100));
    lv_obj_set_flex_flow(grid, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_style_pad_gap(grid, UI_GAP, 0);
    const int w = (UI_BODY_W - 2 * UI_GAP) / 3, h = (UI_BODY_H - UI_GAP) / 2;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        light_card_t *c = &s_card[i];
        c->card = ui_card(grid);
        lv_obj_set_size(c->card, w, h);
        lv_obj_set_style_pad_all(c->card, 20, 0);
        lv_obj_add_flag(c->card, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(c->card, tap_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);

        // A bulb: a ring of glow, the glass, and a small base.
        c->lamp = ui_box(c->card);
        lv_obj_set_size(c->lamp, 56, 60);
        c->halo = ui_rect(c->lamp, 0, 0, 56, 56, TK.surface, UI_R_FULL);
        lv_obj_set_style_bg_opa(c->halo, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(c->halo, 4, 0);
        c->bulb = ui_rect(c->lamp, 10, 10, 36, 36, TK.surface2, UI_R_FULL);
        ui_rect(c->lamp, 21, 49, 14, 8, TK.text3, 3);
        c->scene = ui_rect(c->card, 0, 0, 56, 56, ui_mix(TK.accent, TK.surface, 18), UI_R_FULL);
        lv_obj_center(ui_icon(c->scene, UI_GLYPH_SPARKLE, 30, TK.accent));

        c->name = ui_label(c->card, FT.heading, TK.text, "");
        ui_one_line(c->name, LV_PCT(100));
        lv_obj_set_pos(c->name, 0, 74);
        c->state = ui_label(c->card, FT.label, TK.text2, "");
        lv_obj_set_pos(c->state, 0, 102);

        c->slider = ui_slider(c->card, TK.id[UI_ID_LIGHTS], 1, 100);
        lv_obj_set_width(c->slider, LV_PCT(92));
        lv_obj_align(c->slider, LV_ALIGN_BOTTOM_MID, 0, -6);
        lv_obj_add_event_cb(c->slider, slider_cb, LV_EVENT_RELEASED, (void *)(intptr_t)i);
    }
    refresh();
}

static void event(int ev)
{
    if (ev == UI_EV_LIGHTS) refresh();
}

static bool available(void) { return g_ui.set.on[SET_TAB_LIGHTS] && (g_ui.caps & CAP_LIGHTS); }

const ui_page_t ui_page_lights = {
    .name_en = "Lights", .name_fr = "Lumières", .glyph = UI_GLYPH_BULB, .identity = UI_ID_LIGHTS,
    .build = build, .event = event, .available = available,
};
