// Lights: one card per light and a row of scene buttons.
//
// A card shows the light's real state as the companion last reported it. A tap
// (or the power button) asks for a toggle, the brightness bar asks for a level;
// neither changes the model. The request is "pending" (the bulb breathes and the
// card says "Turning on…") until a `lights` message shows the light in the asked
// state. No confirmation within 5 s: the card says "No response" and keeps
// showing what the companion last said. A light that can't report its state
// (on == -1, e.g. Apple Home through Shortcuts) is labelled "Unverifiable" and a
// request to it only ever reads "Sent", never "On". A light that could report but
// hasn't (`link` in PROTOCOL.md: a Govee light the companion is still looking for,
// or one that stopped answering) reads "Searching…" or "Not responding" instead,
// in the stale colour, with the same outline bulb. It has no controls until it
// answers: the bar or button gives way to a line saying what to do, a light that
// isn't responding gets a warning dot on its bulb, and a tap explains instead of
// sending something that can only fail.
//
// A light whose state can't be known (an Apple Home switch) gets two buttons, On and
// Off, when the companion takes those (`can_on_off`): a single "Switch" would be a
// guess. The card itself does nothing then; the buttons are the controls.
//
// Layout: 1-3 lights in one row of tall cards, 4-6 in two rows (3 + 2 for five,
// the second row's cards wider, so there is never a hole). Scenes sit in their own
// row of pill buttons at the bottom.
//
// A light that takes colours or has scenes of its own (Govee: `can_color` / `scenes` in
// PROTOCOL.md) gets a round colour button beside its bar, showing the colour the light reports
// (a sparkle while that isn't known). It opens a sheet with eight colours and three whites
// (when `can_color`) and the light's scenes. A colour or white is pending until a `lights`
// message shows it (within RGB_TOL per channel / CT_TOL kelvin); a scene, like an Apple scene,
// only ever reads "Sent". An `action_result` saying the light didn't take one reads "Failed".
// A lit light whose colour is known tints its bulb with it (data, like Music's album accent).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hub_server.h"
#include "ui_internal.h"

#define SCENE_H    64   // the scene row
#define CTRL_H     56   // brightness bar / power button
#define CARD_PAD   18
#define TALL_H     220  // cards at least this tall get the big bulb
// A request's life (ui_req_t): pending until confirmed, "No response" after 5 s (shown for
// 6 s), "Sent" for 2.5 s when nothing can confirm it.
static const ui_req_rule_t RULES[UI_REQ_STATES] = {
    [UI_REQ_PENDING] = {5000, UI_REQ_FAILED},
    [UI_REQ_FAILED] = {6000, UI_REQ_NONE},
    [UI_REQ_SENT] = {2500, UI_REQ_NONE},
};
enum { V_TOGGLE, V_BRI, V_RUN, V_SET, V_RGB, V_CT, V_SCENE };  // V_SET: "on" / "off" (req_t.on)

typedef struct {
    char id[24];
    ui_req_t rq;
    int verb;    // V_*
    int on;      // asked-for state: 0 / 1, or -1 when it can't be told (any answer will do)
    int32_t arg; // V_BRI: level; V_RGB: 0xRRGGBB; V_CT: kelvin; V_SCENE: index in the light's scenes
    char sent[UI_ACT_ID_LEN];  // the action as sent, to match its action_result
    char label[24];            // V_SCENE: the scene's name ("Sunrise · Sent")
    bool refused;              // failed because the companion said so (action_result), not a timeout
    char reason[UI_ACT_ERROR_LEN];
} req_t;

