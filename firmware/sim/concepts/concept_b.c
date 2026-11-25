// Concept B, "Interactive & Playful".
// A bento board: every widget is a tile with its own colour and character
// (cream clock, sky weather, violet music, ring-style PC load, coral agenda,
// mint transit, amber lights). Big rounded corners, chunky numerals, simple
// drawn glyphs (bus, bulbs, bell) instead of generic symbols where it matters.
//
// Navigation: a floating dock of five round, colour-coded buttons at the
// bottom (Home, Music, Lights, Shopping, More). Tiles are also doors: tapping a
// tile opens its app. "More" raises a bottom sheet with every app.
#include <stdio.h>
#include "concepts.h"

// ---------------------------------------------------------------- tokens
typedef struct {
    uint32_t bg, ink, ink2, paper, white, dock;
    uint32_t clock, sky_top, sky_bot, music, system, agenda, transit, lights, lights_off;
    uint32_t ring[3], ring_track;
    int margin, gap, r_tile, r_chip, tap;
    const lv_font_t *hero, *num, *num_sm, *title, *body, *caption, *light_name, *icon, *icon_lg;
} b_tokens_t;
static b_tokens_t T;

static void tokens_init(void)
{
    T = (b_tokens_t){
        .bg = 0x0E0F1D, .ink = 0x17162A, .ink2 = 0x5E5870, .paper = 0xF7F0E4, .white = 0xFFFFFF, .dock = 0x1E1F38,
        .clock = 0xF7F0E4, .sky_top = 0x67B4FF, .sky_bot = 0x3E7EF0, .music = 0x6B4CFF, .system = 0x1E1F38,
        .agenda = 0xFF6F5B, .transit = 0x62E3A6, .lights = 0xFFBB45, .lights_off = 0xF0A22E,
        .ring = {0xFF5C8D, 0x56E39A, 0x4CC6FF}, .ring_track = 0x2C2E50,
        .margin = 16, .gap = 12, .r_tile = 28, .r_chip = 18, .tap = 52,
        .hero = cx_font(true, 96), .num = cx_font(true, 52), .num_sm = cx_font(true, 40),
        .title = cx_font(true, 22), .body = cx_font(false, 19), .caption = cx_font(true, 16), .light_name = cx_font(false, 18),
        .icon = &lv_font_montserrat_24, .icon_lg = &lv_font_montserrat_32,
    };
}

// ---------------------------------------------------------------- components
static lv_obj_t *b_text(lv_obj_t *p, const lv_font_t *f, uint32_t c, const char *s, int x, int y)
{
    lv_obj_t *l = cx_label(p, f, c, s);
    lv_obj_set_pos(l, x, y);
    return l;
}

// A tile: solid colour (or a small static gradient), big radius, pressable.
static lv_obj_t *b_tile(lv_obj_t *p, int x, int y, int w, int h, uint32_t color)
{
    lv_obj_t *t = cx_rect(p, x, y, w, h, color, T.r_tile);
    lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_bg_color(t, lv_color_hex(cx_mix(color, 0x000000, 88)), LV_STATE_PRESSED);
    lv_obj_set_style_transform_scale(t, 248, LV_STATE_PRESSED);  // tiny "squish" while held (prototype only)
    return t;
}

// Clip a label to one line of width w, ending in "..." (needs a fixed height).
static lv_obj_t *b_one_line(lv_obj_t *l, int w)
{
    lv_obj_set_width(l, w);
    lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
    lv_obj_set_height(l, lv_font_get_line_height(lv_obj_get_style_text_font(l, 0)));
    return l;
}

// Small caption with a coloured dot, top-left of a tile.
static lv_obj_t *b_caption(lv_obj_t *tile, const char *s, uint32_t c)
{
    return b_text(tile, T.caption, c, s, 18, 16);
}

// A big number with its unit sitting on the baseline.
static void b_number(lv_obj_t *p, const lv_font_t *f, const char *num, const char *unit, uint32_t c, int x, int y)
{
    lv_obj_t *n = b_text(p, f, c, num, x, y);
    lv_obj_t *u = cx_label(p, T.title, c, unit);
    lv_obj_align_to(u, n, LV_ALIGN_OUT_RIGHT_BOTTOM, 4, -(lv_font_get_line_height(f) / 7));
}

