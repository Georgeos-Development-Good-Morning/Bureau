// Concept C, "Futuristic Command Center".
// Dense instrument panels on near-black: arc gauges, sparklines, a bus
// timeline, segmented countdown. The accent is live: it runs cyan when the PC
// is idle and shifts amber/red with load (gauges, the System panel's edge and
// header tick all follow it). Thin 1 px edges, small radii, tracked capitals.
//
// Navigation: a top mode bar (Overview, System, Media, Home, Transit) that
// stays on every screen, plus a grid button at the far right for the rest
// (Shopping, Agenda, GitHub, Shortcuts, Settings) as a command palette.
#include <stdio.h>
#include <string.h>
#include "concepts.h"

// ---------------------------------------------------------------- tokens
typedef struct {
    uint32_t bg, panel, edge, grid, text, text2, text3;
    uint32_t cyan, magenta, violet, amber, red, green;
    int margin, gap, r_panel, r_ctrl, bar_h, tap;
    const lv_font_t *clock, *big, *mid, *title, *body, *label, *icon, *icon_lg;
} c_tokens_t;
static c_tokens_t T;

static void tokens_init(void)
{
    T = (c_tokens_t){
        .bg = 0x04070C, .panel = 0x0A1119, .edge = 0x18283A, .grid = 0x122030,
        .text = 0xE4F0FA, .text2 = 0x8098AE, .text3 = 0x4A5E72,
        .cyan = 0x2EE6FF, .magenta = 0xFF3EA5, .violet = 0x9B7BFF, .amber = 0xFFB02E, .red = 0xFF4D5E, .green = 0x38F59A,
        .margin = 12, .gap = 8, .r_panel = 10, .r_ctrl = 8, .bar_h = 56, .tap = 48,
        .clock = cx_font(true, 74), .big = cx_font(true, 36), .mid = cx_font(true, 26), .title = cx_font(true, 20),
        .body = cx_font(false, 18), .label = cx_font(true, 15),
        .icon = &lv_font_montserrat_24, .icon_lg = &lv_font_montserrat_32,
    };
}

// The live accent: calm cyan, amber over 80 %, red over 92 %.
static uint32_t c_load_color(float pct) { return pct >= 92 ? T.red : pct >= 80 ? T.amber : T.cyan; }

// ---------------------------------------------------------------- components
static lv_obj_t *c_text(lv_obj_t *p, const lv_font_t *f, uint32_t c, const char *s, int x, int y)
{
    lv_obj_t *l = cx_label(p, f, c, s);
    lv_obj_set_pos(l, x, y);
    return l;
}

// Upper-cases ASCII and the UTF-8 Latin-1 lowercase letters French needs
// (é è ê à ç ô û ... are 0xC3 0xA0-0xBE; their capitals are 0x20 lower).
static void c_upper(char *dst, int n, const char *src)
{
    int i = 0;
    for (; src[i] && i < n - 1; i++) {
        unsigned char ch = src[i], nx = src[i + 1];
        dst[i] = (ch >= 'a' && ch <= 'z') ? ch - 32 : ch;
        if (ch == 0xC3 && nx >= 0xA0 && nx <= 0xBE && nx != 0xB7 && i < n - 2) { dst[i + 1] = nx - 0x20; i++; }
    }
    dst[i] = 0;
}

// Tracked capitals ("SYSTEM"), the panel heading style.
static lv_obj_t *c_label(lv_obj_t *p, uint32_t c, const char *s, int x, int y)
{
    char up[64];
    c_upper(up, sizeof up, s);
    lv_obj_t *l = c_text(p, T.label, c, up, x, y);
    lv_obj_set_style_text_letter_space(l, 1, 0);
    return l;
}