typedef struct {
    lv_obj_t *card, *halo2, *halo, *disc, *icon, *name, *sub;
    lv_obj_t *slider, *power, *power_text;
    lv_obj_t *mark, *hint;  // not responding: a dot on the bulb; searching / not responding: what to do
    lv_obj_t *set[2];       // state unknown: [0] Off, [1] On
    lv_obj_t *look, *look_dot, *look_icon;  // the colour button: the colour shown, or a sparkle
    int light;  // index in g_ui.lights
    int icon_size, cw;  // cw: content width
    int ctrl_w;         // the bar's / power button's width (less with the colour button beside it)
    bool tall;
    int8_t was_lit;  // lit at the last paint (-1: not painted yet), to warm up only on a change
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

// ---- colours a light can be asked for -------------------------------------------------------
// Data sent to the lamp, not theme colours: eight saturated colours and three whites.
static const uint32_t PRESETS[] = {
    0xFF2A1F,  // red
    0xFF7A00,  // orange
    0xFFC800,  // yellow
    0x2EDB4B,  // green
    0x00C8E0,  // cyan
    0x2457FF,  // blue
    0x8C3CFF,  // purple
    0xFF4FA8,  // pink
};
#define N_PRESETS ((int)(sizeof(PRESETS) / sizeof(PRESETS[0])))
static const struct {
    const char *name;
    int kelvin;
} WHITES[] = {{"Warm", 2700}, {"Neutral", 4000}, {"Cool", 6500}};
#define N_WHITES ((int)(sizeof(WHITES) / sizeof(WHITES[0])))
#define RGB_TOL 8    // per channel: Govee may round the colour it was asked for
#define CT_TOL  100  // kelvin

static bool rgb_near(int32_t a, int32_t b)
{
    for (int s = 0; s < 24; s += 8) {
        if (abs((int)((a >> s) & 0xFF) - (int)((b >> s) & 0xFF)) > RGB_TOL) return false;
    }
    return true;
}

// Roughly what a white of `k` kelvin looks like (points on the blackbody curve, lines between).
static uint32_t kelvin_rgb(int k)
{
    static const struct {
        int k;
        uint32_t rgb;
    } PTS[] = {{2000, 0xFF8A12}, {2700, 0xFFA757}, {3500, 0xFFC18D}, {4000, 0xFFCEA6},
               {5000, 0xFFE4CE}, {6500, 0xFFF9FD}, {9000, 0xD6E1FF}};
    int n = (int)(sizeof(PTS) / sizeof(PTS[0]));
    if (k <= PTS[0].k) return PTS[0].rgb;
    for (int j = 1; j < n; j++) {
        if (k > PTS[j].k) continue;
        return ui_mix(PTS[j].rgb, PTS[j - 1].rgb, (k - PTS[j - 1].k) * 100 / (PTS[j].k - PTS[j - 1].k));
    }
    return PTS[n - 1].rgb;
}

// The colour a light shows (its colour, or the tint of its white); -1 when unknown.
static int32_t shown_rgb(const ui_light_t *l)
{
    if (l->color >= 0) return l->color & 0xFFFFFF;
    if (l->kelvin > 0) return (int32_t)kelvin_rgb(l->kelvin);
    return -1;
}

// Has colours or scenes to offer, and can be asked now.
static bool look_ok(const ui_light_t *l)
{
    return g_ui.online && !l->scene && l->link == UI_LINK_OK && (l->can_color || l->n_scenes > 0);
}

// ---- requests -------------------------------------------------------------------------------
static void light_send(req_t *r, const ui_light_t *l, const char *what)
{
    snprintf(r->sent, sizeof(r->sent), "%s:%s", l->id, what);
    hub_server_send_action("light", r->sent);
}

static uint8_t pending_mask(void)
{
    uint8_t m = 0;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        if (s_req[i].rq.state == UI_REQ_PENDING) m |= 1u << i;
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

static void timer_cb(lv_timer_t *t);

// Requests are timed whether or not the page is built (a Home tile can start one), so the
// timer belongs to the model: made on first need, paused while idle, never deleted.
static void timer_wake(void)
{
    if (!s_timer) s_timer = lv_timer_create(timer_cb, 250, NULL);
    lv_timer_resume(s_timer);
}

// Repaints light i's card or scene button. Nothing while the page isn't built (the pools are empty).
static void show_light(int i)
{
    for (int k = 0; k < s_cards_built; k++) {
        if (s_card[k].light == i) card_show(&s_card[k]);
    }
    for (int k = 0; k < s_scenes_built; k++) {
        if (s_scene[k].light == i) scene_show(&s_scene[k]);
    }
}

static void request(int i, int verb, int on, int32_t arg)
{
    const ui_light_t *l = &g_ui.lights[i];
    req_t *r = &s_req[i];
    snprintf(r->id, sizeof(r->id), "%s", l->id);
    r->verb = verb;
    r->on = on;
    r->arg = arg;
    r->refused = false;
    r->label[0] = r->reason[0] = 0;
    char what[16];
    int state = UI_REQ_PENDING;
    switch (verb) {
    case V_RUN:
        snprintf(what, sizeof(what), "%s", "run");
        state = UI_REQ_SENT;  // a scene reports nothing back: say it was sent, never "done"
        break;
    case V_SET: snprintf(what, sizeof(what), "%s", on ? "on" : "off"); break;
    case V_BRI: snprintf(what, sizeof(what), "bri:%d", (int)arg); break;
    case V_RGB: snprintf(what, sizeof(what), "rgb:%06X", (unsigned)(arg & 0xFFFFFF)); break;
    case V_CT: snprintf(what, sizeof(what), "ct:%d", (int)arg); break;
    case V_SCENE:  // the light's own scene: no more confirmable than an Apple one
        snprintf(what, sizeof(what), "scene:%s", l->scenes[arg].id);
        snprintf(r->label, sizeof(r->label), "%s", l->scenes[arg].name);
        state = UI_REQ_SENT;
        break;
    default: snprintf(what, sizeof(what), "%s", "toggle"); break;
    }
    light_send(r, l, what);
    ui_req_set(&r->rq, state, lv_tick_get());
    timer_wake();
    show_light(i);
    publish_pending();
}

// Does the light now look the way the request asked?
static bool satisfied(const req_t *r, const ui_light_t *l)
{
    // Searching for it / not responding: only the light's own report can settle this,
    // so a request to it ends as "No response", never "Sent".
    if (l->link != UI_LINK_OK) return false;
    // A light that can't report (an Apple switch): any answer from the companion settles it, as "Sent".
    if (r->verb == V_TOGGLE || r->verb == V_SET) return r->on < 0 || l->on < 0 || l->on == r->on;
    if (r->verb == V_BRI) return l->on != 0 && (l->brightness < 0 || abs(l->brightness - (int)r->arg) <= 2);
    if (r->verb == V_RGB) return l->on != 0 && l->color >= 0 && rgb_near(l->color, r->arg);
    if (r->verb == V_CT) return l->on != 0 && l->kelvin > 0 && abs(l->kelvin - (int)r->arg) <= CT_TOL;
    return true;
}

// The companion's answer to a colour, white or scene: only a refusal changes anything (a colour
// still waits for the light to show it; a scene stays "Sent").
static void on_result(void)
{
    const ui_action_result_t *res = &g_ui.result;
    if (res->kind != UI_ACT_LIGHT || res->ok) return;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        req_t *r = &s_req[i];
        if (!ui_req_busy(&r->rq) || r->rq.state == UI_REQ_FAILED) continue;
        if ((r->verb != V_RGB && r->verb != V_CT && r->verb != V_SCENE) || strcmp(r->sent, res->id) != 0) continue;
        ui_req_set(&r->rq, UI_REQ_FAILED, lv_tick_get());
        r->refused = true;
        snprintf(r->reason, sizeof(r->reason), "%s", res->error);
        timer_wake();
        if (i < g_ui.n_lights) show_light(i);
    }
    publish_pending();
}

// A `lights` message came (or Home changed something): settle what it answers.
static void reconcile(void)
{
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        req_t *r = &s_req[i];
        if (!ui_req_busy(&r->rq)) continue;
        if (i >= g_ui.n_lights || strcmp(r->id, g_ui.lights[i].id) != 0) {
            r->rq.state = UI_REQ_NONE;  // the list changed under us
            continue;
        }
        if (r->rq.state != UI_REQ_PENDING) continue;
        const ui_light_t *l = &g_ui.lights[i];
        // Confirmed. A light that can't report its state only gets "Sent".
        if (satisfied(r, l)) ui_req_set(&r->rq, l->on < 0 ? UI_REQ_SENT : UI_REQ_NONE, lv_tick_get());
    }
    // Home's lights tile toggled one: follow it here too, with the same timeout.
    for (int i = 0; i < g_ui.n_lights; i++) {
        if (!((g_ui.lights_pending >> i) & 1) || s_req[i].rq.state == UI_REQ_PENDING) continue;
        req_t *r = &s_req[i];
        snprintf(r->id, sizeof(r->id), "%s", g_ui.lights[i].id);
        ui_req_set(&r->rq, UI_REQ_PENDING, lv_tick_get());
        r->verb = V_TOGGLE;
        r->on = (g_ui.lights_want >> i) & 1;  // the state Home's tap asked for
        r->refused = false;
        timer_wake();
    }
}

