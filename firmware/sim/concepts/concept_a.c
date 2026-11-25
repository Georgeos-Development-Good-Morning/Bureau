// Concept A, "Premium Minimal".
// A StandBy-style home: one huge clock, quiet type, a single surface (the
// music card) and everything else as hairline-separated rows. One warm accent,
// used only for things that are live (play button, countdowns, progress).
//
// Navigation: no permanent rail or dock. Home is page 1 of a horizontal pager
// (Home, Music, System, Lights, Agenda), swiped left/right; the dots at the
// bottom are also tap targets (48 px tall strip). Everything else lives behind
// the "All apps" button bottom-right, which opens a full-screen launcher grid.
#include <stdio.h>
#include "concepts.h"

// ---------------------------------------------------------------- tokens
typedef struct {
    uint32_t bg, surface, surface_hi, hairline, text, text2, text3, accent, on_accent;
    int margin, gap, r_card, r_btn, tap;
    const lv_font_t *display, *large, *title, *body, *caption, *icon, *icon_lg;
} a_tokens_t;
static a_tokens_t T;

static void tokens_init(void)
{
    T = (a_tokens_t){
        .bg = 0x0A0A0B, .surface = 0x161618, .surface_hi = 0x232326, .hairline = 0x242427,
        .text = 0xF4F2EE, .text2 = 0x9A9893, .text3 = 0x5E5D59, .accent = 0xFFB25B, .on_accent = 0x1A1206,
        .margin = 40, .gap = 16, .r_card = 24, .r_btn = LV_RADIUS_CIRCLE, .tap = 52,
        .display = cx_font(true, 168), .large = cx_font(true, 40), .title = cx_font(true, 22),
        .body = cx_font(false, 20), .caption = cx_font(false, 17),
        .icon = &lv_font_montserrat_24, .icon_lg = &lv_font_montserrat_32,
    };
}

// ---------------------------------------------------------------- components
static lv_obj_t *a_text(lv_obj_t *p, const lv_font_t *f, uint32_t c, const char *s, int x, int y)
{
    lv_obj_t *l = cx_label(p, f, c, s);
    lv_obj_set_pos(l, x, y);
    return l;
}

static lv_obj_t *a_hairline(lv_obj_t *p, int x, int y, int w) { return cx_rect(p, x, y, w, 1, T.hairline, 0); }

// A round icon button. `filled` = the one primary action on screen.
static lv_obj_t *a_icon_button(lv_obj_t *p, const char *sym, int size, bool filled, lv_event_cb_t cb, void *ud)
{
    lv_obj_t *b = cx_rect(p, 0, 0, size, size, filled ? T.text : T.surface_hi, T.r_btn);
    if (!filled) lv_obj_set_style_bg_opa(b, LV_OPA_TRANSP, 0);
    lv_obj_set_style_bg_color(b, lv_color_hex(filled ? T.accent : T.surface_hi), LV_STATE_PRESSED);
    lv_obj_set_style_bg_opa(b, LV_OPA_COVER, LV_STATE_PRESSED);
    lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_t *l = cx_label(b, filled ? T.icon : T.icon, filled ? T.bg : T.text, sym);
    lv_obj_center(l);
    if (cb) lv_obj_add_event_cb(b, cb, LV_EVENT_CLICKED, ud);
    return b;
}

// Caption over a title on the left, a big value + unit on the right, hairline below.
static void a_row(lv_obj_t *p, int x, int y, int w, const char *caption, const char *title,
                  const char *value, const char *unit, bool live)
{
    a_text(p, T.caption, T.text2, caption, x, y + 6);
    lv_obj_t *t = a_text(p, T.body, T.text, title, x, y + 30);
    lv_obj_set_width(t, w - 110);
    lv_label_set_long_mode(t, LV_LABEL_LONG_DOT);
    lv_obj_set_height(t, lv_font_get_line_height(T.body));
    // value + unit, right-aligned on a shared baseline
    lv_obj_t *u = cx_label(p, T.caption, live ? T.accent : T.text2, unit);
    lv_obj_align(u, LV_ALIGN_TOP_LEFT, 0, 0);
    lv_obj_update_layout(u);
    lv_obj_set_pos(u, x + w - lv_obj_get_width(u), y + 32);
    lv_obj_t *v = cx_label(p, T.large, live ? T.accent : T.text, value);
    lv_obj_align_to(v, u, LV_ALIGN_OUT_LEFT_BOTTOM, -6, 7);
}

