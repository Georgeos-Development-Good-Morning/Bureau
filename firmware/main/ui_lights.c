// Lights: one card per light and a row of scene buttons.
//
// A card shows the light's real state as the companion last reported it. A tap
// (or the power button) asks for a toggle, the brightness bar asks for a level;
// neither changes the model. The request is "pending" (the bulb breathes and the
// card says "Turning on…") until a `lights` message shows the light in the asked
// state. No confirmation within PENDING_MS: the card says "No response" and keeps
// showing what the companion last said. A light that can't report its state
// (on == -1, e.g. Apple Home through Shortcuts) is labelled "Unverifiable" and a
// request to it only ever reads "Sent", never "On".
//
// Layout: 1-3 lights in one row of tall cards, 4-6 in two rows (3 + 2 for five,
// the second row's cards wider, so there is never a hole). Scenes sit in their own
// row of pill buttons at the bottom.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hub_server.h"
#include "ui_internal.h"

#define SCENE_H    64   // the scene row
#define CTRL_H     56   // brightness bar / power button
#define CARD_PAD   18
#define TALL_H     220  // cards at least this tall get the big bulb
#define PENDING_MS 5000 // no confirmation by then: "No response"
#define FAILED_MS  6000 // how long "No response" stays
#define SENT_MS    2500 // how long "Sent" stays

enum { RQ_NONE, RQ_PENDING, RQ_FAILED, RQ_SENT };
enum { V_TOGGLE, V_BRI, V_RUN };

typedef struct {
    char id[24];
    int state;   // RQ_*
    int verb;    // V_*
    int on;      // asked-for state: 0 / 1, or -1 when it can't be told (any answer will do)
    int bri;     // asked-for brightness (V_BRI)
    uint32_t at; // when `state` began
} req_t;

typedef struct {
    lv_obj_t *card, *halo2, *halo, *disc, *icon, *name, *sub;
    lv_obj_t *slider, *slider_text, *power, *power_text;
    int light;  // index in g_ui.lights
    int icon_size, cw;  // cw: content width
    bool tall;
} card_t;

typedef struct {
    lv_obj_t *btn, *icon, *name;
    int light, name_w;  // name_w: room for the name
} scene_t;

static card_t s_card[UI_MAX_LIGHTS];
static scene_t s_scene[UI_MAX_LIGHTS];
static int s_cards_built, s_scenes_built;  // pools: built on first need, reused after
static int s_layout_lights = -1, s_layout_scenes = -1;
static req_t s_req[UI_MAX_LIGHTS];
static lv_obj_t *s_body, *s_empty, *s_offline, *s_summary, *s_all_off;
static lv_timer_t *s_timer;
static bool s_quiet;  // our own broadcast: don't reconcile again

static void card_show(card_t *c);
static void scene_show(scene_t *s);

// ---- requests -------------------------------------------------------------------------------
static void light_send(const ui_light_t *l, const char *what)
{
    char id[48];
    snprintf(id, sizeof(id), "%s:%s", l->id, what);
    hub_server_send_action("light", id);
}

static uint8_t pending_mask(void)
{
    uint8_t m = 0;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        if (s_req[i].state == RQ_PENDING) m |= 1u << i;
    }
    return m;
}

// Tells Home (and anyone else) which lights are waiting for an answer.
static void publish_pending(void)
{
    uint8_t m = pending_mask();
    if (m == g_ui.lights_pending) return;
    g_ui.lights_pending = m;
    s_quiet = true;
    ui_nav_broadcast(UI_EV_LIGHTS);
    s_quiet = false;
}

static void timer_wake(void)
{
    if (s_timer) lv_timer_resume(s_timer);
}

static void show_light(int i)
{
    for (int k = 0; k < s_cards_built; k++) {
        if (s_card[k].light == i) card_show(&s_card[k]);
    }
    for (int k = 0; k < s_scenes_built; k++) {
        if (s_scene[k].light == i) scene_show(&s_scene[k]);
    }
}

