// "Needs you": an agent session waits for an answer, over the whole screen, readable from across
// the room. Opened by ui.c when a session starts waiting (the "Full-screen alerts" setting),
// closed by its buttons or by itself once nothing waits any more.
//
// It comes unasked, so a finger already on its way to the page underneath must not press its
// buttons: a press counts only from GRACE_MS after it appeared, changed session or the screen woke.
// "Show on computer" only names the session; the computer brings its terminal to the front.
#include <stdio.h>
#include <string.h>

#include "ui_claude_view.h"
#include "ui_internal.h"

#define GRACE_MS 600
#define NAME_W   (UI_SCREEN_W - 2 * 60)
#define BTN_H    64
#define BTN_W    248

static lv_obj_t *s_full, *s_name, *s_what, *s_detail, *s_more, *s_show;
static char s_key[sizeof(((ui_claude_session_t *)0)->project)];  // the session shown: its id, else its project
static uint32_t s_since;  // when its buttons started to count down the grace
static bool s_armed;      // the press under way began after it

static const char *key_of(const ui_claude_session_t *s) { return s->id[0] ? s->id : s->project; }

static int shown_session(void)
{
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (ui_claude_blocked(s->state) && strcmp(key_of(s), s_key) == 0) return i;
    }
    return -1;
}

void ui_needs_you_close(void)
{
    if (!s_full) return;
    lv_obj_delete_async(s_full);  // may be one of its own buttons asking
    s_full = NULL;
}

static void pressed_cb(lv_event_t *e)
{
    (void)e;
    s_armed = !ui_screen_asleep() && lv_tick_elaps(s_since) >= GRACE_MS;
}

static void not_now_cb(lv_event_t *e)
{
    (void)e;
    if (s_full && s_armed) ui_needs_you_close();
}

static void show_cb(lv_event_t *e)
{
    (void)e;
    if (!s_full || !s_armed) return;
    int i = shown_session();
    ui_needs_you_close();
    if (i < 0 || !ui_claude_show(i)) ui_nav_show(UI_TAB_CLAUDE);
}

static void refresh(int i)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    ui_claude_row_view_t v;
    ui_claude_row_view(s, ui_claude_age(s->age_s), g_ui.online, false, &v);
    const lv_font_t *const fonts[] = {FT.hero, FT.metric, FT.title};
    const char *name = ui_claude_name(i);
    lv_obj_set_style_text_font(s_name, ui_fit_font(name, fonts, 3, NAME_W), 0);
    if (strcmp(lv_label_get_text(s_name), name) != 0) lv_label_set_text(s_name, name);
    lv_label_set_text(s_what, s->state == UI_CLAUDE_QUESTION ? "has a question" : "needs approval");
    lv_label_set_text(s_detail, v.detail);
    int more = -1;
    for (int k = 0; k < g_ui.claude.n_sessions; k++) more += ui_claude_blocked(g_ui.claude.sessions[k].state);
    ui_show(s_more, more > 0);
    if (more > 0) lv_label_set_text_fmt(s_more, "+%d more waiting", more);
    lv_label_set_text(ui_btn_label(s_show), v.show ? "Show on computer" : "Open Agents");
}

static void take(int i)
{
    snprintf(s_key, sizeof(s_key), "%s", key_of(&g_ui.claude.sessions[i]));
    s_since = lv_tick_get();
    s_armed = false;
}

static lv_obj_t *line(lv_obj_t *col, const lv_font_t *font, uint32_t color)
{
    lv_obj_t *l = ui_label(col, font, color, "");
    ui_one_line(l, NAME_W);
    lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
    return l;
}

static lv_obj_t *button(const char *text, int kind, lv_event_cb_t cb, int x)
{
    lv_obj_t *b = ui_button(s_full, text, kind, cb, NULL);
    lv_obj_set_size(b, BTN_W, BTN_H);
    lv_obj_align(b, LV_ALIGN_BOTTOM_MID, x, -36);
    lv_obj_add_event_cb(b, pressed_cb, LV_EVENT_PRESSED, NULL);
    return b;
}

bool ui_needs_you_open(int i)
{
    if (s_full) return true;  // it says how many more wait
    if (i < 0 || i >= g_ui.claude.n_sessions || !ui_layer_may_open(UI_LAYER_NEEDS_YOU, UI_OPEN_OFFER)) return false;
    take(i);
    s_full = ui_layer_box(UI_LAYER_NEEDS_YOU);
    lv_obj_set_size(s_full, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(s_full, UI_HEX(ui_mix(TK.warn, TK.bg, TK.dark ? 10 : 12)), 0);
    lv_obj_set_style_bg_opa(s_full, LV_OPA_COVER, 0);
    lv_obj_add_flag(s_full, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath takes a tap

    lv_obj_t *col = ui_vbox(s_full, UI_SP_S);
    lv_obj_set_width(col, NAME_W);
    lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_align(col, LV_ALIGN_TOP_MID, 0, 44);
    lv_obj_t *disc = ui_rect(col, 0, 0, 88, 88, TK.warn, UI_R_FULL);
    lv_obj_set_style_margin_bottom(disc, UI_SP_M, 0);
    lv_obj_center(ui_icon(disc, UI_GLYPH_AGENT, 44, ui_ink_on(TK.warn)));
    s_name = line(col, FT.hero, TK.text);
    s_what = line(col, FT.metric, TK.warn);
    s_detail = line(col, FT.body, TK.text2);
    s_more = line(col, FT.label, TK.text2);

    button("Not now", UI_BTN_SECONDARY, not_now_cb, -(BTN_W + UI_SP_L) / 2);
    s_show = button("", UI_BTN_PRIMARY, show_cb, (BTN_W + UI_SP_L) / 2);
    refresh(i);
    return true;
}

void ui_needs_you_woke(void)
{
    s_since = lv_tick_get();
    s_armed = false;
}

void ui_needs_you_event(int ev)
{
    if (!s_full) return;
    if (ev == UI_EV_DESTROY) {  // a rebuild: every object goes now
        lv_obj_delete(s_full);
        s_full = NULL;
        return;
    }
    if (ev != UI_EV_CLAUDE && ev != UI_EV_ONLINE && ev != UI_EV_LAYOUT && ev != UI_EV_DND && ev != UI_EV_TICK) return;
    // Whatever now has the screen closes it (ui_layers.c); it also goes when it may not be up any more.
    if (!g_ui.online || !ui_tab_available(UI_TAB_CLAUDE) || ui_dnd_active() ||
        !ui_layers_may_open((ui_layers_t)(ui_layers_now() & ~UI_LAYER_BIT(UI_LAYER_NEEDS_YOU)), UI_LAYER_NEEDS_YOU, UI_OPEN_OFFER)) {
        ui_needs_you_close();
        return;
    }
    int i = shown_session();
    if (i < 0) {  // answered: on to the next one that waits
        i = ui_claude_waiting(false);
        if (i < 0) {
            ui_needs_you_close();
            return;
        }
        take(i);
    }
    refresh(i);
}