static lv_obj_t *b_round_button(lv_obj_t *p, const char *sym, int size, uint32_t bg, uint32_t fg)
{
    lv_obj_t *b = cx_rect(p, 0, 0, size, size, bg, LV_RADIUS_CIRCLE);
    lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_bg_color(b, lv_color_hex(cx_mix(bg, 0x000000, 80)), LV_STATE_PRESSED);
    lv_obj_center(cx_label(b, T.icon, fg, sym));
    return b;
}

// Drawn glyphs ------------------------------------------------------------------
static void glyph_bus(lv_obj_t *p, int x, int y, uint32_t c, uint32_t hole)
{
    lv_obj_t *g = cx_box(p);
    lv_obj_set_pos(g, x, y);
    lv_obj_set_size(g, 26, 26);
    cx_rect(g, 0, 0, 26, 21, c, 6);
    cx_rect(g, 4, 4, 18, 7, hole, 2);       // windscreen
    cx_rect(g, 3, 19, 6, 6, c, 3);          // wheels
    cx_rect(g, 17, 19, 6, 6, c, 3);
}
static void glyph_bulb(lv_obj_t *p, int x, int y, uint32_t c)
{
    cx_rect(p, x, y, 16, 16, c, LV_RADIUS_CIRCLE);
    cx_rect(p, x + 4, y + 15, 8, 5, c, 2);
}

// ---------------------------------------------------------------- behaviour
static lv_obj_t *s_play_icon, *s_sheet, *s_dock_btn[5];
static bool s_playing;
static int s_dock_sel;
static const uint32_t DOCK_COLOR[5] = {0xF7F0E4, 0x8C72FF, 0xFFBB45, 0x62E3A6, 0xC9CBE0};
static const int DOCK_APP[5] = {0, 1, 3, 6, -1};