// A small labelled meter: caption, value, then a 3 px line.
static void a_metric(lv_obj_t *p, int x, int y, int w, const char *name, int pct)
{
    char v[8];
    snprintf(v, sizeof v, "%d%%", pct);
    a_text(p, T.caption, T.text2, name, x, y);
    a_text(p, T.title, pct >= 85 ? 0xFF6A5B : T.text, v, x, y + 22);
    cx_rect(p, x, y + 56, w, 3, T.surface_hi, 2);
    cx_rect(p, x, y + 56, w * pct / 100 < 4 ? 4 : w * pct / 100, 3, pct >= 85 ? 0xFF6A5B : T.text, 2);
}

// ---------------------------------------------------------------- behaviour
static lv_obj_t *s_play_icon, *s_launcher, *s_dots[5];
static bool s_playing;

static void on_play(lv_event_t *e)
{
    s_playing = !s_playing;
    lv_label_set_text(s_play_icon, s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
}
static void set_page(int i)
{
    for (int k = 0; k < 5; k++) {
        lv_obj_set_width(s_dots[k], k == i ? 24 : 8);
        lv_obj_set_style_bg_color(s_dots[k], lv_color_hex(k == i ? T.text : T.text3), 0);
    }
}
static void on_dot(lv_event_t *e) { set_page((int)(intptr_t)lv_event_get_user_data(e)); }
static void on_swipe(lv_event_t *e)
{
    lv_dir_t d = lv_indev_get_gesture_dir(lv_indev_active());
    static int page;
    if (d == LV_DIR_LEFT && page < 4) set_page(++page);
    if (d == LV_DIR_RIGHT && page > 0) set_page(--page);
}
static void on_launcher(lv_event_t *e)
{
    bool show = (bool)(intptr_t)lv_event_get_user_data(e);
    if (show) lv_obj_remove_flag(s_launcher, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(s_launcher, LV_OBJ_FLAG_HIDDEN);
}

// A 2x2 grid glyph for "All apps", drawn from four rounded squares.
static void grid_glyph(lv_obj_t *p, uint32_t c)
{
    lv_obj_t *g = cx_box(p);
    lv_obj_set_size(g, 18, 18);
    lv_obj_center(g);
    for (int i = 0; i < 4; i++) cx_rect(g, (i % 2) * 11, (i / 2) * 11, 7, 7, c, 2);
}

static void build_launcher(lv_obj_t *top, const cx_data_t *d)
{
    s_launcher = cx_rect(top, 0, 0, CX_W, CX_H, T.bg, 0);
    lv_obj_add_flag(s_launcher, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    a_text(s_launcher, T.large, T.text, d->s->all_apps, T.margin, 34);
    lv_obj_t *x = a_icon_button(s_launcher, LV_SYMBOL_CLOSE, T.tap, false, on_launcher, (void *)0);
    lv_obj_set_style_bg_opa(x, LV_OPA_COVER, 0);
    lv_obj_set_pos(x, CX_W - T.margin - T.tap, 30);
    const int cols = 5, tw = 128, th = 150, gx = (CX_W - 2 * T.margin - cols * tw) / (cols - 1);
    for (int i = 0; i < 10; i++) {
        lv_obj_t *tile = cx_box(s_launcher);
        lv_obj_set_size(tile, tw, th);
        lv_obj_set_pos(tile, T.margin + (i % cols) * (tw + gx), 120 + (i / cols) * (th + 12));
        lv_obj_add_flag(tile, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_style_radius(tile, 20, 0);
        lv_obj_set_style_bg_color(tile, lv_color_hex(T.surface), LV_STATE_PRESSED);
        lv_obj_set_style_bg_opa(tile, LV_OPA_COVER, LV_STATE_PRESSED);
        lv_obj_t *ic = cx_rect(tile, (tw - 80) / 2, 12, 80, 80, T.surface, 24);
        lv_obj_t *g = cx_label(ic, T.icon_lg, i == 0 ? T.accent : T.text, CX_APP_SYM[i]);
        lv_obj_center(g);
        lv_obj_t *l = cx_label(tile, T.caption, T.text2, d->s->apps[i]);
        lv_obj_set_width(l, tw);
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
        lv_obj_set_pos(l, 0, 104);
    }
}

// ---------------------------------------------------------------- screen
void concept_a_build(lv_obj_t *scr, const cx_data_t *d)
{
    tokens_init();
    const cx_str_t *s = d->s;
    char buf[64];
    lv_obj_set_style_bg_color(scr, lv_color_hex(T.bg), 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_add_event_cb(scr, on_swipe, LV_EVENT_GESTURE, NULL);

    // --- left: the clock column
    const int L = T.margin;
    const int R = 452, RW = CX_W - T.margin - R;
    a_text(scr, T.title, T.text2, d->greeting, L + 6, 38);
    snprintf(buf, sizeof buf, "%d:%02d", d->hour, d->minute);
    // The clock takes the largest size that fits the column (9:41 is far narrower
    // than 23:58); checked once a minute, so the measuring costs nothing.
    static const int sizes[] = {168, 150, 136};
    lv_obj_t *clk = NULL;
    for (int i = 0; i < 3; i++) {
        if (clk) lv_obj_delete(clk);
        clk = a_text(scr, cx_font(true, sizes[i]), T.text, buf, L - 4, 52 + (168 - sizes[i]) * 3 / 5);
        lv_obj_set_style_text_letter_space(clk, -sizes[i] / 28, 0);
        lv_obj_update_layout(clk);
        if (lv_obj_get_width(clk) <= R - T.gap - L) break;
    }
    a_text(scr, T.title, T.text, d->date, L + 6, 262);

    // weather, one quiet line under a hairline
    a_hairline(scr, L + 6, 350, 360);
    lv_obj_t *wx = cx_box(scr);
    lv_obj_set_pos(wx, L + 2, 362);
    cx_weather_icon(wx, 60, d->wx, d->day, T.bg, 0xC9CDD4, T.text);
    snprintf(buf, sizeof buf, "%d°", d->temp);
    a_text(scr, T.large, T.text, buf, L + 76, 366);
    a_text(scr, T.body, T.text, d->wx_text, L + 168, 364);
    snprintf(buf, sizeof buf, s->hi_lo_fmt, d->hi, d->lo);
    a_text(scr, T.caption, T.text2, buf, L + 168, 392);

    // --- right: one surface (music), then rows
    lv_obj_t *m = cx_rect(scr, R, 32, RW, 172, T.surface, T.r_card);
    s_playing = d->playing;
    if (d->playing) {
        lv_obj_t *art = lv_image_create(m);
        lv_image_set_src(art, cx_art(92));
        lv_obj_set_pos(art, 16, 16);
        lv_obj_set_style_radius(art, 14, 0);
        lv_obj_set_style_clip_corner(art, true, 0);
        lv_obj_t *t = a_text(m, T.title, T.text, d->title, 124, 18);
        lv_obj_set_width(t, RW - 124 - 16);
        lv_label_set_long_mode(t, LV_LABEL_LONG_DOT);
        a_text(m, T.caption, T.text2, d->artist, 124, 46);
        // controls
        const int bx = 116, by = 62 + 2;
        lv_obj_t *prev = a_icon_button(m, LV_SYMBOL_PREV, T.tap, false, NULL, NULL);
        lv_obj_set_pos(prev, bx, by);
        lv_obj_t *play = a_icon_button(m, LV_SYMBOL_PAUSE, T.tap, true, on_play, NULL);
        lv_obj_set_style_bg_color(play, lv_color_hex(T.accent), 0);
        s_play_icon = lv_obj_get_child(play, 0);
        lv_obj_set_style_text_color(s_play_icon, lv_color_hex(T.on_accent), 0);
        lv_obj_set_pos(play, bx + T.tap + 4, by);
        lv_obj_t *next = a_icon_button(m, LV_SYMBOL_NEXT, T.tap, false, NULL, NULL);
        lv_obj_set_pos(next, bx + 2 * (T.tap + 4), by);
        // progress
        int pw = RW - 32;
        cx_rect(m, 16, 128, pw, 3, T.surface_hi, 2);
        cx_rect(m, 16, 128, pw * d->pos_s / d->dur_s, 3, T.text, 2);
        cx_fmt_time(buf, sizeof buf, d->pos_s);
        a_text(m, T.caption, T.text2, buf, 16, 140);
        cx_fmt_time(buf, sizeof buf, d->dur_s);
        lv_obj_t *dur = a_text(m, T.caption, T.text2, buf, 0, 140);
        lv_obj_update_layout(dur);
        lv_obj_set_x(dur, RW - 16 - lv_obj_get_width(dur));
    } else {
        lv_obj_t *ph = cx_rect(m, 16, 50, 72, 72, T.surface_hi, 14);
        lv_obj_center(cx_label(ph, T.icon_lg, T.text3, LV_SYMBOL_AUDIO));
        a_text(m, T.title, T.text2, s->nothing_playing, 104, 56);
        lv_obj_t *sub = a_text(m, T.caption, T.text3, s->nothing_sub, 104, 86);
        lv_obj_set_width(sub, RW - 104 - 12);
        lv_label_set_long_mode(sub, LV_LABEL_LONG_WRAP);
    }

    // rows
    char v[8];
    snprintf(v, sizeof v, "%d", d->ev_in_min);
    char cap[48];
    snprintf(cap, sizeof cap, "%s  ·  %s", s->next_event, d->ev_time);
    a_row(scr, R, 212, RW, cap, d->ev_title, v, s->min, true);
    a_hairline(scr, R, 280, RW);
    snprintf(v, sizeof v, "%d", d->bus_min[0]);
    snprintf(buf, sizeof buf, "%s  %s", d->bus_route, d->bus_dest);
    snprintf(cap, sizeof cap, "%s  ·  %s %d, %d", s->next_bus, s->then, d->bus_min[1], d->bus_min[2]);
    a_row(scr, R, 282, RW, cap, buf, v, s->min, false);
    a_hairline(scr, R, 350, RW);
    int n = d->has_gpu ? 3 : 2, mg = 24, mw = (RW - (n - 1) * mg) / n;
    a_metric(scr, R, 360, mw, s->cpu, (int)d->cpu);
    a_metric(scr, R + mw + mg, 360, mw, s->ram, (int)d->ram);
    if (d->has_gpu) a_metric(scr, R + 2 * (mw + mg), 360, mw, s->gpu, (int)d->gpu);

    // --- bottom: pager dots, status, all apps
    lv_obj_t *dots = cx_box(scr);
    lv_obj_set_size(dots, 5 * 40, 48);
    lv_obj_align(dots, LV_ALIGN_TOP_MID, 0, 452 - 24);
    for (int i = 0; i < 5; i++) {
        lv_obj_t *hit = cx_box(dots);  // 40x48 tap target around each dot
        lv_obj_set_size(hit, 40, 48);
        lv_obj_set_pos(hit, i * 40, 0);
        lv_obj_add_flag(hit, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(hit, on_dot, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        s_dots[i] = cx_rect(hit, 0, 0, 8, 8, T.text3, 4);
        lv_obj_set_align(s_dots[i], LV_ALIGN_CENTER);
    }
    set_page(0);
    cx_rect(scr, L + 6, 452 - 4, 8, 8, 0x4CC38A, 4);
    a_text(scr, T.caption, T.text3, s->connected, L + 22, 452 - 11);
    lv_obj_t *apps = cx_rect(scr, CX_W - T.margin - 52, 452 - 26, 52, 52, T.surface, LV_RADIUS_CIRCLE);
    lv_obj_add_flag(apps, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_bg_color(apps, lv_color_hex(T.surface_hi), LV_STATE_PRESSED);
    lv_obj_add_event_cb(apps, on_launcher, LV_EVENT_CLICKED, (void *)1);
    grid_glyph(apps, T.text);

    build_launcher(lv_layer_top(), d);
}
