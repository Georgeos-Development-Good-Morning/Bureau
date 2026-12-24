// Shortcuts: up to six big keys, like a Stream Deck, that run something on the
// computer.
//
// A key has a lip along its bottom edge; pressing it sinks the key onto its lip.
// After a tap the key says "Sending…" for a moment and then "Sent". A companion that
// sends `action_result` answers within the action ledger's wait (ui_actions.c): the key then
// says "Started" (the app or command was launched; the board never claims it finished) or
// "Failed · reason". Older companions never answer, so the key just says "Sent".
// With the computer away the tap sends nothing and the key says so.
//
// A key that mutes the microphone (`shows_mic`) says what Windows has it as, whoever changed it:
// "Muted" with a red lip, or a quiet "Live"; nothing while that is unknown.
//
// What became of a tap is the action ledger's (ui_actions.h), found by the key's shortcut id;
// the page only draws it.
#include <ctype.h>
#include <stdio.h>
#include <string.h>

#include "ui_actions.h"
#include "ui_internal.h"

#define LIP       5     // the key's bottom edge, px

// While its action is pending the key's chip says "Sending…" for SENDING_MS (the message is
// gone by then: this is only for the eye), then "Sent" until SENT_MS after the tap, then
// nothing while an answer may still come. The ledger keeps "Started" 1.8 s, "Failed · reason"
// 4.5 s (long enough to read) and "Not sent" (offline) 2.4 s.
#define SENDING_MS 350
#define SENT_MS    (SENDING_MS + 1600)

// What a key's chip shows.
enum { LOOK_NONE, LOOK_SENDING, LOOK_SENT, LOOK_STARTED, LOOK_FAILED, LOOK_UNSENT, LOOK_MUTED, LOOK_LIVE };

typedef struct {
    lv_obj_t *key, *badge, *glyph, *label;
    ui_chip_t chip;
    int glyph_id;  // what `glyph` shows: a UI_GLYPH_* or -1 for a letter
    uint32_t color;
    int look;      // LOOK_* the chip was last drawn with
} shortcut_key_t;

static shortcut_key_t s_key[UI_MAX_SHORTCUTS];
static int s_built;  // keys built so far (a pool reused by every update)
static int s_layout_n = -1;
static lv_obj_t *s_body, *s_empty, *s_status;
static lv_timer_t *s_timer;

// Known shortcuts get a drawn icon; the rest a monogram.
static int glyph_for(const ui_shortcut_t *sc)
{
    if (sc->shows_mic) return UI_GLYPH_MIC;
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
// What key i's chip shows now, from the ledger's entry for its shortcut.
static int idle_look(int i)
{
    if (!g_ui.shortcuts[i].shows_mic) return LOOK_NONE;
    return g_ui.mic == UI_MIC_MUTED ? LOOK_MUTED : g_ui.mic == UI_MIC_LIVE ? LOOK_LIVE : LOOK_NONE;
}

static int look_of(int i, const char **reason)
{
    const ui_act_t *a = ui_actions_find(UI_ACT_SHORTCUT, g_ui.shortcuts[i].id);
    *reason = a->reason;
    switch (a->state) {
    case ACT_PENDING: {
        uint32_t t = ui_model_now() - a->sent;
        return t < SENDING_MS ? LOOK_SENDING : t < SENT_MS ? LOOK_SENT : idle_look(i);
    }
    case ACT_DONE:  // the microphone's state says more than "Started"
        return idle_look(i) != LOOK_NONE ? idle_look(i) : LOOK_STARTED;
    case ACT_REFUSED: return LOOK_FAILED;
    case ACT_UNSENT: return LOOK_UNSENT;
    default: return idle_look(i);  // nothing asked, or no answer in time (the key already said "Sent")
    }
}

static void key_feedback(int i)
{
    shortcut_key_t *k = &s_key[i];
    const char *reason;
    int look = look_of(i, &reason);
    k->look = look;
    ui_show(k->chip.obj, look != LOOK_NONE);
    // The chip in the key's corner: a breathing dot while sending, then what became of it.
    // "Sent" only says the message left; "Started" is the companion's word that it launched.
    bool bad = look == LOOK_UNSENT || look == LOOK_FAILED;
    bool good = look == LOOK_SENT || look == LOOK_STARTED;
    bool muted = look == LOOK_MUTED, live = look == LOOK_LIVE;
    uint32_t c = bad || muted ? TK.hot : good || live ? TK.ok : TK.accent;
    char text[96];
    const char *why = ui_reason_text(reason);
    if (look == LOOK_FAILED && why[0]) snprintf(text, sizeof(text), "%s · %s", "Failed", why);
    else snprintf(text, sizeof(text), "%s", look == LOOK_SENDING   ? "Sending…"
                                            : look == LOOK_SENT    ? "Sent"
                                            : look == LOOK_STARTED ? "Started"
                                            : look == LOOK_FAILED  ? "Failed"
                                            : look == LOOK_MUTED   ? "Muted"
                                            : look == LOOK_LIVE    ? "Live"
                                                                   : "Not sent");
    ui_chip_set(&k->chip, c, text, look == LOOK_SENDING ? TK.text : live ? TK.text2 : c);
    ui_pulse(k->chip.dot, look == LOOK_SENDING, 300);
    // As wide as the text, but never wider than the key (a long reason ends in "...").
    int tw = (int)lv_text_get_width(text, strlen(text), FT.caption, 0) + 1;
    int max_w = (int)lv_obj_get_style_width(k->key, 0) - 24 - 2 * 10 - 8 - 6;
    lv_obj_set_width(k->chip.text, tw < max_w ? tw : max_w > 40 ? max_w : 40);
    // Sent / started: the key's lip turns green for a moment; not sent or failed: red.
    lv_obj_set_style_border_color(k->key, UI_HEX(good ? TK.ok
                                                 : bad || muted                    ? TK.hot
                                                 : ui_mix(k->color, TK.surface, TK.dark ? 30 : 45)),
                                  0);
}

// Redraws the keys whose chip should change; true while the ledger still has a shortcut whose
// chip may change by itself.
static bool keys_feedback(void)
{
    for (int i = 0; i < s_built && i < g_ui.n_shortcuts; i++) {
        const char *reason;
        if (look_of(i, &reason) != s_key[i].look) key_feedback(i);
    }
    return ui_actions_busy(UI_ACT_SHORTCUT);
}

static void timer_cb(lv_timer_t *t)
{
    if (!keys_feedback()) lv_timer_pause(t);
}

// A key runs the shortcut it showed when the finger went down: a `config` message can put another
// one there before it lifts.
static char s_held[sizeof(g_ui.shortcuts[0].id)];

static void key_down_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    s_held[0] = 0;
    if (i < g_ui.n_shortcuts) snprintf(s_held, sizeof(s_held), "%s", g_ui.shortcuts[i].id);
}