// A big number + small unit whose right edge sits at right_x (baselines matched).
static void c_value_unit(lv_obj_t *p, const lv_font_t *f, const char *num, const char *unit, uint32_t c, int right_x, int y)
{
    int uw = lv_text_get_width(unit, strlen(unit), T.body, 0), nw = lv_text_get_width(num, strlen(num), f, 0);
    lv_obj_t *n = c_text(p, f, c, num, right_x - uw - 4 - nw, y);
    lv_obj_t *u = cx_label(p, T.body, c, unit);
    lv_obj_align_to(u, n, LV_ALIGN_OUT_RIGHT_BOTTOM, 4, -6);
}

static lv_obj_t *c_right(lv_obj_t *l, int right_x)
{
    lv_obj_update_layout(l);
    lv_obj_set_x(l, right_x - lv_obj_get_width(l));
    return l;
}

// An instrument panel: dark fill, 1 px edge, accent tick + heading top-left.
static lv_obj_t *c_panel(lv_obj_t *p, int x, int y, int w, int h, const char *title, uint32_t accent)
{
    lv_obj_t *o = cx_rect(p, x, y, w, h, T.panel, T.r_panel);
    lv_obj_set_style_border_width(o, 1, 0);
    lv_obj_set_style_border_color(o, lv_color_hex(T.edge), 0);
    if (title) {
        cx_rect(o, 0, 14, 3, 14, accent, 0);
        c_label(o, T.text2, title, 14, 12);
    }
    return o;
}

// A 270-degree gauge with the value inside and a caption under it.
static void c_gauge(lv_obj_t *p, int x, int y, int size, const char *name, float pct, const char *sub, uint32_t color)
{
    lv_obj_t *a = cx_arc(p, size, 7, T.grid, color, 135, 45, (int)pct);
    lv_obj_set_style_arc_rounded(a, false, LV_PART_MAIN);
    lv_obj_set_pos(a, x, y);
    char v[8];
    snprintf(v, sizeof v, "%d", (int)pct);
    lv_obj_t *n = cx_label(a, T.mid, T.text, v);
    lv_obj_align(n, LV_ALIGN_CENTER, -4, -2);
    lv_obj_t *u = cx_label(a, T.label, T.text2, "%");
    lv_obj_align_to(u, n, LV_ALIGN_OUT_RIGHT_BOTTOM, 1, -4);
    lv_obj_t *l = c_label(p, color, name, 0, y + size - 8);
    lv_obj_update_layout(l);
    lv_obj_set_x(l, x + (size - lv_obj_get_width(l)) / 2);
    if (sub) {
        lv_obj_t *s = c_text(p, T.body, T.text2, sub, 0, y + size + 10);
        lv_obj_update_layout(s);
        lv_obj_set_x(s, x + (size - lv_obj_get_width(s)) / 2);
    }
}

