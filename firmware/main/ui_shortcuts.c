// Shortcuts: up to six big keys, like a Stream Deck, that run something on the
// computer.
//
// A key has a lip along its bottom edge; pressing it sinks the key onto its lip.
// After a tap the key says "Sending…" for a moment and then "Sent". A companion that
// sends `action_result` answers within RESULT_WAIT_MS: the key then says "Started"
// (the app or command was launched; the board never claims it finished) or
// "Failed · reason". Older companions never answer, so the key just says "Sent".
// With the computer away the tap sends nothing and the key says so.
#include <ctype.h>
#include <stdio.h>
#include <string.h>

#include "hub_server.h"
#include "ui_internal.h"

#define LIP       5     // the key's bottom edge, px

// What the key's chip says (ui_req_t): "Sending…" (350 ms, the message is gone by then: this
// is only for the eye), "Sent" (1.6 s), "Not sent" (offline, 2.4 s), "Started" (1.8 s),
// "Failed · reason" (4.5 s: long enough to read).
static const ui_req_rule_t FEEDBACK[UI_REQ_STATES] = {
    [UI_REQ_PENDING] = {350, UI_REQ_SENT},       [UI_REQ_SENT] = {1600, UI_REQ_NONE},
    [UI_REQ_OFFLINE] = {2400, UI_REQ_NONE},      [UI_REQ_CONFIRMED] = {1800, UI_REQ_NONE},
    [UI_REQ_FAILED] = {4500, UI_REQ_NONE},
};
// How long an action_result may take: later answers are ignored (the key already said "Sent").
static const ui_req_rule_t WAIT[UI_REQ_STATES] = {[UI_REQ_PENDING] = {5000, UI_REQ_NONE}};

typedef struct {
    lv_obj_t *key, *badge, *glyph, *label;
    ui_chip_t chip;
    int glyph_id;  // what `glyph` shows: a UI_GLYPH_* or -1 for a letter
    uint32_t color;
    ui_req_t fb;    // what the chip says
    ui_req_t wait;  // pending while an action_result may still come
    char reason[UI_ACT_ERROR_LEN];  // why it failed, from the companion
} key_t;

static key_t s_key[UI_MAX_SHORTCUTS];
static int s_built;  // keys built so far (a pool reused by every update)
static int s_layout_n = -1;
static lv_obj_t *s_body, *s_empty, *s_status;
static lv_timer_t *s_timer;

// Known shortcuts get a drawn icon; the rest a monogram.
static int glyph_for(const ui_shortcut_t *sc)
{
    static const struct {
        const char *word;
        int glyph;
    } MAP[] = {
        {"github", UI_GLYPH_BRANCH}, {"git", UI_GLYPH_BRANCH},     {"vscode", UI_GLYPH_CODE},  {"code", UI_GLYPH_CODE},
        {"lock", UI_GLYPH_LOCK},     {"mute", UI_GLYPH_MIC},       {"mic", UI_GLYPH_MIC},      {"terminal", UI_GLYPH_TERMINAL},
        {"shell", UI_GLYPH_TERMINAL}, {"browser", UI_GLYPH_GLOBE}, {"chrome", UI_GLYPH_GLOBE}, {"firefox", UI_GLYPH_GLOBE},
        {"safari", UI_GLYPH_GLOBE},  {"web", UI_GLYPH_GLOBE},      {"claude", UI_GLYPH_SPARKLE}, {"music", UI_GLYPH_MUSIC},
        {"deploy", UI_GLYPH_UP},
    };
    char id[UI_ID_LEN + 1];
    size_t n = strlen(sc->id);
    for (size_t i = 0; i <= n && i < sizeof(id); i++) id[i] = (char)tolower((unsigned char)sc->id[i]);
    id[sizeof(id) - 1] = 0;
    for (size_t i = 0; i < sizeof(MAP) / sizeof(MAP[0]); i++) {
        if (strstr(id, MAP[i].word)) return MAP[i].glyph;
    }
    return -1;
}