static void request(int i, int verb, int on, int bri)
{
    const ui_light_t *l = &g_ui.lights[i];
    req_t *r = &s_req[i];
    snprintf(r->id, sizeof(r->id), "%s", l->id);
    r->verb = verb;
    r->on = on;
    r->bri = bri;
    r->at = lv_tick_get();
    if (verb == V_RUN) {
        light_send(l, "run");
        r->state = RQ_SENT;  // a scene reports nothing back: say it was sent, never "done"
    } else if (verb == V_BRI) {
        char what[16];
        snprintf(what, sizeof(what), "bri:%d", bri);
        light_send(l, what);
        r->state = RQ_PENDING;
    } else {
        light_send(l, "toggle");
        r->state = RQ_PENDING;
    }
    timer_wake();
    show_light(i);
    publish_pending();
}

// Does the light now look the way the request asked?
static bool satisfied(const req_t *r, const ui_light_t *l)
{
    if (r->verb == V_TOGGLE) return r->on < 0 || l->on == r->on;
    if (r->verb == V_BRI) return l->on != 0 && (l->brightness < 0 || abs(l->brightness - r->bri) <= 2);
    return true;
}

// A `lights` message came (or Home changed something): settle what it answers.
static void reconcile(void)
{
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        req_t *r = &s_req[i];
        if (r->state == RQ_NONE) continue;
        if (i >= g_ui.n_lights || strcmp(r->id, g_ui.lights[i].id) != 0) {
            r->state = RQ_NONE;  // the list changed under us
            continue;
        }
        if (r->state != RQ_PENDING) continue;
        const ui_light_t *l = &g_ui.lights[i];
        if (satisfied(r, l)) {
            // Confirmed. A light that can't report its state only gets "Sent".
            r->state = l->on < 0 ? RQ_SENT : RQ_NONE;
            r->at = lv_tick_get();
        }
    }
    // Home's lights tile toggled one: follow it here too, with the same timeout.
    for (int i = 0; i < g_ui.n_lights; i++) {
        if (!((g_ui.lights_pending >> i) & 1) || s_req[i].state == RQ_PENDING) continue;
        req_t *r = &s_req[i];
        snprintf(r->id, sizeof(r->id), "%s", g_ui.lights[i].id);
        r->state = RQ_PENDING;
        r->verb = V_TOGGLE;
        r->on = (g_ui.lights_want >> i) & 1;  // the state Home's tap asked for
        r->at = lv_tick_get();
        timer_wake();
    }
}

static void timer_cb(lv_timer_t *t)
{
    uint32_t now = lv_tick_get();
    bool busy = false;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        req_t *r = &s_req[i];
        uint32_t age = now - r->at;
        int was = r->state;
        if (r->state == RQ_PENDING && age >= PENDING_MS) r->state = RQ_FAILED, r->at = now;
        else if (r->state == RQ_FAILED && age >= FAILED_MS) r->state = RQ_NONE;
        else if (r->state == RQ_SENT && age >= SENT_MS) r->state = RQ_NONE;
        if (r->state != was && i < g_ui.n_lights) show_light(i);
        busy |= r->state != RQ_NONE;
    }
    publish_pending();
    if (!busy) lv_timer_pause(t);
}

// ---- colours ------------------------------------------------------------------------------
// The colours of a card. A lit card glows with the lights colour (Aurora fills
// it with it, like its Home tiles); an unlit one is a plain card.
typedef struct {
    uint32_t bg, press, text, text2, hi;   // card, its text, the "On · 80 %" line
    uint32_t disc, disc_fg, halo, halo2;   // the bulb
    uint32_t track, fill, fill_fg, grip;   // brightness bar while lit
    uint32_t btn, btn_fg, btn_press;       // power button while lit
} lpal_t;

static lpal_t lpal(bool lit)
{
    uint32_t id = TK.id[UI_ID_LIGHTS], ink = ui_ink_on(id);
    lpal_t p = {TK.surface, TK.press, TK.text, TK.text2, TK.text2, TK.surface2, TK.text2, 0, 0,
                TK.surface2, TK.text3, ui_ink_on(TK.text3), TK.surface, TK.surface2, TK.text, TK.press};
    if (!lit) return p;
    if (TK.fill_tiles) {
        p.bg = id;
        p.press = ui_mix(0x000000, id, 12);
        p.text = p.hi = ink;
        p.text2 = ui_mix(ink, id, 70);
        p.disc = 0xFFFFFF;
        p.disc_fg = ink;
        p.halo = ui_mix(0xFFFFFF, id, 40);
        p.halo2 = ui_mix(0xFFFFFF, id, 18);
        p.track = ui_mix(0x000000, id, 14);
        p.fill = 0xFFFFFF;
        p.fill_fg = ink;
        p.grip = id;
        p.btn = 0xFFFFFF;
        p.btn_fg = ink;
        p.btn_press = ui_mix(0x000000, 0xFFFFFF, 10);
        return p;
    }
    p.bg = ui_mix(id, TK.surface, TK.dark ? 11 : 14);
    p.press = ui_mix(id, TK.surface, 22);
    p.hi = TK.dark ? id : TK.text;
    p.disc = id;
    p.disc_fg = ink;
    p.halo = ui_mix(id, p.bg, 26);
    p.halo2 = ui_mix(id, p.bg, 11);
    p.track = ui_mix(id, TK.surface2, 14);
    p.fill = id;
    p.fill_fg = ink;
    p.grip = ink;
    p.btn = id;
    p.btn_fg = ink;
    p.btn_press = ui_mix(0x000000, id, 15);
    return p;
}
// ---- touch ----------------------------------------------------------------------------------
static bool was_swipe(void)
{
    lv_indev_t *in = lv_indev_active();
    return in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE;
}