static lv_obj_t *c_chart(lv_obj_t *p, int x, int y, int w, int h, int points, int lo, int hi)
{
    lv_obj_t *c = lv_chart_create(p);
    lv_obj_set_pos(c, x, y);
    lv_obj_set_size(c, w, h);
    lv_chart_set_type(c, LV_CHART_TYPE_LINE);
    lv_chart_set_point_count(c, points);
    lv_chart_set_range(c, LV_CHART_AXIS_PRIMARY_Y, lo, hi);
    lv_chart_set_div_line_count(c, 3, 0);
    lv_obj_set_style_bg_opa(c, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(c, 0, 0);
    lv_obj_set_style_pad_all(c, 0, 0);
    lv_obj_set_style_line_color(c, lv_color_hex(T.grid), LV_PART_MAIN);
    lv_obj_set_style_line_width(c, 1, LV_PART_MAIN);
    lv_obj_set_style_size(c, 0, 0, LV_PART_INDICATOR);  // no dots on the line
    lv_obj_set_style_line_width(c, 2, LV_PART_ITEMS);
    lv_obj_remove_flag(c, LV_OBJ_FLAG_CLICKABLE);
    return c;
}
static void c_series(lv_obj_t *chart, uint32_t color, const float *v, int n)
{
    lv_chart_series_t *s = lv_chart_add_series(chart, lv_color_hex(color), LV_CHART_AXIS_PRIMARY_Y);
    for (int i = 0; i < n; i++) lv_chart_set_next_value(chart, s, (int32_t)v[i]);
}

static lv_obj_t *c_button(lv_obj_t *p, const char *sym, int w, int h, uint32_t fg, uint32_t edge)
{
    lv_obj_t *b = cx_rect(p, 0, 0, w, h, T.panel, T.r_ctrl);
    lv_obj_set_style_border_width(b, 1, 0);
    lv_obj_set_style_border_color(b, lv_color_hex(edge), 0);
    lv_obj_set_style_bg_color(b, lv_color_hex(cx_mix(edge, T.panel, 35)), LV_STATE_PRESSED);
    lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_center(cx_label(b, T.icon, fg, sym));
    return b;
}

// ---------------------------------------------------------------- behaviour
static lv_obj_t *s_play, *s_palette, *s_tabs[5], *s_tab_line;
static bool s_playing;
typedef struct { lv_obj_t *btn, *bar, *name, *val; bool on; int level; } c_light_ui_t;
static c_light_ui_t s_li[4];
static const cx_str_t *S;

static void on_play(lv_event_t *e)
{
    s_playing = !s_playing;
    lv_label_set_text(lv_obj_get_child(s_play, 0), s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
}
static void light_paint(c_light_ui_t *l)
{
    lv_obj_set_style_border_color(l->btn, lv_color_hex(l->on ? cx_mix(T.cyan, T.panel, 60) : T.edge), 0);
    lv_obj_set_style_bg_color(l->btn, lv_color_hex(l->on ? cx_mix(T.cyan, T.panel, 10) : T.panel), 0);
    lv_obj_set_style_bg_color(l->bar, lv_color_hex(l->on ? T.cyan : T.text3), 0);
    lv_obj_set_style_text_color(l->name, lv_color_hex(l->on ? T.text : T.text2), 0);
    char v[24];
    if (!l->on) snprintf(v, sizeof v, "%s", S->off);
    else if (l->level >= 0) snprintf(v, sizeof v, "%d%%", l->level);
    else snprintf(v, sizeof v, "%s", S->on);
    char up[24];
    c_upper(up, sizeof up, v);
    lv_label_set_text(l->val, up);
    lv_obj_set_style_text_color(l->val, lv_color_hex(l->on ? T.cyan : T.text3), 0);
}
static void on_light(lv_event_t *e)
{
    c_light_ui_t *l = lv_event_get_user_data(e);
    l->on = !l->on;
    light_paint(l);
}
static void select_tab(int i)
{
    for (int k = 0; k < 5; k++)
        lv_obj_set_style_text_color(lv_obj_get_child(s_tabs[k], 0), lv_color_hex(k == i ? T.text : T.text2), 0);
    lv_obj_update_layout(s_tabs[i]);
    lv_obj_set_pos(s_tab_line, lv_obj_get_x(s_tabs[i]) + 12, T.bar_h - 3);
    lv_obj_set_width(s_tab_line, lv_obj_get_width(s_tabs[i]) - 24);
}
static void on_tab(lv_event_t *e) { select_tab((int)(intptr_t)lv_event_get_user_data(e)); }
static void on_palette(lv_event_t *e)
{
    if (lv_event_get_user_data(e)) lv_obj_remove_flag(s_palette, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(s_palette, LV_OBJ_FLAG_HIDDEN);
}

static void build_palette(lv_obj_t *top, const cx_data_t *d)
{
    s_palette = cx_rect(top, 0, 0, CX_W, CX_H, T.bg, 0);
    lv_obj_add_flag(s_palette, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    cx_rect(s_palette, 16, 22, 3, 18, T.cyan, 0);
    c_label(s_palette, T.text, d->s->all_apps, 28, 22);
    lv_obj_t *x = c_button(s_palette, LV_SYMBOL_CLOSE, 56, T.tap, T.text, T.edge);
    lv_obj_set_pos(x, CX_W - 12 - 56, 6);
    lv_obj_add_event_cb(x, on_palette, LV_EVENT_CLICKED, NULL);
    const int cols = 5, x0 = 12, gw = (CX_W - 2 * x0 - (cols - 1) * 8) / cols, gh = 196;
    for (int i = 0; i < 10; i++) {
        bool mode = i < 5;  // the first five are also in the mode bar
        int app = i;
        lv_obj_t *t = c_panel(s_palette, x0 + (i % cols) * (gw + 8), 66 + (i / cols) * (gh + 8), gw, gh, NULL, 0);
        lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_style_bg_color(t, lv_color_hex(T.grid), LV_STATE_PRESSED);
        char idx[4];
        snprintf(idx, sizeof idx, "%02d", i + 1);
        c_label(t, mode ? T.cyan : T.text3, idx, 14, 12);
        lv_obj_t *ic = cx_label(t, T.icon_lg, mode ? T.cyan : T.text, CX_APP_SYM[app]);
        lv_obj_align(ic, LV_ALIGN_CENTER, 0, -14);
        lv_obj_t *l = cx_label(t, T.title, T.text, d->s->apps[app]);
        lv_obj_align(l, LV_ALIGN_BOTTOM_MID, 0, -18);
    }
}

// ---------------------------------------------------------------- screen
void concept_c_build(lv_obj_t *scr, const cx_data_t *d)
{
    tokens_init();
    const cx_str_t *s = S = d->s;
    char buf[64], v[16];
    lv_obj_set_style_bg_color(scr, lv_color_hex(T.bg), 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);

    // ---- top mode bar
    cx_rect(scr, 0, T.bar_h - 1, CX_W, 1, T.edge, 0);
    const char *modes[5] = {s->overview, s->system, s->media, s->house, s->apps[4]};
    int tx = 4;
    for (int i = 0; i < 5; i++) {
        lv_obj_t *t = cx_box(scr);
        lv_obj_set_size(t, LV_SIZE_CONTENT, T.bar_h - 4);
        lv_obj_set_style_pad_hor(t, 12, 0);
        lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(t, on_tab, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        lv_obj_t *l = c_label(t, T.text2, modes[i], 0, 0);
        lv_obj_set_align(l, LV_ALIGN_LEFT_MID);
        lv_obj_set_pos(t, tx, 0);
        lv_obj_update_layout(t);
        tx += lv_obj_get_width(t);
        s_tabs[i] = t;
    }
    s_tab_line = cx_rect(scr, 0, T.bar_h - 3, 10, 3, T.cyan, 1);
    select_tab(0);
    lv_obj_t *grid = c_button(scr, "", 56, T.tap - 4, T.text, T.edge);
    lv_obj_set_pos(grid, CX_W - T.margin - 56, 4);
    lv_obj_add_event_cb(grid, on_palette, LV_EVENT_CLICKED, (void *)1);
    lv_obj_t *gg = cx_box(grid);
    lv_obj_set_size(gg, 20, 20);
    lv_obj_center(gg);
    for (int k = 0; k < 9; k++) cx_rect(gg, (k % 3) * 8, (k / 3) * 8, 4, 4, k == 4 ? T.cyan : T.text, 1);
    // link status, between the modes and the grid button
    lv_obj_t *lk = c_label(scr, T.green, s->connected, 0, 20);
    c_right(lk, CX_W - T.margin - 56 - 14);
    cx_rect(scr, lv_obj_get_x(lk) - 14, 25, 8, 8, T.green, 4);

    const int Y = T.bar_h + 8, BOT = CX_H - T.margin;
    const int C0 = T.margin, W0 = 250, C1 = C0 + W0 + T.gap, W1 = 252, C2 = C1 + W1 + T.gap, W2 = CX_W - T.margin - C2;

    // ---- clock
    lv_obj_t *ck = c_panel(scr, C0, Y, W0, 168, d->greeting, T.cyan);
    snprintf(buf, sizeof buf, "%02d:%02d", d->hour, d->minute);
    lv_obj_t *clk = c_text(ck, T.clock, T.text, buf, 10, 36);
    lv_obj_set_style_text_letter_space(clk, -2, 0);
    snprintf(v, sizeof v, "%02d", d->second);
    lv_obj_t *sec = cx_label(ck, T.title, T.cyan, v);
    lv_obj_align_to(sec, clk, LV_ALIGN_OUT_RIGHT_BOTTOM, 6, -16);
    c_text(ck, T.body, T.text2, d->date, 14, 128);

    // ---- weather + 8 h trend
    const int WY = Y + 168 + T.gap, WH = 112;
    lv_obj_t *wp = c_panel(scr, C0, WY, W0, WH, s->weather, T.cyan);
    lv_obj_t *ic = cx_box(wp);
    lv_obj_set_pos(ic, 10, 40);
    cx_weather_icon(ic, 52, d->wx, d->day, T.panel, 0xB8C7D6, T.text);
    snprintf(buf, sizeof buf, "%d°", d->temp);
    c_text(wp, T.big, T.text, buf, 68, 40);
    lv_obj_t *wt = c_text(wp, T.body, T.text2, d->wx_text, 70, 82);
    (void)wt;
    snprintf(buf, sizeof buf, s->hi_lo_fmt, d->hi, d->lo);
    c_right(c_text(wp, T.label, T.text2, buf, 0, 12), W0 - 12);
    float hourly[8];
    for (int i = 0; i < 8; i++) hourly[i] = d->hourly[i];
    lv_obj_t *wc = c_chart(wp, 150, 46, W0 - 150 - 14, 48, 8, -8, 4);
    lv_chart_set_div_line_count(wc, 2, 0);
    c_series(wc, T.cyan, hourly, 8);

    // ---- transit: big ETA + a 0-30 min timeline with every departure on it
    const int TY = WY + WH + T.gap, TH = BOT - TY;
    snprintf(buf, sizeof buf, "%s %s", s->next_bus, d->bus_route);
    lv_obj_t *tp = c_panel(scr, C0, TY, W0, TH, buf, T.green);
    snprintf(v, sizeof v, "%d", d->bus_min[0]);
    lv_obj_t *eta = c_text(tp, T.big, T.green, v, 14, 34);
    lv_obj_t *mn = cx_label(tp, T.body, T.green, s->min);
    lv_obj_align_to(mn, eta, LV_ALIGN_OUT_RIGHT_BOTTOM, 4, -6);
    lv_obj_t *dst = c_text(tp, T.body, T.text, d->bus_dest, 0, 44);
    c_right(dst, W0 - 14);
    const int lx = 14, lw = W0 - 28, ly = TH - 22;
    cx_rect(tp, lx, ly, lw, 2, T.grid, 1);
    for (int i = 0; i < 3; i++) {
        int px = lx + lw * d->bus_min[i] / 30;
        cx_rect(tp, px - 1, ly - 7, 3, 16, i == 0 ? T.green : T.text2, 1);
    }
    for (int m = 0; m <= 30; m += 10) cx_rect(tp, lx + lw * m / 30, ly + 4, 1, 5, T.text3, 0);

    // ---- system: three gauges, history, accent follows the load
    float peak = d->cpu > d->ram ? d->cpu : d->ram;
    if (d->has_gpu && d->gpu > peak) peak = d->gpu;
    uint32_t acc = c_load_color(peak);
    const int SH = 262;
    lv_obj_t *sp = c_panel(scr, C1, Y, W1, SH, s->system, acc);
    lv_obj_set_style_border_color(sp, lv_color_hex(cx_mix(acc, T.edge, 30)), 0);  // dynamic edge light
    // header status follows the same live accent; a missing GPU is stated, not hidden
    snprintf(buf, sizeof buf, "%s", peak >= 80 ? s->high_load : d->has_gpu ? s->nominal : s->no_gpu);
    c_right(c_label(sp, peak >= 80 ? acc : T.text2, buf, 0, 12), W1 - 12);
    const int gs = 72, gx0 = 14, gstep = (W1 - 28 - gs) / 2;
    snprintf(v, sizeof v, "%.1f GB", d->ram_used_gb);
    char t1[12], t3[12];
    snprintf(t1, sizeof t1, "%d°C", d->cpu_temp);
    c_gauge(sp, gx0, 42, gs, s->cpu, d->cpu, t1, c_load_color(d->cpu));
    c_gauge(sp, gx0 + gstep, 42, gs, s->ram, d->ram, v, d->ram >= 80 ? c_load_color(d->ram) : T.violet);
    if (d->has_gpu) {
        snprintf(t3, sizeof t3, "%d°C", d->gpu_temp);
        c_gauge(sp, gx0 + 2 * gstep, 42, gs, s->gpu, d->gpu, t3, d->gpu >= 80 ? c_load_color(d->gpu) : T.magenta);
    } else {  // the slot is reused, not left empty
        c_gauge(sp, gx0 + 2 * gstep, 42, gs, s->disk, d->disk, "412 GB", T.text2);
    }
    lv_obj_t *ch = c_chart(sp, 14, 172, W1 - 28, 76, CX_HIST, 0, 100);
    c_series(ch, d->has_gpu ? T.magenta : T.violet, d->has_gpu ? d->gpu_hist : d->ram_hist, CX_HIST);
    c_series(ch, c_load_color(d->cpu), d->cpu_hist, CX_HIST);

    // ---- next event: countdown + an hour of segments
    const int EY = Y + SH + T.gap, EH = BOT - EY;
    snprintf(buf, sizeof buf, "%s · %s", s->next_event, d->ev_time);
    lv_obj_t *ep = c_panel(scr, C1, EY, W1, EH, buf, T.amber);
    lv_obj_t *et = c_text(ep, T.title, T.text, d->ev_title, 14, 36);  // up to two lines
    lv_obj_set_size(et, W1 - 28 - 100, 2 * lv_font_get_line_height(T.title));
    lv_label_set_long_mode(et, LV_LABEL_LONG_DOT);
    snprintf(v, sizeof v, "%d", d->ev_in_min);
    c_value_unit(ep, T.big, v, s->min, T.amber, W1 - 14, 32);
    const int segs = 12, sw = (W1 - 28 - (segs - 1) * 4) / segs, filled = (60 - d->ev_in_min) * segs / 60;
    for (int i = 0; i < segs; i++)
        cx_rect(ep, 14 + i * (sw + 4), EH - 20, sw, 8, i < filled ? T.amber : T.grid, 2);

    // ---- media
    const int MH = 196;
    lv_obj_t *mp = c_panel(scr, C2, Y, W2, MH, s->now_playing, T.magenta);
    s_playing = d->playing;
    if (d->playing) {
        lv_obj_t *art = lv_image_create(mp);
        lv_image_set_src(art, cx_art(76));
        lv_obj_set_pos(art, 14, 40);
        lv_obj_set_style_radius(art, 6, 0);
        lv_obj_set_style_clip_corner(art, true, 0);
        lv_obj_t *t = c_text(mp, T.title, T.text, d->title, 102, 42);
        lv_obj_set_width(t, W2 - 102 - 12);
        lv_label_set_long_mode(t, LV_LABEL_LONG_DOT);
        lv_obj_set_height(t, lv_font_get_line_height(T.title));
        c_text(mp, T.body, T.text2, d->artist, 102, 68);
        // a static spectrum (the firmware animates its equaliser the same way: small bars)
        static const int spec[12] = {10, 18, 26, 20, 14, 22, 28, 16, 12, 20, 8, 14};
        for (int i = 0; i < 12; i++) cx_rect(mp, 102 + i * 9, 116 - spec[i], 5, spec[i], i < 7 ? T.magenta : cx_mix(T.magenta, T.panel, 45), 1);
        char a[8], b[8];
        cx_fmt_time(a, sizeof a, d->pos_s);
        cx_fmt_time(b, sizeof b, d->dur_s);
        snprintf(buf, sizeof buf, "%s / %s", a, b);
        c_right(c_label(mp, T.text2, buf, 0, 12), W2 - 12);
        cx_rect(mp, 14, 126, W2 - 28, 2, T.grid, 1);
        cx_rect(mp, 14, 126, (W2 - 28) * d->pos_s / d->dur_s, 2, T.magenta, 1);
        const int bw = (W2 - 28 - 16) / 3;
        lv_obj_t *pv = c_button(mp, LV_SYMBOL_PREV, bw, 50, T.text, T.edge);
        lv_obj_set_pos(pv, 14, 136);
        s_play = c_button(mp, LV_SYMBOL_PAUSE, bw, 50, T.magenta, T.magenta);
        lv_obj_set_pos(s_play, 14 + bw + 8, 136);
        lv_obj_add_event_cb(s_play, on_play, LV_EVENT_CLICKED, NULL);
        lv_obj_t *nx = c_button(mp, LV_SYMBOL_NEXT, bw, 50, T.text, T.edge);
        lv_obj_set_pos(nx, 14 + 2 * (bw + 8), 136);
    } else {
        lv_obj_t *ph = cx_rect(mp, 14, 40, 76, 76, T.grid, 6);
        lv_obj_center(cx_label(ph, T.icon_lg, T.text3, LV_SYMBOL_AUDIO));
        c_text(mp, T.body, T.text, s->nothing_playing, 102, 44);
        lv_obj_t *sub = c_text(mp, T.body, T.text3, s->nothing_sub, 102, 72);
        lv_obj_set_width(sub, W2 - 102 - 12);
        cx_rect(mp, 14, 140, W2 - 28, 2, T.grid, 1);  // the flat line where the progress would be
    }

    // ---- lights
    const int LY = Y + MH + T.gap, LH = BOT - LY;
    int on = 0;
    for (int i = 0; i < d->n_lights; i++) on += d->lights[i].on;
    lv_obj_t *lp = c_panel(scr, C2, LY, W2, LH, s->lights, T.cyan);
    snprintf(buf, sizeof buf, "%d / %d", on, d->n_lights);
    c_right(c_label(lp, T.text2, buf, 0, 12), W2 - 12);
    const int bw = (W2 - 28 - 8) / 2, bh = (LH - 44 - 12 - 8) / 2;
    for (int i = 0; i < 4 && i < d->n_lights; i++) {
        c_light_ui_t *l = &s_li[i];
        l->on = d->lights[i].on;
        l->level = d->lights[i].level;
        l->btn = cx_rect(lp, 14 + (i % 2) * (bw + 8), 44 + (i / 2) * (bh + 8), bw, bh, T.panel, T.r_ctrl);
        lv_obj_set_style_border_width(l->btn, 1, 0);
        lv_obj_add_flag(l->btn, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(l->btn, on_light, LV_EVENT_CLICKED, l);
        l->bar = cx_rect(l->btn, 8, 10, 3, bh - 20, T.cyan, 1);
        l->name = c_text(l->btn, T.body, T.text, d->lights[i].name, 18, 8);
        lv_obj_set_width(l->name, bw - 22);
        lv_label_set_long_mode(l->name, LV_LABEL_LONG_DOT);
        lv_obj_set_height(l->name, lv_font_get_line_height(T.body));
        l->val = c_text(l->btn, T.label, T.cyan, "", 18, bh - 26);
        lv_obj_set_style_text_letter_space(l->val, 1, 0);
        light_paint(l);
    }

    build_palette(lv_layer_top(), d);
}