// ---- feedback -------------------------------------------------------------------------------
static void key_feedback(key_t *k)
{
    int fb = k->fb.state;
    ui_show(k->chip.obj, fb != UI_REQ_NONE);
    // The chip in the key's corner: a breathing dot while sending, then what became of it.
    // "Sent" only says the message left; "Started" is the companion's word that it launched.
    bool bad = fb == UI_REQ_OFFLINE || fb == UI_REQ_FAILED;
    bool good = fb == UI_REQ_SENT || fb == UI_REQ_CONFIRMED;
    uint32_t c = bad ? TK.hot : good ? TK.ok : TK.accent;
    char text[96];
    const char *why = ui_reason_text(k->reason);
    if (fb == UI_REQ_FAILED && why[0]) snprintf(text, sizeof(text), "%s · %s", TR("Failed", "Échec"), why);
    else snprintf(text, sizeof(text), "%s", fb == UI_REQ_PENDING     ? TR("Sending…", "Envoi…")
                                            : fb == UI_REQ_SENT      ? TR("Sent", "Envoyé")
                                            : fb == UI_REQ_CONFIRMED ? TR("Started", "Lancé")
                                            : fb == UI_REQ_FAILED    ? TR("Failed", "Échec")
                                                                     : TR("Not sent", "Non envoyé"));
    ui_chip_set(&k->chip, c, text, fb == UI_REQ_PENDING ? TK.text : c);
    ui_pulse(k->chip.dot, fb == UI_REQ_PENDING, 300);
    // As wide as the text, but never wider than the key (a long reason ends in "...").
    int tw = (int)lv_text_get_width(text, strlen(text), FT.caption, 0) + 1;
    int max_w = (int)lv_obj_get_style_width(k->key, 0) - 24 - 2 * 10 - 8 - 6;
    lv_obj_set_width(k->chip.text, tw < max_w ? tw : max_w > 40 ? max_w : 40);
    // Sent / started: the key's lip turns green for a moment; not sent or failed: red.
    lv_obj_set_style_border_color(k->key, UI_HEX(good ? TK.ok
                                                 : bad                             ? TK.hot
                                                 : ui_mix(k->color, TK.surface, TK.dark ? 30 : 45)),
                                  0);
}

static void timer_cb(lv_timer_t *t)
{
    uint32_t now = lv_tick_get();
    bool busy = false;
    for (int i = 0; i < s_built; i++) {
        key_t *k = &s_key[i];
        ui_req_step(&k->wait, WAIT, now);
        if (ui_req_step(&k->fb, FEEDBACK, now)) key_feedback(k);
        busy |= ui_req_busy(&k->fb) || ui_req_busy(&k->wait);
    }
    if (!busy) lv_timer_pause(t);
}

static void key_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;  // a swipe across the keys is not a tap
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i >= g_ui.n_shortcuts) return;
    key_t *k = &s_key[i];
    k->reason[0] = 0;
    uint32_t now = lv_tick_get();
    if (g_ui.online) {
        hub_server_send_action("shortcut", g_ui.shortcuts[i].id);
        ui_req_set(&k->fb, UI_REQ_PENDING, now);
        ui_req_set(&k->wait, UI_REQ_PENDING, now);
    } else {
        ui_req_set(&k->fb, UI_REQ_OFFLINE, now);
        ui_req_set(&k->wait, UI_REQ_NONE, now);
    }
    key_feedback(k);
    if (s_timer) lv_timer_resume(s_timer);
}

// The companion's answer for a shortcut: shown on the key that sent it, if it came in time.
static void on_result(void)
{
    const ui_action_result_t *r = &g_ui.result;
    if (r->kind != UI_ACT_SHORTCUT) return;
    for (int i = 0; i < s_built && i < g_ui.n_shortcuts; i++) {
        key_t *k = &s_key[i];
        if (!ui_req_busy(&k->wait) || strcmp(g_ui.shortcuts[i].id, r->id) != 0) continue;
        uint32_t now = lv_tick_get();
        ui_req_set(&k->wait, UI_REQ_NONE, now);
        ui_req_set(&k->fb, r->ok ? UI_REQ_CONFIRMED : UI_REQ_FAILED, now);
        snprintf(k->reason, sizeof(k->reason), "%s", r->ok ? "" : r->error);
        key_feedback(k);
        if (s_timer) lv_timer_resume(s_timer);
    }
}