static void key_cb(lv_event_t *e)
{
    (void)e;
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;  // a swipe across the keys is not a tap
    int i = 0;
    while (i < g_ui.n_shortcuts && strcmp(g_ui.shortcuts[i].id, s_held) != 0) i++;
    if (!s_held[0] || i >= g_ui.n_shortcuts) return;
    ui_actions_send(UI_ACT_SHORTCUT, g_ui.shortcuts[i].id);  // with the computer away: "Not sent"
    key_feedback(i);
    if (s_timer) lv_timer_resume(s_timer);
}

// The companion's answer for a shortcut: shown on the key that sent it, if it came in time.
static void on_result(void)
{
    const ui_act_t *a = ui_actions_answer();
    if (!a || a->kind != UI_ACT_SHORTCUT) return;
    keys_feedback();
    if (s_timer) lv_timer_resume(s_timer);
}

// ---- keys -----------------------------------------------------------------------------------
static shortcut_key_t *key_get(int i)
{
    shortcut_key_t *k = &s_key[i];
    if (i < s_built) return k;
    s_built = i + 1;
    memset(k, 0, sizeof(*k));
    k->glyph_id = -2;
    k->key = ui_box(s_body);
    lv_obj_set_style_radius(k->key, UI_R_TILE, 0);
    lv_obj_add_flag(k->key, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(k->key, key_down_cb, LV_EVENT_PRESSED, (void *)(intptr_t)i);
    lv_obj_add_event_cb(k->key, key_cb, LV_EVENT_CLICKED, NULL);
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
        shortcut_key_t *k = key_get(i);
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
    shortcut_key_t *k = &s_key[i];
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
    key_feedback(i);
}

static void status_refresh(void)
{
    ui_show(s_status, g_ui.n_shortcuts > 0);
    ui_pill_set(s_status, g_ui.online ? TK.ok : TK.hot,
                g_ui.online ? "Runs on your computer"
                            : "Computer offline");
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
    s_empty = ui_empty(body, LV_SYMBOL_KEYBOARD, "No shortcuts yet",
                       "Add up to six in the Bureau app on your computer.");
    s_timer = lv_timer_create(timer_cb, 100, NULL);
    lv_timer_pause(s_timer);
    refresh();
    // A rebuild (a theme change) draws what the ledger still holds for each key; keep it moving.
    if (ui_actions_busy(UI_ACT_SHORTCUT)) lv_timer_resume(s_timer);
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

const ui_page_t ui_page_shortcuts = {
    .name = "Shortcuts", .key = "shortcuts", .glyph = UI_GLYPH_KEYBOARD, .identity = UI_ID_SHORTCUTS,
    .setting = SET_TAB_SHORTCUTS, .caps = CAP_SHORTCUTS, .dock_rank = 9,
    .build = build, .event = event,
};
