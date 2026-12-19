// Shared components. See ui_comp.h for the rules they follow.
#include "ui_comp.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

#include "ui_internal.h"

// ---- primitives -----------------------------------------------------------------------------
lv_obj_t *ui_box(lv_obj_t *parent)
{
    lv_obj_t *b = lv_obj_create(parent);
    lv_obj_remove_style_all(b);
    // Decoration never takes a tap: only what asks for LV_OBJ_FLAG_CLICKABLE does.
    lv_obj_remove_flag(b, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICK_FOCUSABLE | LV_OBJ_FLAG_CLICKABLE);
    return b;
}

lv_obj_t *ui_hbox(lv_obj_t *parent, int gap)
{
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_flex_flow(b, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(b, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(b, gap, 0);
    return b;
}

lv_obj_t *ui_vbox(lv_obj_t *parent, int gap)
{
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_flex_flow(b, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(b, gap, 0);
    return b;
}

lv_obj_t *ui_rect(lv_obj_t *parent, int x, int y, int w, int h, uint32_t color, int radius)
{
    lv_obj_t *o = ui_box(parent);
    lv_obj_set_pos(o, x, y);
    lv_obj_set_size(o, w, h);
    lv_obj_set_style_radius(o, radius, 0);
    lv_obj_set_style_bg_opa(o, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(o, UI_HEX(color), 0);
    return o;
}

lv_obj_t *ui_dot(lv_obj_t *parent, int size, uint32_t color)
{
    return ui_rect(parent, 0, 0, size, size, color, UI_R_FULL);
}

lv_obj_t *ui_label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, font, 0);
    lv_obj_set_style_text_color(l, UI_HEX(color), 0);
    lv_label_set_text(l, text ? text : "");
    return l;
}

void ui_one_line(lv_obj_t *l, int32_t width)
{
    lv_obj_set_size(l, width, lv_font_get_line_height(lv_obj_get_style_text_font(l, 0)));
    lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
}

const lv_font_t *ui_fit_font(const char *text, const lv_font_t *const *fonts, int n, int width)
{
    for (int i = 0; i < n - 1; i++) {
        if (lv_text_get_width(text, strlen(text), fonts[i], 0) <= width) return fonts[i];
    }
    return fonts[n - 1];
}

void ui_enable(lv_obj_t *obj, bool enabled)
{
    if (enabled) {
        lv_obj_remove_state(obj, LV_STATE_DISABLED);
        lv_obj_add_flag(obj, LV_OBJ_FLAG_CLICKABLE);
    } else {
        // LVGL 9.2 resets every touch in progress when an object gets this state, not only a touch
        // on that object: a key still held would type again (a password's sixth character, as
        // Connect goes off). So only to drop the tap on this very object.
        if (lv_obj_has_state(obj, LV_STATE_PRESSED)) lv_obj_add_state(obj, LV_STATE_DISABLED);
        lv_obj_remove_flag(obj, LV_OBJ_FLAG_CLICKABLE);
    }
    lv_obj_set_style_opa(obj, enabled ? LV_OPA_COVER : LV_OPA_40, 0);
}

void ui_text_color(lv_obj_t *obj, uint32_t color) { lv_obj_set_style_text_color(obj, UI_HEX(color), 0); }

void ui_bg(lv_obj_t *obj, uint32_t color) { lv_obj_set_style_bg_color(obj, UI_HEX(color), 0); }

void ui_show(lv_obj_t *obj, bool visible)
{
    if (!obj) return;
    if (visible) lv_obj_remove_flag(obj, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(obj, LV_OBJ_FLAG_HIDDEN);
}

void ui_press_style(lv_obj_t *obj, uint32_t rest, uint32_t pressed)
{
    static const lv_style_prop_t props[] = {LV_STYLE_BG_COLOR, 0};
    static lv_style_transition_dsc_t fade_back;
    if (!fade_back.props) lv_style_transition_dsc_init(&fade_back, props, lv_anim_path_ease_out, 300, 0, NULL);
    lv_obj_set_style_bg_opa(obj, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(obj, UI_HEX(rest), 0);
    lv_obj_set_style_bg_color(obj, UI_HEX(pressed), LV_STATE_PRESSED);
    lv_obj_set_style_bg_opa(obj, LV_OPA_COVER, LV_STATE_PRESSED);
    lv_obj_set_style_transition(obj, &fade_back, 0);
}

// ---- surfaces -------------------------------------------------------------------------------
lv_obj_t *ui_card(lv_obj_t *parent)
{
    lv_obj_t *c = ui_box(parent);
    lv_obj_set_style_bg_opa(c, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(c, UI_HEX(TK.surface), 0);
    lv_obj_set_style_radius(c, UI_R_CARD, 0);
    lv_obj_set_style_pad_all(c, UI_PAD_CARD, 0);
    return c;
}

lv_obj_t *ui_tile(lv_obj_t *parent, int identity, int tab)
{
    ui_pal_t p = ui_pal(identity);
    lv_obj_t *t = ui_box(parent);
    lv_obj_set_style_radius(t, UI_R_TILE, 0);
    lv_obj_set_style_bg_opa(t, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(t, UI_HEX(p.bg), 0);
    if (p.bg2 != p.bg) {
        lv_obj_set_style_bg_grad_color(t, UI_HEX(p.bg2), 0);
        lv_obj_set_style_bg_grad_dir(t, LV_GRAD_DIR_VER, 0);
    }
    lv_obj_set_style_pad_all(t, UI_PAD_TILE, 0);
    if (tab >= 0) {
        lv_obj_add_flag(t, LV_OBJ_FLAG_CLICKABLE);
        if (p.bg2 == p.bg) ui_press_style(t, p.bg, p.press);
        lv_obj_add_event_cb(t, ui_open_tab_cb, LV_EVENT_CLICKED, (void *)(intptr_t)tab);
    }
    return t;
}

lv_obj_t *ui_card_row(lv_obj_t *parent, int y, int h)
{
    lv_obj_t *row = ui_box(parent);
    lv_obj_set_size(row, LV_PCT(100), h);
    lv_obj_set_pos(row, 0, y);
    lv_obj_set_flex_flow(row, LV_FLEX_FLOW_ROW);
    lv_obj_set_style_pad_column(row, UI_GAP, 0);
    return row;
}

lv_obj_t *ui_section(lv_obj_t *parent, const char *text, uint32_t color)
{
    lv_obj_t *l = ui_label(parent, FT.caption, color, text);
    lv_obj_set_style_text_letter_space(l, 1, 0);
    return l;
}

// ---- values ---------------------------------------------------------------------------------
static void metric_place_unit(ui_metric_t *m)
{
    const lv_font_t *f = lv_obj_get_style_text_font(m->value, 0);
    const lv_font_t *uf = lv_obj_get_style_text_font(m->unit, 0);
    // Baselines line up: the bottom of both boxes minus each font's descender.
    int dy = -(f->base_line - uf->base_line);
    lv_obj_align_to(m->unit, m->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 4, dy);
}

void ui_metric_make(ui_metric_t *m, lv_obj_t *parent, const lv_font_t *font, const lv_font_t *unit_font,
                    uint32_t color)
{
    m->color = color;
    m->value = ui_label(parent, font, TK.text3, UI_DASH);
    m->unit = ui_label(parent, unit_font, color, "");
    lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);
}

void ui_metric_set(ui_metric_t *m, const char *value, const char *unit)
{
    if (!value) {
        lv_label_set_text(m->value, UI_DASH);
        ui_text_color(m->value, TK.text3);
        lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);
        return;
    }
    if (strcmp(lv_label_get_text(m->value), value) != 0) lv_label_set_text(m->value, value);
    ui_text_color(m->value, m->color);
    if (unit && *unit) {
        lv_label_set_text(m->unit, unit);
        lv_obj_remove_flag(m->unit, LV_OBJ_FLAG_HIDDEN);
        metric_place_unit(m);
    } else {
        lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);
    }
}

void ui_metric_color(ui_metric_t *m, uint32_t color)
{
    m->color = color;
    if (strcmp(lv_label_get_text(m->value), UI_DASH) != 0) ui_text_color(m->value, color);
}

void ui_metric_pos(ui_metric_t *m, int x, int y)
{
    lv_obj_set_pos(m->value, x, y);
    if (!lv_obj_has_flag(m->unit, LV_OBJ_FLAG_HIDDEN)) metric_place_unit(m);
}

void ui_value_text(lv_obj_t *label, const char *text, uint32_t color)
{
    lv_label_set_text(label, text ? text : UI_DASH);
    ui_text_color(label, text ? color : TK.text3);
}

lv_obj_t *ui_pill(lv_obj_t *parent, uint32_t dot_color, const char *text)
{
    lv_obj_t *p = ui_hbox(parent, UI_SP_S);
    lv_obj_set_style_bg_opa(p, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(p, UI_HEX(TK.surface), 0);
    lv_obj_set_style_radius(p, UI_R_FULL, 0);
    lv_obj_set_style_pad_hor(p, 14, 0);
    lv_obj_set_style_pad_ver(p, 8, 0);
    ui_dot(p, 10, dot_color);
    ui_label(p, FT.caption, TK.text, text);
    return p;
}

void ui_pill_set(lv_obj_t *pill, uint32_t dot_color, const char *text)
{
    ui_bg(lv_obj_get_child(pill, 0), dot_color);
    lv_label_set_text(lv_obj_get_child(pill, 1), text);
}

void ui_chip_make(ui_chip_t *c, lv_obj_t *parent, int pad_ver)
{
    c->obj = ui_hbox(parent, 6);
    if (pad_ver >= 0) {
        lv_obj_set_style_bg_opa(c->obj, LV_OPA_COVER, 0);
        lv_obj_set_style_bg_color(c->obj, UI_HEX(TK.bg), 0);
        lv_obj_set_style_radius(c->obj, UI_R_FULL, 0);
        lv_obj_set_style_pad_hor(c->obj, 10, 0);
        lv_obj_set_style_pad_ver(c->obj, pad_ver, 0);
    }
    c->dot = ui_dot(c->obj, 8, TK.ok);
    c->text = ui_label(c->obj, FT.caption, TK.text2, "");
}

void ui_chip_set(ui_chip_t *c, uint32_t dot_color, const char *text, uint32_t text_color)
{
    ui_bg(c->dot, dot_color);
    if (strcmp(lv_label_get_text(c->text), text) != 0) lv_label_set_text(c->text, text);
    ui_text_color(c->text, text_color);
}

void ui_chip_bg(ui_chip_t *c, uint32_t bg) { ui_bg(c->obj, bg); }

lv_obj_t *ui_bar(lv_obj_t *parent, uint32_t color, uint32_t track)
{
    lv_obj_t *bar = lv_bar_create(parent);
    lv_obj_remove_style_all(bar);
    lv_obj_remove_flag(bar, LV_OBJ_FLAG_CLICKABLE);
    lv_bar_set_range(bar, 0, 100);
    lv_obj_set_style_bg_opa(bar, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_bg_color(bar, UI_HEX(track), LV_PART_MAIN);
    lv_obj_set_style_bg_opa(bar, LV_OPA_COVER, LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(bar, UI_HEX(color), LV_PART_INDICATOR);
    lv_obj_set_style_radius(bar, UI_R_FULL, LV_PART_MAIN);
    lv_obj_set_style_radius(bar, UI_R_FULL, LV_PART_INDICATOR);
    lv_obj_set_style_anim_duration(bar, UI_DUR_SLOW, 0);
    lv_obj_set_height(bar, 6);
    return bar;
}

lv_obj_t *ui_arc(lv_obj_t *parent, int size, int width, int rotation, int sweep, uint32_t color, uint32_t track)
{
    lv_obj_t *a = lv_arc_create(parent);
    lv_obj_remove_style_all(a);
    lv_obj_set_size(a, size, size);
    lv_arc_set_rotation(a, rotation);
    lv_arc_set_bg_angles(a, 0, sweep);
    lv_arc_set_range(a, 0, 100);
    lv_arc_set_value(a, 0);
    lv_obj_remove_flag(a, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_arc_width(a, width, LV_PART_MAIN);
    lv_obj_set_style_arc_width(a, width, LV_PART_INDICATOR);
    lv_obj_set_style_arc_color(a, UI_HEX(track), LV_PART_MAIN);
    lv_obj_set_style_arc_color(a, UI_HEX(color), LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(a, true, LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(a, true, LV_PART_INDICATOR);
    lv_obj_set_style_arc_opa(a, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_arc_opa(a, LV_OPA_COVER, LV_PART_INDICATOR);
    return a;
}

void ui_arc_set(lv_obj_t *arc, int pct)
{
    if (pct < 0) pct = 0;
    if (pct > 100) pct = 100;
    // A rounded indicator of length 0 still draws a dot; hide it instead.
    lv_obj_set_style_arc_opa(arc, pct ? LV_OPA_COVER : LV_OPA_TRANSP, LV_PART_INDICATOR);
    lv_arc_set_value(arc, pct);
}

lv_obj_t *ui_sparkline(lv_obj_t *parent, int w, int h, int points, uint32_t color)
{
    lv_obj_t *c = lv_chart_create(parent);
    lv_obj_set_size(c, w, h);
    lv_chart_set_type(c, LV_CHART_TYPE_LINE);
    lv_chart_set_point_count(c, points);
    lv_chart_set_range(c, LV_CHART_AXIS_PRIMARY_Y, 0, 100);
    lv_chart_set_div_line_count(c, 0, 0);
    lv_chart_set_update_mode(c, LV_CHART_UPDATE_MODE_SHIFT);
    lv_obj_set_style_bg_opa(c, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(c, 0, 0);
    lv_obj_set_style_radius(c, 0, 0);
    lv_obj_set_style_pad_all(c, 0, 0);
    lv_obj_set_style_line_width(c, UI_CHART_LINE_W, LV_PART_ITEMS);
    lv_obj_set_style_width(c, 0, LV_PART_INDICATOR);  // no dots on the points
    lv_obj_set_style_height(c, 0, LV_PART_INDICATOR);
    lv_obj_remove_flag(c, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_SCROLLABLE);
    lv_chart_series_t *s = lv_chart_add_series(c, UI_HEX(color), LV_CHART_AXIS_PRIMARY_Y);
    lv_chart_set_all_value(c, s, LV_CHART_POINT_NONE);
    return c;
}

void ui_chart_history(lv_obj_t *chart, lv_chart_series_t *ser, const uint8_t *hist)
{
    int32_t *ys = lv_chart_get_y_array(chart, ser);
    uint32_t n = lv_chart_get_point_count(chart);
    for (uint32_t k = 0; k < n && k < UI_CHART_POINTS; k++) {
        uint8_t v = hist[UI_CHART_POINTS - n + k];
        ys[k] = v == 255 ? LV_CHART_POINT_NONE : v;
    }
    lv_chart_set_x_start_point(chart, ser, 0);
}

static void ui_line_free(lv_event_t *e) { lv_free(lv_event_get_user_data(e)); }

lv_obj_t *ui_line(lv_obj_t *parent, int width, uint32_t color)
{
    lv_obj_t *l = lv_line_create(parent);
    lv_point_precise_t *pts = lv_malloc_zeroed(2 * sizeof(*pts));
    lv_obj_add_event_cb(l, ui_line_free, LV_EVENT_DELETE, pts);
    lv_obj_set_user_data(l, pts);
    lv_obj_set_style_line_width(l, width, 0);
    lv_obj_set_style_line_color(l, UI_HEX(color), 0);
    lv_obj_set_style_line_rounded(l, true, 0);
    if (pts) lv_line_set_points_mutable(l, pts, 2);
    return l;
}

void ui_line_set(lv_obj_t *l, int x1, int y1, int x2, int y2)
{
    lv_point_precise_t *pts = lv_obj_get_user_data(l);
    if (!pts) return;
    // Round ends stick out by half the width: keep them inside the box.
    int pad = lv_obj_get_style_line_width(l, 0) / 2 + 1;
    int x0 = (x1 < x2 ? x1 : x2) - pad, y0 = (y1 < y2 ? y1 : y2) - pad;
    pts[0].x = x1 - x0;
    pts[0].y = y1 - y0;
    pts[1].x = x2 - x0;
    pts[1].y = y2 - y0;
    lv_obj_set_pos(l, x0, y0);
    lv_obj_set_size(l, (x1 > x2 ? x1 - x2 : x2 - x1) + 2 * pad, (y1 > y2 ? y1 - y2 : y2 - y1) + 2 * pad);
    lv_line_set_points_mutable(l, pts, 2);
}

// ---- controls -------------------------------------------------------------------------------
void ui_btn_colors(lv_obj_t *btn, uint32_t bg, uint32_t fg, uint32_t pressed)
{
    ui_press_style(btn, bg, pressed);
    lv_obj_t *l = lv_obj_get_child(btn, 0);
    if (l) ui_text_color(l, fg);
}

static void btn_kind(lv_obj_t *b, int kind)
{
    if (kind == UI_BTN_PRIMARY) ui_btn_colors(b, TK.accent, TK.on_accent, TK.accent_press);
    else ui_btn_colors(b, TK.surface2, TK.text, TK.press);
}

lv_obj_t *ui_icon_btn(lv_obj_t *parent, const char *symbol, int size, int kind, lv_event_cb_t cb, void *user)
{
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, size, size);
    lv_obj_set_style_radius(b, UI_R_FULL, 0);
    lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_t *l = ui_label(b, size >= 80 ? FT.icon_lg : size >= 44 ? FT.icon : FT.icon_sm, TK.text, symbol);
    lv_obj_center(l);
    btn_kind(b, kind);
    if (cb) lv_obj_add_event_cb(b, cb, LV_EVENT_CLICKED, user);
    return b;
}

lv_obj_t *ui_btn_label(lv_obj_t *btn) { return lv_obj_get_child(btn, 0); }

lv_obj_t *ui_button(lv_obj_t *parent, const char *text, int kind, lv_event_cb_t cb, void *user)
{
    lv_obj_t *b = ui_box(parent);
    lv_obj_set_size(b, LV_SIZE_CONTENT, UI_TAP);
    lv_obj_set_style_radius(b, UI_R_FULL, 0);
    lv_obj_set_style_pad_hor(b, 22, 0);
    lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_t *l = ui_label(b, FT.heading, TK.text, text);
    lv_obj_center(l);
    btn_kind(b, kind);
    if (cb) lv_obj_add_event_cb(b, cb, LV_EVENT_CLICKED, user);
    return b;
}

lv_obj_t *ui_toggle(lv_obj_t *parent, bool on)
{
    lv_obj_t *sw = lv_switch_create(parent);
    lv_obj_set_size(sw, 52, 30);
    lv_obj_remove_flag(sw, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_bg_color(sw, UI_HEX(TK.toggle_off), LV_PART_MAIN);
    lv_obj_set_style_bg_color(sw, UI_HEX(TK.accent), LV_PART_INDICATOR | LV_STATE_CHECKED);
    lv_obj_set_style_bg_color(sw, UI_HEX(TK.knob), LV_PART_KNOB);
    lv_obj_set_style_pad_all(sw, -3, LV_PART_KNOB);
    lv_obj_set_style_shadow_width(sw, 0, LV_PART_KNOB);
    lv_obj_set_style_anim_duration(sw, ANIM ? UI_DUR_TOGGLE : 0, 0);
    ui_toggle_set(sw, on);
    return sw;
}

void ui_toggle_set(lv_obj_t *sw, bool on)
{
    if (on) lv_obj_add_state(sw, LV_STATE_CHECKED);
    else lv_obj_remove_state(sw, LV_STATE_CHECKED);
}

lv_obj_t *ui_slider(lv_obj_t *parent, uint32_t color, int min, int max)
{
    lv_obj_t *s = lv_slider_create(parent);
    lv_slider_set_range(s, min, max);
    lv_obj_set_height(s, 8);
    lv_obj_set_ext_click_area(s, 20);                       // easy to grab
    lv_obj_remove_flag(s, LV_OBJ_FLAG_GESTURE_BUBBLE);      // dragging it must not change page
    lv_obj_set_style_bg_color(s, UI_HEX(TK.slider_off), LV_PART_MAIN);
    lv_obj_set_style_bg_opa(s, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_bg_color(s, UI_HEX(color), LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(s, UI_HEX(TK.knob), LV_PART_KNOB);
    lv_obj_set_style_pad_all(s, 8, LV_PART_KNOB);
    lv_obj_set_style_shadow_width(s, 0, LV_PART_KNOB);
    if (!TK.dark) {
        lv_obj_set_style_border_width(s, 1, LV_PART_KNOB);
        lv_obj_set_style_border_color(s, UI_HEX(TK.knob_line), LV_PART_KNOB);
    }
    return s;
}

lv_obj_t *ui_fill_slider(lv_obj_t *parent, int h)
{
    lv_obj_t *s = lv_slider_create(parent);
    lv_obj_remove_style_all(s);
    lv_slider_set_range(s, 1, 100);
    lv_obj_set_height(s, h);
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
    lv_obj_set_style_pad_hor(s, -(h / 2 - 2), LV_PART_KNOB);
    lv_obj_set_style_pad_ver(s, -(h / 2 - 12), LV_PART_KNOB);
    lv_obj_set_style_translate_x(s, -8, LV_PART_KNOB);
    lv_obj_t *t = ui_label(s, FT.heading, TK.text2, "");
    lv_obj_align(t, LV_ALIGN_LEFT_MID, 18, 0);
    return s;
}

void ui_fill_slider_text(lv_obj_t *slider, int v, int w, uint32_t on_fill, uint32_t off_fill)
{
    lv_obj_t *t = lv_obj_get_child(slider, 0);
    lv_label_set_text_fmt(t, "%d %%", v);
    int fill_w = v * w / 100;
    bool inside = fill_w > 84;
    ui_text_color(t, inside ? on_fill : off_fill);
    lv_obj_align(t, LV_ALIGN_LEFT_MID, inside ? 18 : fill_w + 14, 0);
}

static void seg_paint(lv_obj_t *seg, int selected)
{
    uint32_t n = lv_obj_get_child_count(seg);
    for (uint32_t i = 0; i < n; i++) {
        lv_obj_t *chip = lv_obj_get_child(seg, i);
        bool on = (int)i == selected;
        ui_press_style(chip, on ? TK.accent : TK.surface2, on ? TK.accent_press : TK.press);
        ui_text_color(lv_obj_get_child(chip, 0), on ? TK.on_accent : TK.text);
    }
}

static void seg_cb(lv_event_t *e)
{
    lv_obj_t *chip = lv_event_get_current_target(e);
    seg_paint(lv_obj_get_parent(chip), (int)lv_obj_get_index(chip));
}

lv_obj_t *ui_segmented(lv_obj_t *parent, const char *const *items, int n, int selected, lv_event_cb_t cb)
{
    lv_obj_t *seg = ui_box(parent);
    lv_obj_set_size(seg, LV_PCT(100), UI_TAP);
    lv_obj_set_flex_flow(seg, LV_FLEX_FLOW_ROW);
    lv_obj_set_style_pad_column(seg, UI_SP_S, 0);
    for (int i = 0; i < n; i++) {
        lv_obj_t *chip = ui_box(seg);
        lv_obj_set_height(chip, LV_PCT(100));
        lv_obj_set_flex_grow(chip, 1);
        lv_obj_set_style_radius(chip, UI_R_CHIP, 0);
        lv_obj_add_flag(chip, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_t *l = ui_label(chip, FT.label, TK.text, items[i]);
        lv_obj_center(l);
        lv_obj_add_event_cb(chip, seg_cb, LV_EVENT_CLICKED, NULL);
        if (cb) lv_obj_add_event_cb(chip, cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
    }
    seg_paint(seg, selected);
    return seg;
}

void ui_segmented_set(lv_obj_t *seg, int selected) { seg_paint(seg, selected); }

lv_obj_t *ui_list_row(lv_obj_t *parent, const char *title, lv_event_cb_t cb, void *user)
{
    lv_obj_t *row = ui_box(parent);
    lv_obj_set_size(row, LV_PCT(100), UI_TAP_L);
    lv_obj_set_style_radius(row, UI_R_CHIP, 0);
    lv_obj_set_style_pad_hor(row, UI_SP_M, 0);
    lv_obj_t *t = ui_label(row, FT.body, TK.text, title);
    lv_obj_align(t, LV_ALIGN_LEFT_MID, 0, 0);
    if (cb) {
        lv_obj_add_flag(row, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(row, TK.surface, TK.press);
        lv_obj_set_style_bg_opa(row, LV_OPA_TRANSP, 0);
        lv_obj_add_event_cb(row, cb, LV_EVENT_CLICKED, user);
    }
    return row;
}

lv_obj_t *ui_row_title(lv_obj_t *row) { return lv_obj_get_child(row, 0); }

lv_obj_t *ui_row_detail(lv_obj_t *row)
{
    if (lv_obj_get_child_count(row) > 1) return lv_obj_get_child(row, 1);
    lv_obj_t *d = ui_label(row, FT.label, TK.text2, "");
    lv_obj_align(d, LV_ALIGN_RIGHT_MID, 0, 0);
    return d;
}

lv_obj_t *ui_scroller(lv_obj_t *parent)
{
    lv_obj_t *p = ui_box(parent);
    lv_obj_add_flag(p, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_scroll_dir(p, LV_DIR_VER);
    lv_obj_set_scrollbar_mode(p, LV_SCROLLBAR_MODE_AUTO);
    lv_obj_set_style_width(p, 4, LV_PART_SCROLLBAR);
    lv_obj_set_style_radius(p, 2, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_opa(p, LV_OPA_COVER, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_color(p, UI_HEX(TK.text3), LV_PART_SCROLLBAR);
    lv_obj_remove_flag(p, LV_OBJ_FLAG_GESTURE_BUBBLE);  // scrolling must not also change page
    return p;
}

lv_obj_t *ui_scroll_pile(lv_obj_t *parent, int gap)
{
    lv_obj_t *p = ui_scroller(parent);
    lv_obj_set_flex_flow(p, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(p, gap, 0);
    return p;
}

// ---- states ---------------------------------------------------------------------------------
lv_obj_t *ui_empty(lv_obj_t *parent, const char *symbol, const char *title, const char *hint)
{
    lv_obj_t *col = ui_vbox(parent, UI_SP_S);
    lv_obj_set_width(col, LV_PCT(100));
    lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    if (symbol) {
        lv_obj_t *ring = ui_rect(col, 0, 0, 72, 72, TK.surface, UI_R_FULL);
        lv_obj_set_style_margin_bottom(ring, UI_SP_S, 0);
        lv_obj_center(ui_label(ring, FT.icon_lg, TK.text3, symbol));
    }
    if (title) ui_label(col, FT.title, TK.text2, title);
    if (hint) {
        lv_obj_t *h = ui_label(col, FT.label, TK.text3, hint);
        lv_obj_set_style_text_align(h, LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_set_style_max_width(h, 560, 0);  // a long hint wraps instead of running off the screen
    }
    lv_obj_center(col);
    return col;
}

lv_obj_t *ui_qr(lv_obj_t *parent, const char *text, int size)
{
#if LV_USE_QRCODE
    // The white margin scanners need around the code. LVGL draws whole pixels per module and
    // picks the version to fill the rest, so a size like 124 gives 4 px modules, 3 of margin.
    int quiet = size / 10;
    lv_obj_t *tile = ui_rect(parent, 0, 0, size, size, 0xFFFFFF, UI_R_CHIP / 2);
    lv_obj_t *qr = lv_qrcode_create(tile);
    lv_qrcode_set_size(qr, size - 2 * quiet);
    lv_qrcode_set_dark_color(qr, lv_color_hex(0x000000));
    lv_qrcode_set_light_color(qr, lv_color_hex(0xFFFFFF));
    lv_qrcode_update(qr, text, (uint32_t)strlen(text));
    lv_obj_center(qr);
    return tile;
#else
    (void)parent, (void)text, (void)size;
    return NULL;
#endif
}

// ---- overlays -------------------------------------------------------------------------------
static lv_obj_t *s_toast;

static void toast_gone(lv_event_t *e)
{
    if (lv_event_get_target(e) == s_toast) s_toast = NULL;
}

void ui_toast(const char *text, uint32_t dot_color)
{
    if (s_toast) lv_obj_delete(s_toast);
    s_toast = ui_pill(lv_layer_top(), dot_color, text);
    ui_layer_adopt(s_toast, UI_LAYER_TOAST);
    lv_obj_set_style_bg_color(s_toast, UI_HEX(TK.dark ? TK.surface2 : TK.text), 0);
    ui_text_color(lv_obj_get_child(s_toast, 1), TK.dark ? TK.text : TK.bg);
    lv_obj_set_style_text_font(lv_obj_get_child(s_toast, 1), FT.label, 0);
    lv_obj_set_style_pad_ver(s_toast, 12, 0);
    lv_obj_set_style_pad_hor(s_toast, 20, 0);
    lv_obj_align(s_toast, LV_ALIGN_TOP_MID, 0, UI_MARGIN);
    lv_obj_add_event_cb(s_toast, toast_gone, LV_EVENT_DELETE, NULL);
    lv_obj_delete_delayed(s_toast, 2600);
}

typedef struct {
    ui_dialog_cb_t on_ok;
    void *user;
    void (*on_choice)(int index);  // ui_choice
} dialog_ctx_t;

// Dialog roots carry this flag, so a rebuild can find and close them (ui_overlays_clear).
#define DIALOG_FLAG LV_OBJ_FLAG_USER_1

// However the root goes (a button, a tap outside, a rebuild), its context goes with it.
static void dialog_deleted(lv_event_t *e)
{
    lv_obj_t *root = lv_event_get_current_target(e);
    lv_free(lv_obj_get_user_data(root));
    lv_obj_set_user_data(root, NULL);
}

static lv_obj_t *dialog_new_root(void *ctx)
{
    lv_obj_t *root = ui_layer_box(UI_LAYER_DIALOG);
    lv_obj_set_size(root, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(root, UI_HEX(TK.scrim), 0);
    lv_obj_set_style_bg_opa(root, TK.scrim_opa, 0);
    lv_obj_add_flag(root, LV_OBJ_FLAG_CLICKABLE | DIALOG_FLAG);  // nothing underneath can be pressed
    lv_obj_set_user_data(root, ctx);
    lv_obj_add_event_cb(root, dialog_deleted, LV_EVENT_DELETE, NULL);
    return root;
}

static void dialog_close(lv_obj_t *root)
{
    // The context is freed now so a second tap before the async delete does nothing.
    lv_free(lv_obj_get_user_data(root));
    lv_obj_set_user_data(root, NULL);
    lv_obj_remove_flag(root, DIALOG_FLAG);  // already going: a rebuild must not delete it twice
    lv_obj_add_flag(root, LV_OBJ_FLAG_HIDDEN);  // and no longer counts as open
    lv_obj_delete_async(root);
}

static lv_obj_t *dialog_root(lv_obj_t *obj)
{
    while (lv_obj_get_parent(obj) && lv_obj_get_parent(obj) != lv_layer_top()) obj = lv_obj_get_parent(obj);
    return obj;
}

static void dialog_cancel_cb(lv_event_t *e)
{
    lv_obj_t *t = lv_event_get_target(e);
    if (t != lv_event_get_current_target(e)) return;  // taps inside the card don't close it
    dialog_close(dialog_root(t));
}

static void dialog_ok_cb(lv_event_t *e)
{
    lv_obj_t *root = dialog_root(lv_event_get_current_target(e));
    dialog_ctx_t *ctx = lv_obj_get_user_data(root);
    if (ctx && ctx->on_ok) ctx->on_ok(ctx->user);
    dialog_close(root);
}

lv_obj_t *ui_dialog(const char *title, const char *text, const char *ok, const char *cancel,
                    ui_dialog_cb_t on_ok, void *user)
{
    dialog_ctx_t *ctx = lv_malloc(sizeof(*ctx));
    if (ctx) {
        ctx->on_ok = on_ok;
        ctx->user = user;
        ctx->on_choice = NULL;
    }
    lv_obj_t *root = dialog_new_root(ctx);
    lv_obj_add_event_cb(root, dialog_cancel_cb, LV_EVENT_CLICKED, NULL);

    lv_obj_t *card = ui_card(root);
    lv_obj_set_size(card, 460, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_all(card, UI_SP_XL, 0);
    lv_obj_set_style_radius(card, UI_R_TILE, 0);
    lv_obj_add_flag(card, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_flex_flow(card, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(card, UI_SP_M, 0);
    lv_obj_center(card);
    ui_label(card, FT.title, TK.text, title);
    if (text) {
        lv_obj_t *t = ui_label(card, FT.body, TK.text2, text);
        lv_obj_set_width(t, LV_PCT(100));
    }
    lv_obj_t *buttons = ui_hbox(card, UI_SP_M);
    lv_obj_set_width(buttons, LV_PCT(100));
    lv_obj_set_style_pad_top(buttons, UI_SP_M, 0);
    lv_obj_set_flex_align(buttons, LV_FLEX_ALIGN_END, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    if (cancel) {
        lv_obj_t *c = ui_button(buttons, cancel, UI_BTN_SECONDARY, NULL, NULL);
        lv_obj_add_event_cb(c, dialog_cancel_cb, LV_EVENT_CLICKED, NULL);
    }
    ui_button(buttons, ok, UI_BTN_PRIMARY, dialog_ok_cb, NULL);
    return root;
}

static void choice_cb(lv_event_t *e)
{
    lv_obj_t *btn = lv_event_get_current_target(e);
    lv_obj_t *root = dialog_root(btn);
    dialog_ctx_t *ctx = lv_obj_get_user_data(root);
    int index = (int)(intptr_t)lv_event_get_user_data(e);
    if (ctx && ctx->on_choice) ctx->on_choice(index);
    dialog_close(root);
}

lv_obj_t *ui_choice(const char *title, const char *text, const char *const *labels, int n, int primary,
                    const char *footnote, ui_choice_cb_t cb)
{
    if (n > 4) n = 4;
    dialog_ctx_t *ctx = lv_malloc(sizeof(*ctx));
    if (ctx) {
        ctx->on_ok = NULL;
        ctx->user = NULL;
        ctx->on_choice = cb;
    }
    lv_obj_t *root = dialog_new_root(ctx);
    lv_obj_add_event_cb(root, dialog_cancel_cb, LV_EVENT_CLICKED, NULL);

    lv_obj_t *card = ui_card(root);
    lv_obj_set_size(card, 520, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_all(card, UI_SP_XL, 0);
    lv_obj_set_style_radius(card, UI_R_TILE, 0);
    lv_obj_add_flag(card, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_flex_flow(card, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(card, UI_SP_M, 0);
    lv_obj_center(card);
    ui_label(card, FT.title, TK.text, title);
    if (text) {
        lv_obj_t *t = ui_label(card, FT.body, TK.text2, text);
        lv_obj_set_width(t, LV_PCT(100));
    }
    lv_obj_t *row = ui_hbox(card, UI_SP_M);
    lv_obj_set_width(row, LV_PCT(100));
    lv_obj_set_style_pad_top(row, UI_SP_S, 0);
    for (int i = 0; i < n; i++) {
        lv_obj_t *b = ui_button(row, labels[i], i == primary ? UI_BTN_PRIMARY : UI_BTN_SECONDARY, choice_cb,
                                (void *)(intptr_t)i);
        lv_obj_set_flex_grow(b, 1);
        lv_obj_set_height(b, UI_TAP + UI_SP_S);
    }
    if (footnote) {
        lv_obj_t *f = ui_label(card, FT.caption, TK.text3, footnote);
        lv_obj_set_width(f, LV_PCT(100));
    }
    return root;
}

static void sheet_close_cb(lv_event_t *e) { dialog_close(dialog_root(lv_event_get_current_target(e))); }

lv_obj_t *ui_sheet(const char *title, int width, lv_obj_t **body)
{
    lv_obj_t *root = dialog_new_root(NULL);
    lv_obj_add_event_cb(root, dialog_cancel_cb, LV_EVENT_CLICKED, NULL);

    lv_obj_t *card = ui_card(root);
    lv_obj_set_size(card, width, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_all(card, UI_SP_XL, 0);
    lv_obj_set_style_pad_top(card, UI_SP_M, 0);  // the close button brings its own margin
    lv_obj_set_style_radius(card, UI_R_TILE, 0);
    lv_obj_add_flag(card, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_flex_flow(card, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(card, UI_SP_M, 0);
    lv_obj_center(card);
    lv_obj_t *head = ui_hbox(card, UI_SP_M);
    lv_obj_set_width(head, LV_PCT(100));
    lv_obj_t *t = ui_label(head, FT.title, TK.text, title);
    lv_obj_set_flex_grow(t, 1);
    lv_label_set_long_mode(t, LV_LABEL_LONG_DOT);
    ui_icon_btn(head, LV_SYMBOL_CLOSE, UI_TAP, UI_BTN_SECONDARY, sheet_close_cb, NULL);
    if (body) *body = card;
    return root;
}

void ui_sheet_close(lv_obj_t *root)
{
    if (root && lv_obj_has_flag(root, DIALOG_FLAG)) dialog_close(root);
}

bool ui_overlay_open(void)
{
    return ui_layer_is_open(UI_LAYER_DIALOG);
}

void ui_dialogs_close(void)
{
    lv_obj_t *top = lv_layer_top();
    for (int i = (int)lv_obj_get_child_count(top) - 1; i >= 0; i--) {
        lv_obj_t *c = lv_obj_get_child(top, i);
        if (lv_obj_has_flag(c, DIALOG_FLAG)) lv_obj_delete(c);
    }
}

void ui_overlays_clear(void)
{
    if (s_toast) lv_obj_delete(s_toast);
    s_toast = NULL;
    // Open dialogs belong to the screen being rebuilt (old theme colours, callers' state).
    ui_dialogs_close();
}

typedef struct {
    ui_press_t *press;
    uint32_t grace_ms;
} guard_t;

bool ui_release_inside(lv_obj_t *obj)
{
    lv_indev_t *in = lv_indev_active();
    if (!in) return true;
    lv_point_t pt;
    lv_area_t a;
    lv_indev_get_point(in, &pt);
    lv_obj_get_coords(obj, &a);
    return pt.x >= a.x1 && pt.x <= a.x2 && pt.y >= a.y1 && pt.y <= a.y2;
}

static void guard_cb(lv_event_t *e)
{
    guard_t *g = lv_event_get_user_data(e);
    switch (lv_event_get_code(e)) {
    case LV_EVENT_PRESSED: ui_press_down(g->press, lv_tick_get(), g->grace_ms, ui_screen_asleep()); break;
    case LV_EVENT_RELEASED:
        if (ui_release_inside(lv_event_get_target(e))) ui_press_up(g->press);
        else ui_press_cancel(g->press);
        break;
    case LV_EVENT_PRESS_LOST:
    case LV_EVENT_SCROLL_BEGIN:
    case LV_EVENT_DEFOCUSED: ui_press_cancel(g->press); break;
    case LV_EVENT_DELETE:
        ui_press_cancel(g->press);
        lv_free(g);
        break;
    default: break;
    }
}

void ui_press_guard(lv_obj_t *btn, ui_press_t *press, uint32_t grace_ms)
{
    guard_t *g = lv_malloc(sizeof(*g));
    if (!g) return;
    g->press = press;
    g->grace_ms = grace_ms;
    lv_obj_remove_flag(btn, LV_OBJ_FLAG_PRESS_LOCK);  // else a click still comes after sliding off
    lv_obj_add_event_cb(btn, guard_cb, LV_EVENT_ALL, g);
}

// ---- motion ---------------------------------------------------------------------------------
void ui_anim_x_cb(void *obj, int32_t v) { lv_obj_set_x(obj, v); }
void ui_anim_y_cb(void *obj, int32_t v) { lv_obj_set_y(obj, v); }
void ui_anim_height_cb(void *obj, int32_t v) { lv_obj_set_height(obj, v); }
void ui_anim_translate_x_cb(void *obj, int32_t v) { lv_obj_set_style_translate_x(obj, v, 0); }
void ui_anim_translate_y_cb(void *obj, int32_t v) { lv_obj_set_style_translate_y(obj, v, 0); }
void ui_anim_bg_opa_cb(void *obj, int32_t v) { lv_obj_set_style_bg_opa(obj, (lv_opa_t)v, 0); }

void ui_pulse(lv_obj_t *obj, bool on, int period_ms)
{
    lv_anim_delete(obj, ui_anim_bg_opa_cb);
    lv_obj_set_style_bg_opa(obj, LV_OPA_COVER, 0);
    if (!on || !ANIM) return;
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, obj);
    lv_anim_set_exec_cb(&a, ui_anim_bg_opa_cb);
    lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
    lv_anim_set_duration(&a, period_ms);
    lv_anim_set_playback_duration(&a, period_ms);
    lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
    lv_anim_start(&a);
}

void ui_pending(lv_obj_t *obj, bool on)
{
    ui_pulse(obj, on, UI_DUR_PENDING);
    if (on && !ANIM) lv_obj_set_style_bg_opa(obj, LV_OPA_50, 0);
}

// ---- confetti -------------------------------------------------------------------------------
#define CONFETTI_N 28

static void confetti_done(lv_anim_t *a) { lv_obj_delete(a->var); }

void ui_confetti(int x, int y, int w, int h)
{
    if (!ANIM || w <= 0 || h <= 0) return;
    // The app colours: it looks like the whole board is cheering.
    static const int ids[] = {UI_ID_SHOPPING, UI_ID_MUSIC, UI_ID_LIGHTS, UI_ID_SYSTEM, UI_ID_TRANSIT, UI_ID_CLAUDE};
    for (int i = 0; i < CONFETTI_N; i++) {
        int shape = (int)lv_rand(0, 2);  // a dot, a tall strip or a wide strip
        int pw = shape == 0 ? 9 : shape == 1 ? 6 : 13, ph = shape == 0 ? 9 : shape == 1 ? 13 : 6;
        lv_obj_t *p = ui_rect(lv_layer_top(), 0, 0, pw, ph, TK.id[ids[i % 6]], shape == 0 ? UI_R_FULL : 2);
        lv_obj_remove_flag(p, LV_OBJ_FLAG_CLICKABLE);
        int x0 = x + (int)lv_rand(0, (uint32_t)(w - pw));
        int drift = (int)lv_rand(0, 80) - 40;
        int fall = h / 2 + (int)lv_rand(0, (uint32_t)(h / 2));
        uint32_t delay = lv_rand(0, 280), dur = lv_rand(950, 1400);
        lv_obj_set_pos(p, x0, y - ph);

        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, p);
        lv_anim_set_delay(&a, delay);
        lv_anim_set_duration(&a, dur);
        lv_anim_set_exec_cb(&a, ui_anim_y_cb);
        lv_anim_set_values(&a, y - ph, y + fall);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in);  // falls faster and faster, like it should
        lv_anim_start(&a);

        lv_anim_set_exec_cb(&a, ui_anim_x_cb);
        lv_anim_set_values(&a, x0, x0 + drift);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);

        // Fades out over the last third; deleting the piece ends its other animations too.
        lv_anim_set_exec_cb(&a, ui_anim_bg_opa_cb);
        lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_TRANSP);
        lv_anim_set_delay(&a, delay + dur * 2 / 3);
        lv_anim_set_duration(&a, dur / 3);
        lv_anim_set_path_cb(&a, lv_anim_path_linear);
        lv_anim_set_completed_cb(&a, confetti_done);
        lv_anim_start(&a);
    }
}

// ---- equaliser ------------------------------------------------------------------------------
void ui_eq_make(ui_eq_t *eq, lv_obj_t *box, int n, int bar_w, int gap, int min_h, int max_h, uint32_t color)
{
    if (n > UI_EQ_MAX) n = UI_EQ_MAX;
    eq->n = n;
    eq->min_h = min_h;
    eq->max_h = max_h;
    eq->on = false;
    lv_obj_set_size(box, n * bar_w + (n - 1) * gap, max_h);
    for (int i = 0; i < n; i++) {
        lv_obj_t *b = ui_rect(box, 0, 0, bar_w, min_h, color, bar_w / 2);
        lv_obj_align(b, LV_ALIGN_BOTTOM_LEFT, i * (bar_w + gap), 0);
        eq->bars[i] = b;
    }
}

void ui_eq_color(ui_eq_t *eq, uint32_t color)
{
    for (int i = 0; i < eq->n; i++) ui_bg(eq->bars[i], color);
}

// Each bar bounces at its own speed and height, so together they look alive.
void ui_eq_run(ui_eq_t *eq, bool on)
{
    if (!ANIM) on = false;
    if (on == eq->on) return;
    eq->on = on;
    static const uint8_t speed[UI_EQ_MAX] = {31, 23, 37, 27, 41, 25, 33};      // x10 ms
    static const uint8_t reach[UI_EQ_MAX] = {70, 100, 55, 90, 75, 100, 60};    // % of max
    for (int i = 0; i < eq->n; i++) {
        lv_obj_t *b = eq->bars[i];
        lv_anim_delete(b, ui_anim_height_cb);
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, b);
        lv_anim_set_exec_cb(&a, ui_anim_height_cb);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        if (on) {
            int top = eq->min_h + (eq->max_h - eq->min_h) * reach[i] / 100;
            lv_anim_set_values(&a, eq->min_h, top);
            lv_anim_set_duration(&a, speed[i] * 10);
            lv_anim_set_playback_duration(&a, speed[i] * 10);
            lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        } else {
            lv_anim_set_values(&a, lv_obj_get_height(b), eq->min_h);
            lv_anim_set_duration(&a, 250);
        }
        lv_anim_start(&a);
    }
}

// ---- weather --------------------------------------------------------------------------------
// Positions and sizes are designed for a 72 px box and scaled to `size`.
static int S_(int v, int size) { return v * size / 72; }
#define SH(x, y, w, h, c) ui_rect(box, S_(x, size), S_(y, size), S_(w, size), S_(h, size), c, UI_R_FULL)

static void wx_cloud(lv_obj_t *box, int size, int dy)
{
    SH(8, 36 + dy, 56, 22, TK.cloud);
    SH(14, 24 + dy, 28, 28, TK.cloud);
    SH(28, 14 + dy, 34, 34, TK.cloud);
}

void ui_wx_icon(lv_obj_t *box, int size, int kind, bool day, uint32_t bg)
{
    lv_obj_clean(box);
    lv_obj_set_size(box, size, size);
    if (kind == UI_WX_UNKNOWN) {
        lv_obj_center(ui_label(box, FT.label, TK.stale, UI_DASH));
        return;
    }
    if (kind == UI_WX_CLEAR && day) {
        lv_obj_t *halo = SH(6, 6, 60, 60, bg);
        lv_obj_set_style_bg_opa(halo, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(halo, 3, 0);
        lv_obj_set_style_border_color(halo, UI_HEX(ui_mix(TK.sun, bg, 40)), 0);
        SH(17, 17, 38, 38, TK.sun);
        return;
    }
    if (kind == UI_WX_CLEAR) {
        SH(14, 14, 44, 44, TK.moon);
        SH(30, 8, 36, 36, bg);
        return;
    }
    if (kind == UI_WX_PARTLY) {
        if (day) {
            SH(34, 4, 32, 32, TK.sun);
        } else {
            SH(36, 4, 28, 28, TK.moon);
            SH(46, 0, 24, 24, bg);
        }
        wx_cloud(box, size, 6);
        return;
    }
    if (kind == UI_WX_CLOUDY) {
        wx_cloud(box, size, 0);
        return;
    }
    wx_cloud(box, size, -8);  // room underneath for what is falling
    switch (kind) {
    case UI_WX_FOG:
        SH(12, 55, 48, 4, TK.cloud);
        SH(20, 64, 32, 4, TK.cloud);
        break;
    case UI_WX_DRIZZLE:
        SH(25, 56, 4, 8, TK.rain);
        SH(43, 56, 4, 8, TK.rain);
        break;
    case UI_WX_RAIN:
        SH(20, 55, 4, 13, TK.rain);
        SH(34, 55, 4, 13, TK.rain);
        SH(48, 55, 4, 13, TK.rain);
        break;
    case UI_WX_SNOW:
        SH(19, 55, 7, 7, TK.cloud);
        SH(33, 61, 7, 7, TK.cloud);
        SH(47, 55, 7, 7, TK.cloud);
        break;
    default: {  // storm
        lv_obj_t *bolt = ui_label(box, size >= 60 ? FT.icon : FT.icon_sm, TK.sun, LV_SYMBOL_CHARGE);
        lv_obj_set_pos(bolt, S_(28, size), S_(44, size));
        break;
    }
    }
}

// ---- icons ----------------------------------------------------------------------------------
// Strokes: points on a 24 x 24 grid, scaled to the icon's size. lv_line keeps a
// pointer to its points, so each line owns a scaled copy, freed with it (ui_line_free).

static lv_obj_t *stroke(lv_obj_t *box, int size, uint32_t c, const int8_t *xy, int n)
{
    lv_point_precise_t *pts = lv_malloc(sizeof(*pts) * n);
    if (!pts) return NULL;
    for (int i = 0; i < n; i++) {
        pts[i].x = xy[2 * i] * size / 24;
        pts[i].y = xy[2 * i + 1] * size / 24;
    }
    lv_obj_t *l = lv_line_create(box);
    lv_line_set_points(l, pts, n);
    lv_obj_set_style_line_width(l, size >= 28 ? 3 : 2, 0);
    lv_obj_set_style_line_color(l, UI_HEX(c), 0);
    lv_obj_set_style_line_rounded(l, true, 0);
    lv_obj_add_event_cb(l, ui_line_free, LV_EVENT_DELETE, pts);
    return l;
}

// Filled shapes on the same 24 grid.
static lv_obj_t *fill(lv_obj_t *box, int size, uint32_t c, int x, int y, int w, int h, int r)
{
    return ui_rect(box, x * size / 24, y * size / 24, w * size / 24, h * size / 24, c, r == 99 ? UI_R_FULL : r * size / 24);
}

static lv_obj_t *ring(lv_obj_t *box, int size, uint32_t c, int x, int y, int d)
{
    lv_obj_t *o = fill(box, size, c, x, y, d, d, 99);
    lv_obj_set_style_bg_opa(o, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(o, size >= 28 ? 3 : 2, 0);
    lv_obj_set_style_border_color(o, UI_HEX(c), 0);
    return o;
}

#define PTS(...) (const int8_t[]){__VA_ARGS__}, (int)(sizeof((const int8_t[]){__VA_ARGS__}) / 2)

lv_obj_t *ui_icon(lv_obj_t *parent, int glyph, int size, uint32_t c)
{
    static const char *const SYM[UI_GLYPH_COUNT] = {
        [UI_GLYPH_HOME] = LV_SYMBOL_HOME, [UI_GLYPH_MUSIC] = LV_SYMBOL_AUDIO, [UI_GLYPH_BOLT] = LV_SYMBOL_CHARGE,
        [UI_GLYPH_KEYBOARD] = LV_SYMBOL_KEYBOARD, [UI_GLYPH_BELL] = LV_SYMBOL_BELL, [UI_GLYPH_GEAR] = LV_SYMBOL_SETTINGS,
        [UI_GLYPH_WIFI] = LV_SYMBOL_WIFI, [UI_GLYPH_DOWN] = LV_SYMBOL_DOWNLOAD, [UI_GLYPH_UP] = LV_SYMBOL_UPLOAD,
    };
    lv_obj_t *box = ui_box(parent);
    lv_obj_set_size(box, size, size);
    if (glyph >= 0 && glyph < UI_GLYPH_COUNT && SYM[glyph]) {
        lv_obj_t *l = ui_label(box, size >= 30 ? FT.icon_lg : size >= 20 ? FT.icon : FT.icon_sm, c, SYM[glyph]);
        lv_obj_center(l);
        return box;
    }
    switch (glyph) {
    case UI_GLYPH_BULB:  // glass, neck, base
        fill(box, size, c, 5, 1, 14, 14, 99);
        fill(box, size, c, 8, 13, 8, 4, 1);
        fill(box, size, c, 9, 18, 6, 2, 1);
        fill(box, size, c, 10, 21, 4, 2, 1);
        break;
    case UI_GLYPH_BASKET:  // handle over a basket with two slats
        stroke(box, size, c, PTS(5, 11, 9, 3));
        stroke(box, size, c, PTS(19, 11, 15, 3));
        fill(box, size, c, 2, 10, 20, 4, 1);
        fill(box, size, c, 4, 13, 16, 9, 3);
        break;
    case UI_GLYPH_BUS: {  // front view: body outline, windscreen line, lights, wheels
        lv_obj_t *body = ring(box, size, c, 4, 1, 16);
        lv_obj_set_style_radius(body, 4 * size / 24, 0);
        lv_obj_set_height(body, 18 * size / 24);
        stroke(box, size, c, PTS(5, 11, 19, 11));
        fill(box, size, c, 7, 14, 3, 2, 99);
        fill(box, size, c, 14, 14, 3, 2, 99);
        fill(box, size, c, 6, 19, 3, 4, 1);
        fill(box, size, c, 15, 19, 3, 4, 1);
        break;
    }
    case UI_GLYPH_BRANCH:  // two commits and a branch
        stroke(box, size, c, PTS(7, 6, 7, 18));
        stroke(box, size, c, PTS(17, 8, 17, 11, 7, 16));
        ring(box, size, c, 4, 1, 6);
        ring(box, size, c, 4, 17, 6);
        ring(box, size, c, 14, 3, 6);
        break;
    case UI_GLYPH_SPARKLE:  // a four-pointed star and a small one
        stroke(box, size, c, PTS(10, 3, 12, 10, 19, 12, 12, 14, 10, 21, 8, 14, 1, 12, 8, 10, 10, 3));
        fill(box, size, c, 17, 2, 4, 4, 99);
        break;
    case UI_GLYPH_CODE:  // < / >
        stroke(box, size, c, PTS(7, 6, 2, 12, 7, 18));
        stroke(box, size, c, PTS(17, 6, 22, 12, 17, 18));
        stroke(box, size, c, PTS(14, 4, 10, 20));
        break;
    case UI_GLYPH_LOCK:  // shackle over a body
        stroke(box, size, c, PTS(7, 11, 7, 7, 9, 3, 15, 3, 17, 7, 17, 11));
        fill(box, size, c, 4, 10, 16, 12, 3);
        break;
    case UI_GLYPH_MIC:  // capsule, cradle, stand
        fill(box, size, c, 8, 2, 8, 13, 99);
        stroke(box, size, c, PTS(4, 11, 5, 15, 8, 18, 12, 19, 16, 18, 19, 15, 20, 11));
        stroke(box, size, c, PTS(12, 19, 12, 22));
        break;
    case UI_GLYPH_TERMINAL:  // a window with a prompt
        lv_obj_set_style_radius(ring(box, size, c, 1, 2, 22), 4 * size / 24, 0);
        lv_obj_set_height(lv_obj_get_child(box, 0), 20 * size / 24);
        stroke(box, size, c, PTS(6, 8, 10, 12, 6, 16));
        stroke(box, size, c, PTS(12, 16, 17, 16));
        break;
    case UI_GLYPH_AGENT: {  // a speech bubble with three dots: a coding agent at work
        lv_obj_t *b = ring(box, size, c, 2, 3, 20);
        lv_obj_set_style_radius(b, 6 * size / 24, 0);
        lv_obj_set_height(b, 15 * size / 24);
        stroke(box, size, c, PTS(8, 18, 6, 22, 13, 18));
        for (int k = 0; k < 3; k++) fill(box, size, c, 5 + 5 * k, 8, 4, 4, 99);
        break;
    }
    case UI_GLYPH_MOON:  // a crescent outline (strokes only: it reads on any fill)
        stroke(box, size, c, PTS(11, 3, 6, 5, 3, 9, 3, 14, 5, 19, 9, 22, 14, 22, 19, 19, 21, 15, 17, 16, 13, 15, 10, 12, 9, 7, 11, 3));
        break;
    case UI_GLYPH_GLOBE:
        ring(box, size, c, 2, 2, 20);
        stroke(box, size, c, PTS(3, 12, 21, 12));
        stroke(box, size, c, PTS(12, 3, 8, 8, 8, 16, 12, 21, 16, 16, 16, 8, 12, 3));
        break;
    case UI_GLYPH_SUN:  // a disc and eight rays
        fill(box, size, c, 7, 7, 10, 10, 99);
        stroke(box, size, c, PTS(12, 1, 12, 4));
        stroke(box, size, c, PTS(12, 20, 12, 23));
        stroke(box, size, c, PTS(1, 12, 4, 12));
        stroke(box, size, c, PTS(20, 12, 23, 12));
        stroke(box, size, c, PTS(4, 4, 6, 6));
        stroke(box, size, c, PTS(18, 18, 20, 20));
        stroke(box, size, c, PTS(20, 4, 18, 6));
        stroke(box, size, c, PTS(4, 20, 6, 18));
        break;
    default: break;
    }
    return box;
}

void ui_icon_color(lv_obj_t *icon, uint32_t color)
{
    uint32_t n = lv_obj_get_child_count(icon);
    for (uint32_t i = 0; i < n; i++) {
        lv_obj_t *o = lv_obj_get_child(icon, i);
        if (lv_obj_check_type(o, &lv_label_class)) ui_text_color(o, color);
        else if (lv_obj_check_type(o, &lv_line_class)) lv_obj_set_style_line_color(o, UI_HEX(color), 0);
        else if (lv_obj_get_style_bg_opa(o, 0) == LV_OPA_TRANSP) lv_obj_set_style_border_color(o, UI_HEX(color), 0);
        else ui_bg(o, color);
    }
}