static void toggle_cb(lv_event_t *e)
{
    int i = ((card_t *)lv_event_get_user_data(e))->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights) return;
    const ui_light_t *l = &g_ui.lights[i];
    if (s_req[i].state == RQ_PENDING && s_req[i].verb == V_TOGGLE) return;  // a double tap is one request
    request(i, V_TOGGLE, l->on < 0 ? -1 : !l->on, 0);
}

// The level inside the fill once it is wide enough, else just after its end.
static void slider_text_set(card_t *c, int v, bool lit)
{
    lpal_t p = lpal(lit);
    lv_label_set_text_fmt(c->slider_text, "%d %%", v);
    int fill_w = v * c->cw / 100;
    bool on_fill = fill_w > 84;
    ui_text_color(c->slider_text, on_fill ? p.fill_fg : p.text2);
    lv_obj_align(c->slider_text, LV_ALIGN_LEFT_MID, on_fill ? 18 : fill_w + 14, 0);
}

static void slider_cb(lv_event_t *e)
{
    card_t *c = lv_event_get_user_data(e);
    int i = c->light;
    if (i < 0 || i >= g_ui.n_lights) return;
    int v = (int)lv_slider_get_value(c->slider);
    if (lv_event_get_code(e) == LV_EVENT_VALUE_CHANGED) {
        // Dragging previews the level as if lit.
        lpal_t p = lpal(true);
        slider_text_set(c, v, true);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(p.fill), LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(p.grip), LV_PART_KNOB);
        return;
    }
    request(i, V_BRI, 1, v);  // released: ask for that level (it also turns the light on)
}

static void scene_cb(lv_event_t *e)
{
    int i = ((scene_t *)lv_event_get_user_data(e))->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights) return;
    request(i, V_RUN, -1, 0);
}

static void all_off_cb(lv_event_t *e)
{
    (void)e;
    for (int i = 0; i < g_ui.n_lights; i++) {
        const ui_light_t *l = &g_ui.lights[i];
        if (!l->scene && l->on == 1 && s_req[i].state != RQ_PENDING) request(i, V_TOGGLE, 0, 0);
    }
}