static void timer_cb(lv_timer_t *t)
{
    uint32_t now = lv_tick_get();
    bool busy = false;
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        req_t *r = &s_req[i];
        if (ui_req_step(&r->rq, RULES, now) && i < g_ui.n_lights) show_light(i);
        busy |= ui_req_busy(&r->rq);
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

// A light the companion is looking for or can't reach: no request (it could only
// fail), just say why. Returns true when it said so. Home's tile uses it too.
bool ui_lights_explain(const ui_light_t *l)
{
    if (l->on >= 0 || l->link == UI_LINK_OK) return false;
    char msg[96];
    if (l->link == UI_LINK_SEARCHING) snprintf(msg, sizeof(msg), "Still looking for %s", l->name);
    else snprintf(msg, sizeof(msg), "%s isn't responding", l->name);
    ui_toast(msg, l->link == UI_LINK_SEARCHING ? TK.stale : TK.warn);
    return true;
}

static void toggle_cb(lv_event_t *e)
{
    int i = ((card_t *)lv_event_get_user_data(e))->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights) return;
    const ui_light_t *l = &g_ui.lights[i];
    if (ui_lights_explain(l)) return;
    if (l->on < 0 && l->can_on_off) return;  // On / Off buttons instead: a tap on the card would be a guess
    if (s_req[i].rq.state == UI_REQ_PENDING && s_req[i].verb == V_TOGGLE) return;  // a double tap is one request
    request(i, V_TOGGLE, l->on < 0 ? -1 : !l->on, 0);
}

// The level inside the fill once it is wide enough, else just after its end.
static void slider_text_set(card_t *c, int v, bool lit)
{
    lpal_t p = lpal(lit);
    ui_fill_slider_text(c->slider, v, c->ctrl_w, p.fill_fg, p.text2);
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

// The On / Off buttons (user data: the card; the button's own flag says which).
static void set_cb(lv_event_t *e)
{
    card_t *c = lv_event_get_user_data(e);
    int i = c->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights) return;
    int on = lv_event_get_current_target(e) == c->set[1];
    if (s_req[i].rq.state == UI_REQ_PENDING && s_req[i].verb == V_SET && s_req[i].on == on) return;  // double tap
    request(i, V_SET, on, 0);
}

static void scene_cb(lv_event_t *e)
{
    int i = ((scene_t *)lv_event_get_user_data(e))->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights) return;
    request(i, V_RUN, -1, 0);
}

// ---- colour sheet ---------------------------------------------------------------------------
// One light's colours, whites and scenes over the page. Built on open and deleted on close,
// like ui_dialog. A pick sends it and closes the sheet; the card says what became of it.
#define SHEET_W    720
#define PICK_WHITE 8   // pick_cb's user data: 0-7 a colour, 8-10 a white, PICK_SCENE + n scene n
#define PICK_SCENE 16
static lv_obj_t *s_sheet;  // the open sheet's root, or NULL
static lv_obj_t *s_swatch[N_PRESETS], *s_tick[N_PRESETS];
static lv_obj_t *s_white[N_WHITES], *s_white_name[N_WHITES], *s_white_k[N_WHITES];
static int s_sheet_light = -1, s_sheet_scenes;
static bool s_sheet_color;
static char s_sheet_id[24];  // the light's id: the list may change under the sheet

static void sheet_gone(lv_event_t *e)
{
    if (lv_event_get_target(e) != s_sheet) return;
    s_sheet = NULL;
    s_sheet_light = -1;
}

static void sheet_close(void)
{
    if (!s_sheet) return;
    ui_sheet_close(s_sheet);
    s_sheet = NULL;
    s_sheet_light = -1;
}