// ---- keys -----------------------------------------------------------------------------------
static key_t *key_get(int i)
{
    key_t *k = &s_key[i];
    if (i < s_built) return k;
    s_built = i + 1;
    memset(k, 0, sizeof(*k));
    k->glyph_id = -2;
    k->key = ui_box(s_body);
    lv_obj_set_style_radius(k->key, UI_R_TILE, 0);
    lv_obj_add_flag(k->key, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(k->key, key_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
    // The lip: a thick bottom border. Pressed, the key sinks onto it.
    lv_obj_set_style_border_side(k->key, LV_BORDER_SIDE_BOTTOM, 0);
    lv_obj_set_style_border_width(k->key, LIP, 0);
    lv_obj_set_style_border_width(k->key, 1, LV_STATE_PRESSED);
    lv_obj_set_style_translate_y(k->key, LIP - 1, LV_STATE_PRESSED);
    k->badge = ui_rect(k->key, 0, 0, 84, 84, TK.surface2, 26);
    k->label = ui_label(k->key, FT.heading, TK.text, "");
    lv_obj_set_style_text_align(k->label, LV_TEXT_ALIGN_CENTER, 0);
    lv_label_set_long_mode(k->label, LV_LABEL_LONG_DOT);
    ui_chip_make(&k->chip, k->key, 5);
    lv_obj_align(k->chip.obj, LV_ALIGN_TOP_RIGHT, -12, 12);
    lv_label_set_long_mode(k->chip.text, LV_LABEL_LONG_DOT);  // a long failure reason ends in "..."
    ui_show(k->chip.obj, false);
    return k;
}

// 1-3 keys in one row; 4-6 in two (3 + 2 for five, the lower keys wider).
static void layout(int n)
{
    if (n == s_layout_n) return;
    s_layout_n = n;
    // The balanced grid (ui_grid_cell); one row is a little shorter than the body, centred,
    // and a single key is a big square-ish key in the middle.
    int rows = ui_grid_rows(n);
    int area_h = rows == 1 ? (n == 1 ? 260 : UI_BODY_H - 40) : UI_BODY_H;
    int y0 = (UI_BODY_H - area_h) / 2;
    for (int i = 0; i < n; i++) {
        key_t *k = key_get(i);
        ui_cell_t c = ui_grid_cell(n, i, UI_BODY_W, area_h, UI_GAP);
        if (n == 1) c.w = 360, c.x = (UI_BODY_W - c.w) / 2;
        int w = c.w, h = c.h;
        lv_obj_set_pos(k->key, c.x, y0 + c.y);
        lv_obj_set_size(k->key, w, h - LIP);
        int badge = h >= 220 ? 96 : 76;
        lv_obj_set_size(k->badge, badge, badge);
        lv_obj_set_style_radius(k->badge, badge * 3 / 10, 0);
        lv_obj_set_width(k->label, w - 32);
        k->glyph_id = -2;  // badge size changed: draw the glyph again
    }
}

static void key_show(int i)
{
    static const int IDS[] = {UI_ID_WEATHER, UI_ID_MUSIC, UI_ID_TRANSIT, UI_ID_LIGHTS, UI_ID_AGENDA, UI_ID_SHOPPING};
    key_t *k = &s_key[i];
    const ui_shortcut_t *sc = &g_ui.shortcuts[i];
    uint32_t color = TK.id[IDS[i % 6]];
    k->color = color;
    // A keycap: the surface (Aurora: the key's colour), a deeper lip, and its colour while pressed.
    uint32_t cap = TK.fill_tiles ? color : TK.surface;
    ui_press_style(k->key, cap, TK.fill_tiles ? ui_mix(0x000000, color, 14) : ui_mix(color, TK.surface, TK.dark ? 24 : 18));
    uint32_t badge_bg = TK.fill_tiles ? ui_mix(0xFFFFFF, color, 22)
                                      : ui_mix(color, TK.dark ? TK.surface : 0xFFFFFF, TK.dark ? 18 : 14);
    ui_bg(k->badge, badge_bg);
    uint32_t fg = TK.fill_tiles ? ui_ink_on(color) : color;
    int g = glyph_for(sc);
    if (g != k->glyph_id) {
        if (k->glyph) lv_obj_delete(k->glyph);
        int bs = lv_obj_get_style_width(k->badge, 0);
        if (g >= 0) {
            k->glyph = ui_icon(k->badge, g, bs >= 96 ? 44 : 36, fg);
        } else {
            // A monogram: the label's first letter (a whole UTF-8 character).
            char initial[5] = {0};
            const char *text = sc->label;
            int len = 1;
            while (len < 4 && ((unsigned char)text[len] & 0xC0) == 0x80) len++;
            memcpy(initial, text, text[0] ? len : 0);
            if (initial[0] >= 'a' && initial[0] <= 'z') initial[0] -= 'a' - 'A';
            k->glyph = ui_label(k->badge, FT.hero, fg, initial);
        }
        lv_obj_center(k->glyph);
        k->glyph_id = g;
    }
    lv_label_set_text(k->label, sc->label);
    ui_text_color(k->label, TK.fill_tiles ? ui_ink_on(color) : TK.text);
    // Badge and name centred together; a long name takes two lines, then "...".
    int lw = lv_obj_get_style_width(k->label, 0), bs = lv_obj_get_style_width(k->badge, 0);
    const lv_font_t *f = lw < 200 ? FT.heading : FT.title;
    lv_obj_set_style_text_font(k->label, f, 0);
    int lh = lv_font_get_line_height(f);
    int lines = (int)lv_text_get_width(sc->label, strlen(sc->label), f, 0) > lw ? 2 : 1;
    lv_obj_set_height(k->label, lines * lh);
    int total = bs + 12 + lines * lh;
    lv_obj_align(k->badge, LV_ALIGN_CENTER, 0, -total / 2 + bs / 2);
    lv_obj_align(k->label, LV_ALIGN_CENTER, 0, total / 2 - lines * lh / 2);
    key_feedback(k);
}

static void status_refresh(void)
{
    ui_show(s_status, g_ui.n_shortcuts > 0);
    ui_pill_set(s_status, g_ui.online ? TK.ok : TK.hot,
                g_ui.online ? TR("Runs on your computer", "S'exécute sur l'ordinateur")
                            : TR("Computer offline", "Ordinateur hors ligne"));
}

static void refresh(void)
{
    int n = g_ui.n_shortcuts;
    ui_show(s_empty, n <= 0);
    layout(n);
    for (int i = 0; i < s_built; i++) {
        ui_show(s_key[i].key, i < n);
        if (i < n) key_show(i);
    }
    status_refresh();
}

static void build(lv_obj_t *body)
{
    s_body = body;
    s_built = 0;
    s_layout_n = -1;
    s_status = ui_pill(ui_nav_header_actions(UI_TAB_SHORTCUTS), TK.ok, "");
    s_empty = ui_empty(body, LV_SYMBOL_KEYBOARD, TR("No shortcuts yet", "Aucun raccourci"),
                       TR("Add up to six in the Bureau app on your computer.",
                          "Ajoutez-en jusqu'à six dans l'app Bureau sur votre ordinateur."));
    s_timer = lv_timer_create(timer_cb, 100, NULL);
    lv_timer_pause(s_timer);
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_SHORTCUTS: refresh(); break;
    case UI_EV_RESULT: on_result(); break;
    case UI_EV_ONLINE: status_refresh(); break;
    case UI_EV_DESTROY:
        if (s_timer) lv_timer_delete(s_timer);
        s_timer = NULL;
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_SHORTCUTS] && (g_ui.caps & CAP_SHORTCUTS); }

const ui_page_t ui_page_shortcuts = {
    .name_en = "Shortcuts", .name_fr = "Raccourcis", .glyph = UI_GLYPH_KEYBOARD, .identity = UI_ID_SHORTCUTS,
    .build = build, .event = event, .available = available,
};