// ---- building blocks ------------------------------------------------------------------------
// A brightness bar: a CTRL_H tall track that fills with the light's colour, the
// level written inside, a thin grip at the end of the fill. Dragging it never
// changes page. (A candidate for ui_comp: "fill slider".)
static lv_obj_t *fill_slider(lv_obj_t *parent, card_t *c)
{
    lv_obj_t *s = lv_slider_create(parent);
    lv_obj_remove_style_all(s);
    lv_slider_set_range(s, 1, 100);
    lv_obj_set_height(s, CTRL_H);
    lv_obj_add_flag(s, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_remove_flag(s, LV_OBJ_FLAG_GESTURE_BUBBLE | LV_OBJ_FLAG_SCROLL_CHAIN | LV_OBJ_FLAG_SCROLL_ON_FOCUS);
    lv_obj_set_style_bg_opa(s, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_bg_color(s, UI_HEX(TK.surface2), LV_PART_MAIN);
    lv_obj_set_style_radius(s, UI_R_CHIP, LV_PART_MAIN);
    lv_obj_set_style_bg_opa(s, LV_OPA_COVER, LV_PART_INDICATOR);
    lv_obj_set_style_radius(s, UI_R_CHIP, LV_PART_INDICATOR);
    // The knob is a 4 x 24 grip centred on the end of the fill.
    lv_obj_set_style_bg_opa(s, LV_OPA_COVER, LV_PART_KNOB);
    lv_obj_set_style_radius(s, 2, LV_PART_KNOB);
    lv_obj_set_style_pad_hor(s, -(CTRL_H / 2 - 2), LV_PART_KNOB);
    lv_obj_set_style_pad_ver(s, -16, LV_PART_KNOB);
    lv_obj_set_style_translate_x(s, -8, LV_PART_KNOB);
    c->slider_text = ui_label(s, FT.heading, TK.text2, "");
    lv_obj_align(c->slider_text, LV_ALIGN_LEFT_MID, 18, 0);
    lv_obj_add_event_cb(s, slider_cb, LV_EVENT_VALUE_CHANGED, c);
    lv_obj_add_event_cb(s, slider_cb, LV_EVENT_RELEASED, c);
    return s;
}

static void card_icon(card_t *c, int size)
{
    if (c->icon && c->icon_size == size) return;
    if (c->icon) lv_obj_delete(c->icon);
    c->icon = ui_icon(c->disc, UI_GLYPH_BULB, size, TK.text3);
    c->icon_size = size;
    lv_obj_center(c->icon);
}

static card_t *card_get(int k)
{
    card_t *c = &s_card[k];
    if (k < s_cards_built) return c;
    s_cards_built = k + 1;
    memset(c, 0, sizeof(*c));
    c->card = ui_card(s_body);
    lv_obj_set_style_pad_all(c->card, CARD_PAD, 0);
    lv_obj_add_flag(c->card, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(c->card, toggle_cb, LV_EVENT_CLICKED, c);
    // Glow rings behind the big bulb (tall cards, light on).
    c->halo2 = ui_rect(c->card, 0, 0, 10, 10, TK.surface, UI_R_FULL);
    c->halo = ui_rect(c->card, 0, 0, 10, 10, TK.surface, UI_R_FULL);
    c->disc = ui_rect(c->card, 0, 0, 48, 48, TK.surface2, UI_R_FULL);
    c->name = ui_label(c->card, FT.heading, TK.text, "");
    c->sub = ui_label(c->card, FT.label, TK.text2, "");
    c->slider = fill_slider(c->card, c);
    c->power = ui_box(c->card);
    lv_obj_set_height(c->power, CTRL_H);
    lv_obj_set_style_radius(c->power, UI_R_CHIP, 0);
    lv_obj_add_flag(c->power, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(c->power, toggle_cb, LV_EVENT_CLICKED, c);
    lv_obj_t *row = ui_hbox(c->power, UI_SP_S);
    lv_obj_center(row);
    ui_label(row, FT.icon_sm, TK.text, LV_SYMBOL_POWER);
    c->power_text = ui_label(row, FT.heading, TK.text, "");
    return c;
}

static scene_t *scene_get(int k)
{
    scene_t *s = &s_scene[k];
    if (k < s_scenes_built) return s;
    s_scenes_built = k + 1;
    s->btn = ui_box(s_body);
    lv_obj_set_style_radius(s->btn, UI_R_FULL, 0);
    lv_obj_set_style_pad_hor(s->btn, UI_SP_L, 0);
    lv_obj_add_flag(s->btn, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(s->btn, scene_cb, LV_EVENT_CLICKED, s);
    lv_obj_set_flex_flow(s->btn, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(s->btn, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(s->btn, UI_SP_S, 0);
    s->icon = ui_icon(s->btn, UI_GLYPH_SPARKLE, 24, TK.accent);
    s->name = ui_label(s->btn, FT.heading, TK.text, "");
    lv_label_set_long_mode(s->name, LV_LABEL_LONG_DOT);
    return s;
}

// Places a card's parts for its size: a big bulb in the middle of a tall card, a
// small one beside the name in a short card.
static void card_place(card_t *c, int x, int y, int w, int h)
{
    lv_obj_set_pos(c->card, x, y);
    lv_obj_set_size(c->card, w, h);
    int cw = w - 2 * CARD_PAD, ch = h - 2 * CARD_PAD;
    c->tall = h >= TALL_H;
    c->cw = cw;
    lv_obj_set_size(c->slider, cw, CTRL_H);
    lv_obj_set_pos(c->slider, 0, ch - CTRL_H);
    lv_obj_set_size(c->power, cw, CTRL_H);
    lv_obj_set_pos(c->power, 0, ch - CTRL_H);
    if (c->tall) {
        lv_obj_set_style_text_font(c->name, FT.title, 0);
        ui_one_line(c->name, cw);
        lv_obj_set_pos(c->name, 0, 0);
        ui_one_line(c->sub, cw);
        lv_obj_set_pos(c->sub, 0, 32);
        int top = 60, bottom = ch - CTRL_H, room = bottom - top;
        int d = room >= 200 ? 96 : 80;
        int cx = cw / 2, cy = top + room / 2;
        lv_obj_set_size(c->disc, d, d);
        lv_obj_set_pos(c->disc, cx - d / 2, cy - d / 2);
        int h1 = d + 28, h2 = d + (room >= 200 ? 76 : 60);
        if (h2 > room) h2 = room;
        lv_obj_set_size(c->halo, h1, h1);
        lv_obj_set_pos(c->halo, cx - h1 / 2, cy - h1 / 2);
        lv_obj_set_size(c->halo2, h2, h2);
        lv_obj_set_pos(c->halo2, cx - h2 / 2, cy - h2 / 2);
        card_icon(c, d >= 96 ? 44 : 36);
    } else {
        lv_obj_set_size(c->disc, 48, 48);
        lv_obj_set_pos(c->disc, 0, 0);
        lv_obj_set_style_text_font(c->name, FT.heading, 0);
        ui_one_line(c->name, cw - 62);
        lv_obj_set_pos(c->name, 62, 0);
        ui_one_line(c->sub, cw - 62);
        lv_obj_set_pos(c->sub, 62, 26);
        card_icon(c, 26);
    }
}

// Lays out `nl` light cards over the body (above the scene row when there is one).
static void layout(int nl, int ns)
{
    if (nl == s_layout_lights && ns == s_layout_scenes) return;
    s_layout_lights = nl;
    s_layout_scenes = ns;
    int area_h = nl > 0 && ns > 0 ? UI_BODY_H - SCENE_H - UI_GAP : UI_BODY_H;
    int rows = nl <= 3 ? 1 : 2;
    int first = nl <= 3 ? nl : (nl + 1) / 2;  // 4: 2 + 2, 5: 3 + 2, 6: 3 + 3
    int h = rows == 1 ? area_h : (area_h - UI_GAP) / 2;
    for (int k = 0; k < nl; k++) {
        int row = k < first ? 0 : 1;
        int n_in_row = row == 0 ? first : nl - first;
        int col = row == 0 ? k : k - first;
        int w = (UI_BODY_W - (n_in_row - 1) * UI_GAP) / n_in_row;
        card_place(card_get(k), col * (w + UI_GAP), row * (h + UI_GAP), w, h);
    }
    // Scenes: one row of pills; with no lights at all they become big buttons.
    if (ns > 0) {
        int sh = nl > 0 ? SCENE_H : (ns <= 3 ? 120 : 96);
        int per_row = nl > 0 ? ns : (ns <= 3 ? ns : (ns + 1) / 2);
        for (int k = 0; k < ns; k++) {
            scene_t *s = scene_get(k);
            int row = k / per_row, col = k % per_row;
            int n_in_row = row == 0 ? per_row : ns - per_row;
            int w = (UI_BODY_W - (n_in_row - 1) * UI_GAP) / n_in_row;
            int y = nl > 0 ? UI_BODY_H - SCENE_H : (UI_BODY_H - (ns > per_row ? 2 * sh + UI_GAP : sh)) / 2 + row * (sh + UI_GAP);
            lv_obj_set_pos(s->btn, col * (w + UI_GAP), y);
            lv_obj_set_size(s->btn, w, sh);
            lv_obj_set_style_radius(s->btn, nl > 0 ? UI_R_FULL : UI_R_CARD, 0);
            s->name_w = w - 2 * UI_SP_L - 24 - UI_SP_S;
        }
    }
}

// ---- painting -------------------------------------------------------------------------------
static void card_show(card_t *c)
{
    int i = c->light;
    if (i < 0 || i >= g_ui.n_lights) return;
    const ui_light_t *l = &g_ui.lights[i];
    const req_t *r = &s_req[i];
    bool lit = l->on == 1, unknown = l->on < 0, pending = r->state == RQ_PENDING;
    bool dimmable = l->brightness >= 0;

    lpal_t p = lpal(lit);
    ui_press_style(c->card, p.bg, p.press);
    ui_text_color(c->name, p.text);
    // An unverifiable light's bulb is an outline: we can't know if it is lit.
    ui_bg(c->disc, unknown ? p.bg : p.disc);
    ui_icon_color(c->icon, unknown ? TK.text3 : p.disc_fg);
    lv_obj_set_style_border_width(c->disc, unknown ? 2 : 0, 0);
    lv_obj_set_style_border_color(c->disc, UI_HEX(TK.text3), 0);
    ui_show(c->halo, c->tall && lit);
    ui_show(c->halo2, c->tall && lit);
    ui_bg(c->halo, p.halo);
    ui_bg(c->halo2, p.halo2);
    // Waiting for the companion: the bulb breathes.
    ui_pulse(c->disc, pending, 500);

    if (strcmp(lv_label_get_text(c->name), l->name) != 0) lv_label_set_text(c->name, l->name);

    char sub[48];
    uint32_t sub_c = p.text2;
    if (pending) {
        if (r->verb == V_BRI) snprintf(sub, sizeof(sub), TR("Setting %d %%…", "Réglage à %d %%…"), r->bri);
        else snprintf(sub, sizeof(sub), "%s", r->on == 1 ? TR("Turning on…", "Allumage…")
                                              : r->on == 0 ? TR("Turning off…", "Extinction…")
                                                           : TR("Sending…", "Envoi…"));
        sub_c = lit && TK.fill_tiles ? p.text : TK.accent;
    } else if (r->state == RQ_FAILED) {
        snprintf(sub, sizeof(sub), "%s", TR("No response", "Pas de réponse"));
        sub_c = lit && TK.fill_tiles ? p.text : TK.hot;
    } else if (r->state == RQ_SENT) {
        snprintf(sub, sizeof(sub), "%s", TR("Sent", "Envoyé"));
    } else if (unknown) {
        snprintf(sub, sizeof(sub), "%s", TR("Unverifiable", "Non vérifiable"));
        sub_c = TK.text3;
    } else if (lit && dimmable) {
        snprintf(sub, sizeof(sub), "%s · %d %%", TR("On", "Allumée"), l->brightness);
        sub_c = p.hi;
    } else {
        snprintf(sub, sizeof(sub), "%s", lit ? TR("On", "Allumée") : TR("Off", "Éteinte"));
        if (lit) sub_c = p.hi;
    }
    lv_label_set_text(c->sub, sub);
    ui_text_color(c->sub, sub_c);

    ui_show(c->slider, dimmable);
    ui_show(c->power, !dimmable);
    if (dimmable) {
        // Off: the bar keeps the level the light will come back at, in grey.
        bool fill_lit = lit || (pending && r->verb == V_BRI);
        lpal_t f = lpal(fill_lit);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(f.fill), LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(f.grip), LV_PART_KNOB);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(p.track), LV_PART_MAIN);
        // Leave the bar alone under a finger; while a level is pending, show the asked level.
        if (!lv_obj_has_state(c->slider, LV_STATE_PRESSED)) {
            int v = pending && r->verb == V_BRI ? r->bri : l->brightness;
            if (v < 1) v = 1;
            lv_slider_set_value(c->slider, v, LV_ANIM_OFF);
            slider_text_set(c, v, fill_lit);
        }
    } else {
        ui_press_style(c->power, p.btn, p.btn_press);
        lv_obj_t *row = lv_obj_get_child(c->power, 0);
        ui_text_color(lv_obj_get_child(row, 0), p.btn_fg);
        ui_text_color(c->power_text, p.btn_fg);
        lv_label_set_text(c->power_text, lit       ? TR("Turn off", "Éteindre")
                                         : unknown ? TR("Switch", "Basculer")
                                                   : TR("Turn on", "Allumer"));
    }
}

static void scene_show(scene_t *s)
{
    int i = s->light;
    if (i < 0 || i >= g_ui.n_lights) return;
    bool sent = s_req[i].state == RQ_SENT;
    uint32_t bg = TK.fill_tiles ? ui_mix(TK.accent, TK.surface, 22) : TK.surface;
    ui_press_style(s->btn, sent ? ui_mix(TK.ok, TK.surface, 18) : bg, ui_mix(TK.accent, TK.surface, 40));
    ui_icon_color(s->icon, sent ? TK.ok : TK.accent);
    // A scene reports nothing back, so the most it can say is "Sent".
    if (sent) {
        char buf[64];
        snprintf(buf, sizeof(buf), "%s  " LV_SYMBOL_OK, TR("Sent", "Envoyé"));
        lv_label_set_text(s->name, buf);
    } else {
        lv_label_set_text(s->name, g_ui.lights[i].name);
    }
    ui_text_color(s->name, sent ? TK.ok : TK.text);
    const char *t = lv_label_get_text(s->name);
    int tw = lv_text_get_width(t, strlen(t), FT.heading, 0);
    lv_obj_set_width(s->name, tw < s->name_w ? tw + 1 : s->name_w);
}

static void refresh(void)
{
    int nl = 0, ns = 0, on = 0;
    for (int i = 0; i < g_ui.n_lights; i++) {
        if (g_ui.lights[i].scene) ns++;
        else nl++, on += g_ui.lights[i].on == 1;
    }
    bool none = g_ui.n_lights == 0;
    ui_show(s_empty, none && g_ui.online);
    ui_show(s_offline, none && !g_ui.online);
    layout(nl, ns);
    int kl = 0, ks = 0;
    for (int i = 0; i < g_ui.n_lights; i++) {
        if (g_ui.lights[i].scene) s_scene[ks++].light = i;
        else s_card[kl++].light = i;
    }
    for (int k = 0; k < s_cards_built; k++) {
        ui_show(s_card[k].card, k < nl);
        if (k < nl) card_show(&s_card[k]);
        else s_card[k].light = -1;
    }
    for (int k = 0; k < s_scenes_built; k++) {
        ui_show(s_scene[k].btn, k < ns);
        if (k < ns) scene_show(&s_scene[k]);
        else s_scene[k].light = -1;
    }
    // Header: how many are on, and a way to switch them all off.
    if (nl == 0) lv_label_set_text(s_summary, "");
    else if (g_ui.fr) lv_label_set_text_fmt(s_summary, "%d sur %d allumée%s", on, nl, on > 1 ? "s" : "");
    else lv_label_set_text_fmt(s_summary, "%d of %d on", on, nl);
    ui_show(s_all_off, on > 0);
}

// ---- page -----------------------------------------------------------------------------------
static void build(lv_obj_t *body)
{
    s_body = body;
    s_cards_built = s_scenes_built = 0;
    s_layout_lights = s_layout_scenes = -1;
    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_LIGHTS);
    s_summary = ui_label(actions, FT.label, TK.text2, "");
    s_all_off = ui_button(actions, TR("All off", "Tout éteindre"), UI_BTN_SECONDARY, all_off_cb, NULL);
    lv_obj_set_style_text_font(ui_btn_label(s_all_off), FT.label, 0);
    lv_obj_set_style_bg_color(s_all_off, UI_HEX(TK.surface), 0);

    s_empty = ui_empty(body, LV_SYMBOL_POWER, TR("No lights yet", "Aucune lumière"),
                       TR("Add lights and scenes in the Bureau app on your computer.",
                          "Ajoutez lumières et scènes dans l'app Bureau sur votre ordinateur."));
    s_offline = ui_empty(body, LV_SYMBOL_POWER, TR("Computer offline", "Ordinateur hors ligne"),
                         TR("Lights are switched through the Bureau app on your computer.",
                            "Les lumières passent par l'app Bureau sur votre ordinateur."));
    // Requests outlive a rebuild (theme or language change): keep timing them.
    s_timer = lv_timer_create(timer_cb, 250, NULL);
    bool busy = false;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) busy |= s_req[i].state != RQ_NONE;
    if (!busy) lv_timer_pause(s_timer);
    reconcile();
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_LIGHTS:
        if (s_quiet) break;
        reconcile();
        refresh();
        publish_pending();
        break;
    case UI_EV_ONLINE: refresh(); break;
    case UI_EV_DESTROY:
        if (s_timer) lv_timer_delete(s_timer);
        s_timer = NULL;
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_LIGHTS] && (g_ui.caps & CAP_LIGHTS); }

const ui_page_t ui_page_lights = {
    .name_en = "Lights", .name_fr = "Lumières", .glyph = UI_GLYPH_BULB, .identity = UI_ID_LIGHTS,
    .build = build, .event = event, .available = available,
};