// Marks the colour or white the light shows.
static void sheet_paint(void)
{
    if (!s_sheet || s_sheet_light < 0 || s_sheet_light >= g_ui.n_lights) return;
    const ui_light_t *l = &g_ui.lights[s_sheet_light];
    for (int k = 0; k < N_PRESETS; k++) {
        if (!s_swatch[k]) continue;
        bool sel = l->color >= 0 && rgb_near(l->color, (int32_t)PRESETS[k]);
        lv_obj_set_style_outline_width(s_swatch[k], sel ? 3 : 0, 0);
        ui_show(s_tick[k], sel);
    }
    for (int k = 0; k < N_WHITES; k++) {
        if (!s_white[k]) continue;
        bool sel = l->color < 0 && l->kelvin > 0 && abs(l->kelvin - WHITES[k].kelvin) <= CT_TOL;
        ui_press_style(s_white[k], sel ? TK.accent : TK.surface2, sel ? TK.accent_press : TK.press);
        ui_text_color(s_white_name[k], sel ? TK.on_accent : TK.text);
        ui_text_color(s_white_k[k], sel ? TK.on_accent : TK.text2);
    }
}

// Closes the sheet when its light went away, can't be asked any more, or changed what it offers.
static void sheet_check(void)
{
    if (!s_sheet) return;
    int i = s_sheet_light;
    const ui_light_t *l = i >= 0 && i < g_ui.n_lights ? &g_ui.lights[i] : NULL;
    if (!l || strcmp(l->id, s_sheet_id) != 0 || !look_ok(l) || l->can_color != s_sheet_color ||
        l->n_scenes != s_sheet_scenes)
        sheet_close();
    else sheet_paint();
}

static void pick_cb(lv_event_t *e)
{
    int k = (int)(intptr_t)lv_event_get_user_data(e);
    int i = s_sheet_light;
    sheet_close();
    if (i < 0 || i >= g_ui.n_lights) return;
    const ui_light_t *l = &g_ui.lights[i];
    if (strcmp(l->id, s_sheet_id) != 0 || !look_ok(l)) return;
    if (k < PICK_WHITE) {
        if (l->can_color) request(i, V_RGB, -1, (int32_t)PRESETS[k]);
    } else if (k < PICK_SCENE) {
        if (l->can_color) request(i, V_CT, -1, WHITES[k - PICK_WHITE].kelvin);
    } else if (k - PICK_SCENE < l->n_scenes) {
        request(i, V_SCENE, -1, k - PICK_SCENE);
    }
}

