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
#define SENDING_MS 350  // "Sending…" (the message is gone by then: this is only for the eye)
#define SENT_MS   1600  // "Sent"
#define FAILED_MS 2400  // "Not sent"
#define STARTED_MS 1800  // "Started"
#define ERROR_MS  4500   // "Failed · reason": long enough to read
#define RESULT_WAIT_MS 5000  // an answer later than this is ignored (the key already said "Sent")

enum { FB_NONE, FB_SENDING, FB_SENT, FB_OFFLINE, FB_STARTED, FB_FAILED };

typedef struct {
    lv_obj_t *key, *badge, *glyph, *label, *chip, *chip_dot, *chip_text;
    int glyph_id;  // what `glyph` shows: a UI_GLYPH_* or -1 for a letter
    uint32_t color;
    int fb;        // FB_*
    uint32_t fb_at;
    bool waiting;      // sent, and an action_result may still come
    uint32_t sent_at;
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
    int fb = k->fb;
    ui_show(k->chip, fb != FB_NONE);
    // The chip in the key's corner: a breathing dot while sending, then what became of it.
    // "Sent" only says the message left; "Started" is the companion's word that it launched.
    bool bad = fb == FB_OFFLINE || fb == FB_FAILED;
    uint32_t c = bad ? TK.hot : fb == FB_SENT ? TK.ok : fb == FB_STARTED ? TK.ok : TK.accent;
    ui_bg(k->chip_dot, c);
    ui_pulse(k->chip_dot, fb == FB_SENDING, 300);
    char text[96];
    const char *why = ui_reason_text(k->reason);
    if (fb == FB_FAILED && why[0]) snprintf(text, sizeof(text), "%s · %s", TR("Failed", "Échec"), why);
    else snprintf(text, sizeof(text), "%s", fb == FB_SENDING   ? TR("Sending…", "Envoi…")
                                            : fb == FB_SENT    ? TR("Sent", "Envoyé")
                                            : fb == FB_STARTED ? TR("Started", "Lancé")
                                            : fb == FB_FAILED  ? TR("Failed", "Échec")
                                                               : TR("Not sent", "Non envoyé"));
    lv_label_set_text(k->chip_text, text);
    // As wide as the text, but never wider than the key (a long reason ends in "...").
    int tw = (int)lv_text_get_width(text, strlen(text), FT.caption, 0) + 1;
    int max_w = (int)lv_obj_get_style_width(k->key, 0) - 24 - 2 * 10 - 8 - 6;
    lv_obj_set_width(k->chip_text, tw < max_w ? tw : max_w > 40 ? max_w : 40);
    ui_text_color(k->chip_text, fb == FB_SENDING ? TK.text : c);
    // Sent / started: the key's lip turns green for a moment; not sent or failed: red.
    lv_obj_set_style_border_color(k->key, UI_HEX(fb == FB_SENT || fb == FB_STARTED ? TK.ok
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
        uint32_t age = now - k->fb_at;
        int was = k->fb;
        if (k->fb == FB_SENDING && age >= SENDING_MS) k->fb = FB_SENT, k->fb_at = now;
        else if (k->fb == FB_SENT && age >= SENT_MS) k->fb = FB_NONE;
        else if (k->fb == FB_OFFLINE && age >= FAILED_MS) k->fb = FB_NONE;
        else if (k->fb == FB_STARTED && age >= STARTED_MS) k->fb = FB_NONE;
        else if (k->fb == FB_FAILED && age >= ERROR_MS) k->fb = FB_NONE;
        if (k->waiting && now - k->sent_at >= RESULT_WAIT_MS) k->waiting = false;
        if (k->fb != was) key_feedback(k);
        busy |= k->fb != FB_NONE || k->waiting;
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
    if (g_ui.online) {
        hub_server_send_action("shortcut", g_ui.shortcuts[i].id);
        k->fb = FB_SENDING;
        k->waiting = true;
        k->sent_at = lv_tick_get();
    } else {
        k->fb = FB_OFFLINE;
        k->waiting = false;
    }
    k->fb_at = lv_tick_get();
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
        if (!k->waiting || strcmp(g_ui.shortcuts[i].id, r->id) != 0) continue;
        k->waiting = false;
        k->fb = r->ok ? FB_STARTED : FB_FAILED;
        snprintf(k->reason, sizeof(k->reason), "%s", r->ok ? "" : r->error);
        k->fb_at = lv_tick_get();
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
    k->chip = ui_hbox(k->key, 6);
    lv_obj_set_style_bg_opa(k->chip, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(k->chip, UI_HEX(TK.bg), 0);
    lv_obj_set_style_radius(k->chip, UI_R_FULL, 0);
    lv_obj_set_style_pad_hor(k->chip, 10, 0);
    lv_obj_set_style_pad_ver(k->chip, 5, 0);
    lv_obj_align(k->chip, LV_ALIGN_TOP_RIGHT, -12, 12);
    k->chip_dot = ui_dot(k->chip, 8, TK.accent);
    k->chip_text = ui_label(k->chip, FT.caption, TK.text, "");
    lv_label_set_long_mode(k->chip_text, LV_LABEL_LONG_DOT);  // a long failure reason ends in "..."
    ui_show(k->chip, false);
    return k;
}

// 1-3 keys in one row; 4-6 in two (3 + 2 for five, the lower keys wider).
static void layout(int n)
{
    if (n == s_layout_n) return;
    s_layout_n = n;
    int rows = n <= 3 ? 1 : 2, first = n <= 3 ? n : (n + 1) / 2;
    int h = rows == 1 ? (n == 1 ? 260 : UI_BODY_H - 40) : (UI_BODY_H - UI_GAP) / 2;
    int y0 = rows == 1 ? (UI_BODY_H - h) / 2 : 0;
    for (int i = 0; i < n; i++) {
        key_t *k = key_get(i);
        int row = i < first ? 0 : 1, in_row = row ? n - first : first, col = row ? i - first : i;
        int w = (UI_BODY_W - (in_row - 1) * UI_GAP) / in_row;
        if (n == 1) w = 360;
        int x = n == 1 ? (UI_BODY_W - w) / 2 : col * (w + UI_GAP);
        lv_obj_set_pos(k->key, x, y0 + row * (h + UI_GAP));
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