static void on_play(lv_event_t *e)
{
    s_playing = !s_playing;
    lv_label_set_text(s_play_icon, s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
}

typedef struct { lv_obj_t *pill, *name; bool on; } light_ui_t;
static light_ui_t s_light[4];
static void light_paint(light_ui_t *l)
{
    lv_obj_set_style_bg_color(l->pill, lv_color_hex(l->on ? T.white : T.lights_off), 0);
    lv_obj_set_style_text_color(l->name, lv_color_hex(l->on ? T.ink : cx_mix(T.ink, T.lights_off, 62)), 0);
}
static lv_obj_t *s_light_caption;
static const cx_str_t *S;
static int s_n_lights;
static void light_caption(void)
{
    int on = 0;
    for (int i = 0; i < s_n_lights; i++) on += s_light[i].on;
    char cnt[16], buf[48];
    snprintf(cnt, sizeof cnt, S->lights_on_fmt, on);
    snprintf(buf, sizeof buf, "%s · %s", S->lights, cnt);
    lv_label_set_text(s_light_caption, buf);
}
static void on_light(lv_event_t *e)
{
    light_ui_t *l = lv_event_get_user_data(e);
    l->on = !l->on;
    light_paint(l);
    light_caption();
}

static void dock_paint(void)
{
    for (int i = 0; i < 5; i++) {
        bool sel = i == s_dock_sel;
        lv_obj_set_style_bg_color(s_dock_btn[i], lv_color_hex(sel ? DOCK_COLOR[i] : T.dock), 0);
        lv_obj_t *ic = lv_obj_get_child(s_dock_btn[i], 0);
        if (lv_obj_check_type(ic, &lv_label_class))
            lv_obj_set_style_text_color(ic, lv_color_hex(sel ? T.ink : DOCK_COLOR[i]), 0);
        else  // the "more" glyph is four dots
            for (uint32_t k = 0; k < lv_obj_get_child_count(ic); k++)
                lv_obj_set_style_bg_color(lv_obj_get_child(ic, k), lv_color_hex(sel ? T.ink : DOCK_COLOR[i]), 0);
    }
}
static void on_dock(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    s_dock_sel = i;
    dock_paint();
    if (DOCK_APP[i] < 0) lv_obj_remove_flag(s_sheet, LV_OBJ_FLAG_HIDDEN);
}
static void on_sheet_close(lv_event_t *e)
{
    lv_obj_add_flag(s_sheet, LV_OBJ_FLAG_HIDDEN);
    s_dock_sel = 0;
    dock_paint();
}

static void build_sheet(lv_obj_t *top, const cx_data_t *d)
{
    static const uint32_t APP_COLOR[10] = {0xF7F0E4, 0x8C72FF, 0x4CC6FF, 0xFFBB45, 0x62E3A6,
                                           0xFF6F5B, 0xFF8FC7, 0xC9CBE0, 0x9BE15D, 0xA4A7C4};
    // Scrim: a solid dark sheet edge rather than a translucent overlay (no alpha blending of the page).
    s_sheet = cx_box(top);
    lv_obj_set_size(s_sheet, CX_W, CX_H);
    lv_obj_add_flag(s_sheet, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    lv_obj_add_event_cb(s_sheet, on_sheet_close, LV_EVENT_CLICKED, NULL);
    lv_obj_t *sh = cx_rect(s_sheet, 0, 96, CX_W, CX_H - 96 + 40, T.dock, 36);
    lv_obj_add_flag(sh, LV_OBJ_FLAG_CLICKABLE);  // taps on the sheet don't close it
    cx_rect(sh, (CX_W - 56) / 2, 10, 56, 6, 0x3A3C64, 3);  // grab handle
    b_text(sh, T.title, T.white, d->s->all_apps, 32, 30);
    const int cols = 5, tw = 140, th = 136, x0 = 32, gx = (CX_W - 2 * x0 - cols * tw) / (cols - 1);
    for (int i = 0; i < 10; i++) {
        lv_obj_t *t = cx_box(sh);
        lv_obj_set_size(t, tw, th);
        lv_obj_set_pos(t, x0 + (i % cols) * (tw + gx), 74 + (i / cols) * th);
        lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_t *c = cx_rect(t, (tw - 76) / 2, 4, 76, 76, APP_COLOR[i], 26);
        lv_obj_center(cx_label(c, T.icon_lg, T.ink, CX_APP_SYM[i]));
        lv_obj_t *l = cx_label(t, T.body, T.white, d->s->apps[i]);
        lv_obj_set_width(l, tw);
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_set_pos(l, 0, 88);
    }
}

// ---------------------------------------------------------------- screen
void concept_b_build(lv_obj_t *scr, const cx_data_t *d)
{
    tokens_init();
    const cx_str_t *s = d->s;
    char buf[64], v[16];
    lv_obj_set_style_bg_color(scr, lv_color_hex(T.bg), 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);

    const int M = T.margin, G = T.gap, Y0 = 14, H0 = 196, Y1 = Y0 + H0 + G, H1 = 168;

    // ---- clock (cream paper, ink type)
    const int CW = 300;
    lv_obj_t *ck = b_tile(scr, M, Y0, CW, H0, T.clock);
    cx_rect(ck, 20, 23, 12, 12, 0xFFB23F, LV_RADIUS_CIRCLE);  // a tiny sun next to the greeting
    b_text(ck, T.title, T.ink2, d->greeting, 40, 16);
    snprintf(buf, sizeof buf, "%d:%02d", d->hour, d->minute);
    lv_obj_t *clk = b_text(ck, T.hero, T.ink, buf, 16, 34);
    lv_obj_set_style_text_letter_space(clk, -3, 0);
    b_text(ck, T.body, T.ink, d->date, 20, 150);

    // ---- weather (sky gradient: one static tile-sized gradient, drawn once)
    const int WX = M + CW + G, WW = 168;
    lv_obj_t *wx = b_tile(scr, WX, Y0, WW, H0, T.sky_top);
    lv_obj_set_style_bg_grad_color(wx, lv_color_hex(T.sky_bot), 0);
    lv_obj_set_style_bg_grad_dir(wx, LV_GRAD_DIR_VER, 0);
    lv_obj_t *ic = cx_box(wx);
    lv_obj_set_pos(ic, WW - 18 - 64, 14);
    cx_weather_icon(ic, 64, d->wx, d->day, T.sky_top, T.white, T.white);
    snprintf(buf, sizeof buf, "%d°", d->temp);
    b_text(wx, T.num, T.white, buf, 16, 82);
    b_text(wx, T.title, T.white, d->wx_text, 18, 16);
    snprintf(buf, sizeof buf, s->hi_lo_fmt, d->hi, d->lo);
    lv_obj_t *hl = b_text(wx, T.caption, 0xE4F0FF, buf, 18, 158);
    (void)hl;

    // ---- music (violet)
    const int MX = WX + WW + G, MW = CX_W - M - MX;
    lv_obj_t *mu = b_tile(scr, MX, Y0, MW, H0, T.music);
    s_playing = d->playing;
    if (d->playing) {
        lv_obj_t *art = lv_image_create(mu);
        lv_image_set_src(art, cx_art(84));
        lv_obj_set_pos(art, 16, 16);
        lv_obj_set_style_radius(art, 18, 0);
        lv_obj_set_style_clip_corner(art, true, 0);
        b_one_line(b_text(mu, T.title, T.white, d->title, 114, 20), MW - 114 - 16);
        b_text(mu, T.body, 0xD6CCFF, d->artist, 114, 50);
        cx_rect(mu, 114, 86, MW - 130, 6, 0x5236D9, 3);
        cx_rect(mu, 114, 86, (MW - 130) * d->pos_s / d->dur_s, 6, T.white, 3);
        lv_obj_t *row = cx_box(mu);
        lv_obj_set_size(row, MW - 32, 60);
        lv_obj_set_pos(row, 16, 120);
        lv_obj_set_flex_flow(row, LV_FLEX_FLOW_ROW);
        lv_obj_set_flex_align(row, LV_FLEX_ALIGN_SPACE_EVENLY, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        b_round_button(row, LV_SYMBOL_PREV, T.tap, 0x5A3BF0, T.white);
        lv_obj_t *play = b_round_button(row, LV_SYMBOL_PAUSE, 60, T.white, T.music);
        s_play_icon = lv_obj_get_child(play, 0);
        lv_obj_add_event_cb(play, on_play, LV_EVENT_CLICKED, NULL);
        b_round_button(row, LV_SYMBOL_NEXT, T.tap, 0x5A3BF0, T.white);
    } else {
        lv_obj_t *ph = cx_rect(mu, 16, 16, 84, 84, 0x5A3BF0, 18);
        lv_obj_center(cx_label(ph, T.icon_lg, 0xB9A8FF, LV_SYMBOL_AUDIO));
        b_one_line(b_text(mu, T.title, T.white, s->nothing_playing, 18, 112), MW - 36);
        lv_obj_t *sub = b_text(mu, T.body, 0xD6CCFF, s->nothing_sub, 18, 140);
        lv_obj_set_width(sub, MW - 36);
    }

    // ---- PC load as activity rings
    const int SW = 188;
    lv_obj_t *sy = b_tile(scr, M, Y1, SW, H1, T.system);
    const float val[3] = {d->cpu, d->ram, d->gpu};
    const char *nm[3] = {s->cpu, s->ram, s->gpu};
    int n = d->has_gpu ? 3 : 2, ring = 104, rw = 11;
    for (int i = 0; i < n; i++) {
        int sz = ring - i * 2 * (rw + 3);
        lv_obj_t *a = cx_arc(sy, sz, rw, T.ring_track, T.ring[i], 0, 360, (int)val[i]);
        lv_arc_set_rotation(a, 270);
        lv_obj_set_pos(a, 14 + (ring - sz) / 2, (H1 - ring) / 2 + (ring - sz) / 2);
    }
    int ly = (H1 - n * 46) / 2 + 2;
    for (int i = 0; i < n; i++) {
        snprintf(v, sizeof v, "%d%%", (int)val[i]);
        b_text(sy, T.title, T.ring[i], v, 130, ly + i * 46);
        b_text(sy, T.caption, 0x9EA0C4, nm[i], 130, ly + i * 46 + 24);
    }

    // ---- agenda (coral)
    const int AW = 152, AX = M + SW + G;
    lv_obj_t *ag = b_tile(scr, AX, Y1, AW, H1, T.agenda);
    snprintf(buf, sizeof buf, "%s · %s", s->next_event, d->ev_time);
    b_caption(ag, buf, 0xFFE3DC);
    snprintf(v, sizeof v, "%d", d->ev_in_min);
    b_number(ag, T.num, v, s->min, T.white, 16, 40);
    lv_obj_t *et = b_text(ag, T.body, T.white, d->ev_title, 18, 108);  // up to two lines
    lv_obj_set_size(et, AW - 30, 2 * lv_font_get_line_height(T.body));
    lv_label_set_long_mode(et, LV_LABEL_LONG_DOT);

    // ---- transit (mint, ink type)
    const int TX = AX + AW + G, TW = 160;
    lv_obj_t *tr = b_tile(scr, TX, Y1, TW, H1, T.transit);
    glyph_bus(tr, 16, 14, T.ink, T.transit);
    lv_obj_t *route = cx_rect(tr, 50, 14, 40, 26, T.ink, 8);
    lv_obj_center(cx_label(route, T.caption, T.transit, d->bus_route));
    snprintf(v, sizeof v, "%d", d->bus_min[0]);
    b_number(tr, T.num, v, s->min, T.ink, 16, 40);
    b_one_line(b_text(tr, T.body, T.ink, d->bus_dest, 18, 108), TW - 30);
    snprintf(buf, sizeof buf, "%s %d, %d", s->then, d->bus_min[1], d->bus_min[2]);
    b_text(tr, T.caption, 0x2A6B4E, buf, 18, 136);

    // ---- lights (amber), 2x2 toggles
    const int LX = TX + TW + G, LW = CX_W - M - LX;
    lv_obj_t *li = b_tile(scr, LX, Y1, LW, H1, T.lights);
    lv_obj_remove_flag(li, LV_OBJ_FLAG_CLICKABLE);  // the toggles are the targets here
    S = s;
    s_n_lights = d->n_lights < 4 ? d->n_lights : 4;
    s_light_caption = b_caption(li, "", 0x6B4A10);
    glyph_bulb(li, LW - 34, 14, T.white);
    const int lp = 14, lg = 6, pw = (LW - lp * 2 - lg) / 2, ph = 52;
    for (int i = 0; i < 4 && i < d->n_lights; i++) {
        light_ui_t *l = &s_light[i];
        l->on = d->lights[i].on;
        l->pill = cx_rect(li, lp + (i % 2) * (pw + lg), 46 + (i / 2) * (ph + lg), pw, ph, T.white, 16);
        lv_obj_add_flag(l->pill, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(l->pill, on_light, LV_EVENT_CLICKED, l);
        l->name = b_one_line(b_text(l->pill, T.light_name, T.ink, d->lights[i].name, 4, 14), pw - 8);
        lv_obj_set_style_text_align(l->name, LV_TEXT_ALIGN_CENTER, 0);
        light_paint(l);
    }
    light_caption();

    // ---- dock
    const int DB = 56, DG = 14, DW = 5 * DB + 4 * DG + 2 * 8, DY = Y1 + H1 + 12;
    lv_obj_t *dock = cx_rect(scr, (CX_W - DW) / 2, DY, DW, DB + 16, T.dock, LV_RADIUS_CIRCLE);
    static const char *const DOCK_SYM[4] = {LV_SYMBOL_HOME, LV_SYMBOL_AUDIO, LV_SYMBOL_POWER, LV_SYMBOL_LIST};
    for (int i = 0; i < 5; i++) {
        lv_obj_t *b = cx_rect(dock, 8 + i * (DB + DG), 8, DB, DB, T.dock, LV_RADIUS_CIRCLE);
        lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(b, on_dock, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        if (i < 4) lv_obj_center(cx_label(b, T.icon, DOCK_COLOR[i], DOCK_SYM[i]));
        else {
            lv_obj_t *g = cx_box(b);
            lv_obj_set_size(g, 20, 20);
            lv_obj_center(g);
            for (int k = 0; k < 4; k++) cx_rect(g, (k % 2) * 12, (k / 2) * 12, 8, 8, DOCK_COLOR[4], 4);
        }
        s_dock_btn[i] = b;
    }
    s_dock_sel = 0;
    dock_paint();
    // connection status, left of the dock
    cx_rect(scr, M + 6, DY + 32, 10, 10, 0x56E39A, 5);
    b_text(scr, T.body, 0x9EA0C4, s->connected, M + 24, DY + 25);

    build_sheet(lv_layer_top(), d);
}