static void sheet_open(int i)
{
    sheet_close();
    const ui_light_t *l = &g_ui.lights[i];
    memset(s_swatch, 0, sizeof(s_swatch));
    memset(s_white, 0, sizeof(s_white));
    lv_obj_t *body;
    s_sheet = ui_sheet(l->name, SHEET_W, &body);
    lv_obj_add_event_cb(s_sheet, sheet_gone, LV_EVENT_DELETE, NULL);
    s_sheet_light = i;
    s_sheet_color = l->can_color;
    s_sheet_scenes = l->n_scenes;
    snprintf(s_sheet_id, sizeof(s_sheet_id), "%s", l->id);
    if (l->can_color) {
        lv_obj_t *row = ui_hbox(body, 0);
        lv_obj_set_width(row, LV_PCT(100));
        lv_obj_set_style_pad_ver(row, 6, 0);  // room for the ring around the chosen one
        lv_obj_set_flex_align(row, LV_FLEX_ALIGN_SPACE_BETWEEN, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        for (int k = 0; k < N_PRESETS; k++) {
            lv_obj_t *b = ui_box(row);
            lv_obj_set_size(b, UI_TAP_L, UI_TAP_L);
            lv_obj_set_style_radius(b, UI_R_FULL, 0);
            lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
            lv_obj_add_event_cb(b, pick_cb, LV_EVENT_CLICKED, (void *)(intptr_t)k);
            ui_press_style(b, PRESETS[k], ui_mix(PRESETS[k], TK.surface, 70));
            lv_obj_set_style_outline_color(b, UI_HEX(TK.text), 0);
            lv_obj_set_style_outline_pad(b, 3, 0);
            s_tick[k] = ui_label(b, FT.icon, ui_ink_on(PRESETS[k]), LV_SYMBOL_OK);
            lv_obj_center(s_tick[k]);
            s_swatch[k] = b;
        }
        lv_obj_t *whites = ui_hbox(body, UI_SP_M);
        lv_obj_set_width(whites, LV_PCT(100));
        for (int k = 0; k < N_WHITES; k++) {
            lv_obj_t *b = ui_hbox(whites, UI_SP_S);
            lv_obj_set_height(b, UI_TAP_L);
            lv_obj_set_flex_grow(b, 1);
            lv_obj_set_flex_align(b, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
            lv_obj_set_style_radius(b, UI_R_FULL, 0);
            lv_obj_set_style_pad_hor(b, UI_SP_L, 0);
            lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
            lv_obj_add_event_cb(b, pick_cb, LV_EVENT_CLICKED, (void *)(intptr_t)(PICK_WHITE + k));
            lv_obj_t *dot = ui_dot(b, UI_ICON_M, kelvin_rgb(WHITES[k].kelvin));
            lv_obj_set_style_border_width(dot, 1, 0);
            lv_obj_set_style_border_color(dot, UI_HEX(TK.text3), 0);
            s_white_name[k] = ui_label(b, FT.heading, TK.text, WHITES[k].name);
            char kt[16];
            snprintf(kt, sizeof(kt), "%d K", WHITES[k].kelvin);
            s_white_k[k] = ui_label(b, FT.label, TK.text2, kt);
            s_white[k] = b;
        }
    }
    int n = l->n_scenes < UI_LIGHT_SCENES ? l->n_scenes : UI_LIGHT_SCENES;
    if (n > 0) {
        lv_obj_t *wrap = ui_scroller(body);
        lv_obj_set_size(wrap, LV_PCT(100), LV_SIZE_CONTENT);
        lv_obj_set_flex_flow(wrap, LV_FLEX_FLOW_ROW_WRAP);
        lv_obj_set_style_pad_row(wrap, UI_SP_M, 0);
        lv_obj_set_style_pad_column(wrap, UI_SP_M, 0);
        // Two long names to a row, three when the colours leave room for only three rows; a
        // longer name ends in "..." (22: ui_button's side padding).
        int per_row = l->can_color && n > 6 ? 3 : 2;
        int max_w = (SHEET_W - 2 * UI_SP_XL - (per_row - 1) * UI_SP_M) / per_row - 2 * 22;
        for (int k = 0; k < n; k++) {
            const char *name = l->scenes[k].name;
            lv_obj_t *b = ui_button(wrap, name, UI_BTN_SECONDARY, pick_cb, (void *)(intptr_t)(PICK_SCENE + k));
            if ((int)lv_text_get_width(name, strlen(name), FT.heading, 0) > max_w) {
                ui_one_line(ui_btn_label(b), max_w);
            }
        }
        // Taller than the screen (eight long names under the colours): the scenes scroll.
        lv_obj_update_layout(s_sheet);
        int over = (int)lv_obj_get_height(body) - (UI_SCREEN_H - 2 * UI_MARGIN);
        if (over > 0) lv_obj_set_height(wrap, lv_obj_get_height(wrap) - over);
    }
    sheet_paint();
}

static void look_cb(lv_event_t *e)
{
    card_t *c = lv_event_get_user_data(e);
    int i = c->light;
    if (was_swipe() || i < 0 || i >= g_ui.n_lights || !look_ok(&g_ui.lights[i])) return;
    sheet_open(i);
}

// Light i's colour sheet, as if its colour button were tapped (the simulator's `colors:N`).
void ui_lights_colors(int i)
{
    if (s_body && i >= 0 && i < g_ui.n_lights && look_ok(&g_ui.lights[i])) sheet_open(i);
}

static void all_off_cb(lv_event_t *e)
{
    (void)e;
    for (int i = 0; i < g_ui.n_lights; i++) {
        const ui_light_t *l = &g_ui.lights[i];
        if (l->scene || s_req[i].rq.state == UI_REQ_PENDING) continue;
        // "off" where the companion takes it: never flips a light that turned off meanwhile,
        // and reaches switches whose state isn't known.
        if (l->can_on_off && (l->on == 1 || (l->on < 0 && l->link == UI_LINK_OK))) request(i, V_SET, 0, 0);
        else if (l->on == 1) request(i, V_TOGGLE, 0, 0);
    }
}

// ---- building blocks ------------------------------------------------------------------------
// A brightness bar (ui_fill_slider): a CTRL_H tall track that fills with the light's colour.
static lv_obj_t *fill_slider(lv_obj_t *parent, card_t *c)
{
    lv_obj_t *s = ui_fill_slider(parent, CTRL_H);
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
    c->was_lit = -1;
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
    for (int k = 0; k < 2; k++) {
        c->set[k] = ui_box(c->card);
        lv_obj_set_height(c->set[k], CTRL_H);
        lv_obj_set_style_radius(c->set[k], UI_R_CHIP, 0);
        lv_obj_add_flag(c->set[k], LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(c->set[k], set_cb, LV_EVENT_CLICKED, c);
        lv_obj_center(ui_label(c->set[k], FT.heading, TK.text, k ? "On" : "Off"));
        ui_show(c->set[k], false);
    }
    // The colour button, beside the bar: its own target, so it never toggles the card.
    c->look = ui_box(c->card);
    lv_obj_set_size(c->look, CTRL_H, CTRL_H);
    lv_obj_set_style_radius(c->look, UI_R_FULL, 0);
    lv_obj_add_flag(c->look, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(c->look, look_cb, LV_EVENT_CLICKED, c);
    c->look_dot = ui_dot(c->look, 28, TK.surface);
    lv_obj_set_style_border_width(c->look_dot, 2, 0);
    lv_obj_center(c->look_dot);
    c->look_icon = ui_icon(c->look, UI_GLYPH_SPARKLE, UI_ICON_M, TK.text);
    lv_obj_center(c->look_icon);
    ui_show(c->look, false);
    c->hint = ui_label(c->card, FT.caption, TK.text2, "");
    lv_label_set_long_mode(c->hint, LV_LABEL_LONG_WRAP);
    c->mark = ui_dot(c->card, 16, TK.warn);
    lv_obj_set_style_border_width(c->mark, 3, 0);
    ui_show(c->hint, false);
    ui_show(c->mark, false);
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
    c->ctrl_w = cw;  // card_show makes room for the colour button
    lv_obj_set_size(c->slider, cw, CTRL_H);
    lv_obj_set_pos(c->slider, 0, ch - CTRL_H);
    lv_obj_set_size(c->power, cw, CTRL_H);
    lv_obj_set_pos(c->power, 0, ch - CTRL_H);
    lv_obj_set_pos(c->look, cw - CTRL_H, ch - CTRL_H);
    int half = (cw - UI_SP_S) / 2;  // Off on the left, On on the right
    for (int k = 0; k < 2; k++) {
        lv_obj_set_size(c->set[k], half, CTRL_H);
        lv_obj_set_pos(c->set[k], k ? cw - half : 0, ch - CTRL_H);
    }
    // In the control's place, growing upwards when it needs more lines than the control is tall.
    lv_obj_set_width(c->hint, cw);
    lv_obj_align(c->hint, LV_ALIGN_BOTTOM_LEFT, 0, 0);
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
        // On the bulb's rim, at about 1:30 (d/2 · 0.7 from the centre).
        lv_obj_set_size(c->mark, 22, 22);
        lv_obj_set_pos(c->mark, cx + d * 35 / 100 - 11, cy - d * 35 / 100 - 11);
    } else {
        lv_obj_set_size(c->disc, 48, 48);
        lv_obj_set_pos(c->disc, 0, 0);
        lv_obj_set_style_text_font(c->name, FT.heading, 0);
        ui_one_line(c->name, cw - 62);
        lv_obj_set_pos(c->name, 62, 0);
        ui_one_line(c->sub, cw - 62);
        lv_obj_set_pos(c->sub, 62, 26);
        card_icon(c, 26);
        lv_obj_set_size(c->mark, 16, 16);
        lv_obj_set_pos(c->mark, 34, -2);
    }
}

// Lays out `nl` light cards over the body (above the scene row when there is one).
static void layout(int nl, int ns)
{
    if (nl == s_layout_lights && ns == s_layout_scenes) return;
    s_layout_lights = nl;
    s_layout_scenes = ns;
    int area_h = nl > 0 && ns > 0 ? UI_BODY_H - SCENE_H - UI_GAP : UI_BODY_H;
    for (int k = 0; k < nl; k++) {
        ui_cell_t c = ui_grid_cell(nl, k, UI_BODY_W, area_h, UI_GAP);  // 4: 2 + 2, 5: 3 + 2, 6: 3 + 3
        card_place(card_get(k), c.x, c.y, c.w, c.h);
    }
    // Scenes: one row of pills; with no lights at all they become big buttons.
    if (ns > 0) {
        int sh = nl > 0 ? SCENE_H : (ns <= 3 ? 120 : 96);
        // Under lights: all in one row. Alone: the balanced grid, centred.
        int rows = nl > 0 ? 1 : ui_grid_rows(ns), total_h = rows * sh + (rows - 1) * UI_GAP;
        int y0 = nl > 0 ? UI_BODY_H - SCENE_H : (UI_BODY_H - total_h) / 2;
        for (int k = 0; k < ns; k++) {
            scene_t *s = scene_get(k);
            ui_cell_t c = ui_grid_cell(ns, k, UI_BODY_W, total_h, UI_GAP);
            if (nl > 0) {
                c.w = (UI_BODY_W - (ns - 1) * UI_GAP) / ns;
                c.x = k * (c.w + UI_GAP);
                c.y = 0;
            }
            int w = c.w;
            lv_obj_set_pos(s->btn, c.x, y0 + c.y);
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
    bool lit = l->on == 1, unknown = l->on < 0, pending = r->rq.state == UI_REQ_PENDING;
    bool dimmable = l->brightness >= 0;
    bool away = unknown && l->link != UI_LINK_OK;  // searching for it, or it isn't responding

    lpal_t p = lpal(lit);
    ui_press_style(c->card, p.bg, p.press);
    ui_text_color(c->name, p.text);
    // Lit, with a known colour: the bulb takes it (a near-white one on a light card gets a rim).
    int32_t tint = lit && l->link == UI_LINK_OK ? shown_rgb(l) : -1;
    bool faint = tint >= 0 && ui_luma((uint32_t)tint) > 200 && abs(ui_luma((uint32_t)tint) - ui_luma(p.bg)) < 48;
    // An unverifiable light's bulb is an outline: we can't know if it is lit.
    ui_bg(c->disc, unknown ? p.bg : tint >= 0 ? (uint32_t)tint : p.disc);
    ui_icon_color(c->icon, unknown ? TK.text3 : tint >= 0 ? ui_ink_on((uint32_t)tint) : p.disc_fg);
    lv_obj_set_style_border_width(c->disc, unknown || faint ? 2 : 0, 0);
    lv_obj_set_style_border_color(c->disc, UI_HEX(TK.text3), 0);
    ui_show(c->halo, c->tall && lit);
    ui_show(c->halo2, c->tall && lit);
    ui_bg(c->halo, tint >= 0 ? ui_mix((uint32_t)tint, p.bg, TK.fill_tiles ? 40 : 26) : p.halo);
    ui_bg(c->halo2, tint >= 0 ? ui_mix((uint32_t)tint, p.bg, TK.fill_tiles ? 18 : 11) : p.halo2);
    // Switched on while you watch: the glow fades in, the outer ring a little after the inner.
    if (c->tall && lit && c->was_lit == 0 && ANIM) {
        lv_obj_t *rings[2] = {c->halo, c->halo2};
        for (int k = 0; k < 2; k++) {
            lv_anim_t a;
            lv_anim_init(&a);
            lv_anim_set_var(&a, rings[k]);
            lv_anim_set_exec_cb(&a, ui_anim_bg_opa_cb);
            lv_anim_set_values(&a, LV_OPA_TRANSP, LV_OPA_COVER);
            lv_anim_set_delay(&a, k * 120);
            lv_anim_set_duration(&a, UI_DUR_SLOW);
            lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
            lv_obj_set_style_bg_opa(rings[k], LV_OPA_TRANSP, 0);
            lv_anim_start(&a);
        }
    } else if (!lit || !lv_anim_get(c->halo2, ui_anim_bg_opa_cb)) {
        // Not warming up (any more): the rings at full strength, ready for next time.
        lv_anim_delete(c->halo, ui_anim_bg_opa_cb);
        lv_anim_delete(c->halo2, ui_anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(c->halo, LV_OPA_COVER, 0);
        lv_obj_set_style_bg_opa(c->halo2, LV_OPA_COVER, 0);
    }
    c->was_lit = lit;
    // Waiting for the companion: the bulb breathes.
    ui_pending(c->disc, pending);

    if (strcmp(lv_label_get_text(c->name), l->name) != 0) lv_label_set_text(c->name, l->name);

    char sub[64];
    uint32_t sub_c = p.text2;
    if (pending) {
        if (r->verb == V_BRI) snprintf(sub, sizeof(sub), "Setting %d %%…", (int)r->arg);
        else if (r->verb == V_RGB) snprintf(sub, sizeof(sub), "%s", "Setting colour…");
        else if (r->verb == V_CT) snprintf(sub, sizeof(sub), "%s", "Setting white…");
        else snprintf(sub, sizeof(sub), "%s", r->on == 1 ? "Turning on…"
                                              : r->on == 0 ? "Turning off…"
                                                           : "Sending…");
        sub_c = lit && TK.fill_tiles ? p.text : TK.accent;
    } else if (r->rq.state == UI_REQ_FAILED) {
        // No confirmation in time, or the companion said the light didn't take it.
        if (!r->refused) snprintf(sub, sizeof(sub), "%s", "No response");
        else if (r->reason[0]) snprintf(sub, sizeof(sub), "%s · %s", "Failed", ui_reason_text(r->reason));
        else snprintf(sub, sizeof(sub), "%s", "Failed");
        sub_c = lit && TK.fill_tiles ? p.text : TK.hot;
    } else if (r->rq.state == UI_REQ_SENT) {
        if (r->verb == V_SCENE) snprintf(sub, sizeof(sub), "%s · %s", r->label, "Sent");
        else snprintf(sub, sizeof(sub), "%s", "Sent");
    } else if (unknown && l->link == UI_LINK_SEARCHING) {
        snprintf(sub, sizeof(sub), "%s", "Searching…");
        sub_c = TK.stale;
    } else if (unknown && l->link == UI_LINK_UNREACHABLE) {
        snprintf(sub, sizeof(sub), "%s", "Not responding");
        sub_c = TK.stale;
    } else if (unknown) {
        snprintf(sub, sizeof(sub), "%s", "Unverifiable");
        sub_c = TK.text3;
    } else if (lit && dimmable) {
        snprintf(sub, sizeof(sub), "%s · %d %%", "On", l->brightness);
        sub_c = p.hi;
    } else {
        snprintf(sub, sizeof(sub), "%s", lit ? "On" : "Off");
        if (lit) sub_c = p.hi;
    }
    lv_label_set_text(c->sub, sub);
    ui_text_color(c->sub, sub_c);

    ui_show(c->mark, unknown && l->link == UI_LINK_UNREACHABLE);
    lv_obj_set_style_border_color(c->mark, UI_HEX(p.bg), 0);  // a ring of card around the dot
    ui_show(c->hint, away);
    if (away) {
        // A Bluetooth light (through the computer) has no LAN Control to check.
        const char *hint = l->link == UI_LINK_SEARCHING
                               ? (l->bluetooth ? "Looking for it over Bluetooth." : "Looking for it on your network.")
                           : l->bluetooth ? "Check it's on, near the computer, and not in use by the Govee app."
                                          : "Check it's plugged in and LAN Control is on in the Govee app.";
        if (strcmp(lv_label_get_text(c->hint), hint) != 0) lv_label_set_text(c->hint, hint);
    }
    bool two = unknown && !away && l->can_on_off;  // On / Off rather than a guess
    ui_show(c->slider, dimmable && !away && !two);
    ui_show(c->power, !dimmable && !away && !two);
    // The colour button takes the end of the bar's row.
    bool look = !two && look_ok(l);
    ui_show(c->look, look);
    int ctrl_w = look ? c->cw - CTRL_H - UI_SP_S : c->cw;
    if (ctrl_w != c->ctrl_w) {
        c->ctrl_w = ctrl_w;
        lv_obj_set_width(c->slider, ctrl_w);
        lv_obj_set_width(c->power, ctrl_w);
    }
    if (look) {
        int32_t rgb = shown_rgb(l);
        ui_press_style(c->look, p.btn, p.btn_press);
        ui_show(c->look_dot, rgb >= 0);
        ui_show(c->look_icon, rgb < 0);
        if (rgb >= 0) {
            ui_bg(c->look_dot, (uint32_t)rgb);
            lv_obj_set_style_border_color(c->look_dot, UI_HEX(ui_mix(p.btn_fg, p.btn, 30)), 0);
        } else {
            ui_icon_color(c->look_icon, p.btn_fg);
        }
        ui_pending(c->look_dot, pending && (r->verb == V_RGB || r->verb == V_CT));
    }
    for (int k = 0; k < 2; k++) {
        ui_show(c->set[k], two);
        if (!two) continue;
        // The one just asked for stands out while its request is out.
        bool asked = (pending || r->rq.state == UI_REQ_SENT) && r->verb == V_SET && r->on == k;
        ui_press_style(c->set[k], asked ? TK.accent : p.btn, asked ? TK.accent_press : p.btn_press);
        ui_text_color(lv_obj_get_child(c->set[k], 0), asked ? TK.on_accent : p.btn_fg);
    }
    if (dimmable) {
        // Off: the bar keeps the level the light will come back at, in grey.
        bool fill_lit = lit || (pending && r->verb == V_BRI);
        lpal_t f = lpal(fill_lit);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(f.fill), LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(f.grip), LV_PART_KNOB);
        lv_obj_set_style_bg_color(c->slider, UI_HEX(p.track), LV_PART_MAIN);
        // Leave the bar alone under a finger; while a level is pending, show the asked level.
        if (!lv_obj_has_state(c->slider, LV_STATE_PRESSED)) {
            int v = pending && r->verb == V_BRI ? (int)r->arg : l->brightness;
            if (v < 1) v = 1;
            lv_slider_set_value(c->slider, v, LV_ANIM_OFF);
            slider_text_set(c, v, fill_lit);
        }
    } else {
        ui_press_style(c->power, p.btn, p.btn_press);
        lv_obj_t *row = lv_obj_get_child(c->power, 0);
        ui_text_color(lv_obj_get_child(row, 0), p.btn_fg);
        ui_text_color(c->power_text, p.btn_fg);
        lv_label_set_text(c->power_text, lit       ? "Turn off"
                                         : unknown ? "Switch"
                                                   : "Turn on");
    }
}

static void scene_show(scene_t *s)
{
    int i = s->light;
    if (i < 0 || i >= g_ui.n_lights) return;
    bool sent = s_req[i].rq.state == UI_REQ_SENT;
    uint32_t bg = TK.fill_tiles ? ui_mix(TK.accent, TK.surface, 22) : TK.surface;
    ui_press_style(s->btn, sent ? ui_mix(TK.ok, TK.surface, 18) : bg, ui_mix(TK.accent, TK.surface, 40));
    ui_icon_color(s->icon, sent ? TK.ok : TK.accent);
    // A scene reports nothing back, so the most it can say is "Sent".
    if (sent) {
        char buf[64];
        snprintf(buf, sizeof(buf), "%s  " LV_SYMBOL_OK, "Sent");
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
    int nl = 0, ns = 0, on = 0, known = 0, lost = 0;  // known: not being looked for or out of reach
    for (int i = 0; i < g_ui.n_lights; i++) {
        const ui_light_t *l = &g_ui.lights[i];
        if (l->scene) {
            ns++;
            continue;
        }
        nl++;
        on += l->on == 1;
        bool away = l->on < 0 && l->link != UI_LINK_OK;
        known += !away;
        lost += away && l->link == UI_LINK_UNREACHABLE;
    }
    bool none = g_ui.n_lights == 0;
    ui_show(s_empty, none && g_ui.online);
    ui_show(s_offline, none && !g_ui.online);
    layout(nl, ns);
    int kl = 0, ks = 0;
    for (int i = 0; i < g_ui.n_lights; i++) {
        if (g_ui.lights[i].scene) s_scene[ks++].light = i;
        else {
            if (s_card[kl].light != i) s_card[kl].was_lit = -1;  // another light now: no warm-up from its state
            s_card[kl++].light = i;
        }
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
    // Header: how many are on (of those that can say), how many aren't responding, and a
    // way to switch them all off.
    char head[64] = "", tail[40] = "";
    if (known > 0) {
        snprintf(head, sizeof(head), "%d of %d on", on, known);
    }
    if (lost > 0) {
        snprintf(tail, sizeof(tail), "%d not responding", lost);
    }
    lv_label_set_text_fmt(s_summary, "%s%s%s", head, head[0] && tail[0] ? " · " : "", tail);
    ui_show(s_all_off, on > 0);
    sheet_check();
}

// ---- page -----------------------------------------------------------------------------------
static void build(lv_obj_t *body)
{
    s_body = body;
    s_cards_built = s_scenes_built = 0;
    s_layout_lights = s_layout_scenes = -1;
    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_LIGHTS);
    s_summary = ui_label(actions, FT.label, TK.text2, "");
    s_all_off = ui_button(actions, "All off", UI_BTN_SECONDARY, all_off_cb, NULL);
    lv_obj_set_style_text_font(ui_btn_label(s_all_off), FT.label, 0);
    lv_obj_set_style_bg_color(s_all_off, UI_HEX(TK.surface), 0);

    s_empty = ui_empty(body, LV_SYMBOL_POWER, "No lights yet",
                       // The command on a line of its own: LVGL may break a line at any hyphen.
                       "To add Govee lights, run this on your computer:\nbureau govee-scan --add\n"
                          "Apple Home lights and scenes go in its config.toml.");
    s_offline = ui_empty(body, LV_SYMBOL_POWER, "Computer offline",
                         "Lights are switched through the Bureau app on your computer.");
    // Requests (s_req) are the model's: they outlive a rebuild and run while the page is not built.
    refresh();
}

// Every `lights` message (or a Home tile's toggle), built or not: settle what it answers.
static void model(int ev)
{
    if (ev == UI_EV_RESULT) {
        on_result();
        return;
    }
    if (ev != UI_EV_LIGHTS || s_quiet) return;
    reconcile();
    publish_pending();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_LIGHTS:
        if (!s_quiet) refresh();
        break;
    case UI_EV_ONLINE: refresh(); break;
    case UI_EV_HIDE: sheet_close(); break;
    case UI_EV_DESTROY:
        s_cards_built = s_scenes_built = 0;  // the objects go; the timer and requests stay
        s_body = NULL;
        s_sheet = NULL;  // ui_overlays_clear() deletes it
        s_sheet_light = -1;
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_LIGHTS] && (g_ui.caps & CAP_LIGHTS); }

const ui_page_t ui_page_lights = {
    .name = "Lights", .glyph = UI_GLYPH_BULB, .identity = UI_ID_LIGHTS,
    .build = build, .event = event, .model = model, .available = available,
};
