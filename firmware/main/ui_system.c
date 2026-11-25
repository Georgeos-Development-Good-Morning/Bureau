// System: CPU, RAM and GPU gauges, the last minute of load, network and disk.
#include <stdio.h>
#include <string.h>

#include "ui_internal.h"

enum { M_CPU, M_RAM, M_GPU, M_COUNT };
static const char *const NAME[M_COUNT] = {"CPU", "RAM", "GPU"};

typedef struct {
    lv_obj_t *card, *arc, *value, *unit, *sub;
    int shown;  // value on screen, -1 = unknown
    int which;
} gauge_t;

static gauge_t s_g[M_COUNT];
static lv_obj_t *s_chart, *s_legend[M_COUNT], *s_side, *s_net, *s_down, *s_up, *s_disk, *s_disk_text, *s_disk_bar;
static lv_chart_series_t *s_series[M_COUNT];

// The number counts from what is on screen to the new value.
static void gauge_show(void *obj, int32_t v)
{
    gauge_t *g = lv_obj_get_user_data(obj);
    g->shown = v;
    lv_label_set_text_fmt(g->value, "%d", (int)v);
    lv_obj_align(g->value, LV_ALIGN_CENTER, -8, 2);
    lv_obj_align_to(g->unit, g->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 2, -8);
    ui_arc_set(g->arc, v);
}

static void gauge_set(gauge_t *g, float pct)
{
    lv_anim_delete(g->value, gauge_show);
    if (pct < 0) {
        g->shown = -1;
        ui_value_text(g->value, NULL, TK.text);
        ui_show(g->unit, false);
        ui_arc_set(g->arc, 0);
        lv_label_set_text(g->sub, "");
        return;
    }
    int target = (int)(pct + 0.5f);
    if (target > 100) target = 100;
    uint32_t c = ui_load_color(target, TK.metric[g->which]);
    lv_obj_set_style_arc_color(g->arc, UI_HEX(c), LV_PART_INDICATOR);
    // Calm: white figure. Under load the figure takes the warning colour too.
    ui_text_color(g->value, target >= UI_LOAD_WARN ? c : TK.text);
    ui_show(g->unit, true);
    int from = g->shown < 0 ? 0 : g->shown;
    if (from == target || !ANIM) {
        gauge_show(g->value, target);
        return;
    }
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, g->value);
    lv_anim_set_exec_cb(&a, gauge_show);
    lv_anim_set_values(&a, from, target);
    lv_anim_set_duration(&a, UI_DUR_SLOW);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);
}

static void gauge_make(gauge_t *g, lv_obj_t *row, int which)
{
    g->which = which;
    g->shown = -1;
    g->card = ui_card(row);
    lv_obj_set_height(g->card, LV_PCT(100));
    lv_obj_set_flex_grow(g->card, 1);
    lv_obj_t *d = ui_dot(g->card, 8, TK.metric[which]);
    lv_obj_set_pos(d, 0, 6);
    lv_obj_t *t = ui_label(g->card, FT.caption, TK.text2, NAME[which]);
    lv_obj_set_pos(t, 16, 0);

    g->arc = ui_arc(g->card, 148, 12, 135, 270, TK.metric[which], TK.surface2);
    lv_obj_align(g->arc, LV_ALIGN_TOP_MID, 0, 6);
    g->value = ui_label(g->arc, FT.hero, TK.text3, UI_DASH);
    lv_obj_set_user_data(g->value, g);
    lv_obj_align(g->value, LV_ALIGN_CENTER, -8, 2);
    g->unit = ui_label(g->arc, FT.title, TK.text2, "%");
    lv_obj_align_to(g->unit, g->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 2, -8);
    ui_show(g->unit, false);
    g->sub = ui_label(g->card, FT.label, TK.text2, "");
    lv_obj_align(g->sub, LV_ALIGN_BOTTOM_MID, 0, 4);
}

static void rate_text(lv_obj_t *l, float kbps, bool known)
{
    if (!known) {
        ui_value_text(l, NULL, TK.text);
        return;
    }
    if (kbps < 0) kbps = 0;
    char buf[24];
    if (kbps >= 1000) snprintf(buf, sizeof(buf), "%.1f Mb/s", kbps / 1000.0f);
    else snprintf(buf, sizeof(buf), "%d kb/s", (int)(kbps + 0.5f));
    ui_value_text(l, buf, TK.text);
}

static void stats_refresh(void)
{
    const ui_stats_t *s = &g_ui.stats;
    bool have = g_ui.have_stats;
    const float pct[M_COUNT] = {have ? s->cpu_load : -1, have ? s->ram_pct : -1, have ? s->gpu_load : -1};
    for (int i = 0; i < M_COUNT; i++) gauge_set(&s_g[i], pct[i]);
    if (have && s->cpu_load >= 0 && s->cpu_temp >= 0) {
        lv_label_set_text_fmt(s_g[M_CPU].sub, "%d %s", ui_degrees(s->cpu_temp), ui_temp_unit());
    }
    const char *gb = TR("GB", "Go");
    if (have && s->ram_pct >= 0 && s->ram_total_mb > 0) {
        lv_label_set_text_fmt(s_g[M_RAM].sub, "%.1f / %d %s", s->ram_used_mb / 1024.0f, (s->ram_total_mb + 512) / 1024, gb);
    }
    if (have && s->gpu_load >= 0 && s->vram_total_mb > 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_g[M_GPU].sub, "%d° · %.1f / %d %s", ui_degrees(s->gpu_temp), s->vram_used_mb / 1024.0f,
                              (s->vram_total_mb + 512) / 1024, gb);
    } else if (have && s->gpu_load >= 0 && s->vram_total_mb > 0) {
        lv_label_set_text_fmt(s_g[M_GPU].sub, "%.1f / %d %s", s->vram_used_mb / 1024.0f, (s->vram_total_mb + 512) / 1024, gb);
    } else if (have && s->gpu_load >= 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_g[M_GPU].sub, "%d %s", ui_degrees(s->gpu_temp), ui_temp_unit());
    }
    for (int i = 0; i < M_COUNT; i++) ui_chart_history(s_chart, s_series[i], g_ui.hist[i]);
    lv_chart_refresh(s_chart);
    rate_text(s_down, s->net_down_kbps, have);
    rate_text(s_up, s->net_up_kbps, have);
    if (have && s->disk_total_gb > 0) {
        lv_label_set_text_fmt(s_disk_text, "%d / %d %s", (int)(s->disk_used_gb + 0.5f), (int)(s->disk_total_gb + 0.5f), gb);
        ui_text_color(s_disk_text, TK.text2);
        lv_bar_set_value(s_disk_bar, (int)(100.0f * s->disk_used_gb / s->disk_total_gb), ANIM ? LV_ANIM_ON : LV_ANIM_OFF);
    } else {
        ui_value_text(s_disk_text, NULL, TK.text2);
        lv_bar_set_value(s_disk_bar, 0, LV_ANIM_OFF);
    }
}

static void layout_refresh(void)
{
    static const uint32_t cap[M_COUNT] = {CAP_STATS_CPU, CAP_STATS_RAM, CAP_STATS_GPU};
    for (int i = 0; i < M_COUNT; i++) {
        bool on = g_ui.caps & cap[i];
        ui_show(s_g[i].card, on);
        ui_show(s_legend[i], on);
        lv_chart_hide_series(s_chart, s_series[i], !on);
    }
    ui_show(s_net, g_ui.caps & CAP_STATS_NET);
    ui_show(s_disk, g_ui.caps & CAP_STATS_DISK);
    ui_show(s_side, g_ui.caps & (CAP_STATS_NET | CAP_STATS_DISK));
}

static lv_obj_t *net_line(lv_obj_t *parent, int glyph, uint32_t color, int y)
{
    lv_obj_t *arrow = ui_icon(parent, glyph, 22, color);
    lv_obj_set_pos(arrow, 0, y);
    lv_obj_t *l = ui_label(parent, FT.heading, TK.text, UI_DASH);
    lv_obj_set_pos(l, 32, y - 1);
    return l;
}

static void build(lv_obj_t *body)
{
    lv_obj_t *row = ui_card_row(body, 0, 200);
    for (int i = 0; i < M_COUNT; i++) gauge_make(&s_g[i], row, i);

    lv_obj_t *bottom = ui_card_row(body, 200 + UI_GAP, UI_BODY_H - 200 - UI_GAP);

    // History: one line per meter, newest on the right.
    lv_obj_t *hist = ui_card(bottom);
    lv_obj_set_height(hist, LV_PCT(100));
    lv_obj_set_flex_grow(hist, 3);
    ui_section(hist, TR("LAST MINUTE", "DERNIÈRE MINUTE"), TK.text2);
    lv_obj_t *legend = ui_hbox(hist, UI_SP_M);
    lv_obj_align(legend, LV_ALIGN_TOP_RIGHT, 0, 0);
    s_chart = lv_chart_create(hist);
    lv_obj_set_size(s_chart, LV_PCT(100), 112);
    lv_obj_align(s_chart, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_chart_set_type(s_chart, LV_CHART_TYPE_LINE);
    lv_chart_set_point_count(s_chart, UI_CHART_POINTS);
    lv_chart_set_range(s_chart, LV_CHART_AXIS_PRIMARY_Y, 0, 100);
    lv_chart_set_div_line_count(s_chart, 3, 0);
    lv_obj_set_style_bg_opa(s_chart, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_chart, 0, 0);
    lv_obj_set_style_pad_all(s_chart, 0, 0);
    lv_obj_set_style_line_color(s_chart, UI_HEX(TK.line), LV_PART_MAIN);
    lv_obj_set_style_line_width(s_chart, UI_CHART_LINE_W, LV_PART_ITEMS);
    lv_obj_set_style_width(s_chart, 0, LV_PART_INDICATOR);
    lv_obj_set_style_height(s_chart, 0, LV_PART_INDICATOR);
    lv_obj_remove_flag(s_chart, LV_OBJ_FLAG_CLICKABLE);
    for (int i = 0; i < M_COUNT; i++) {
        s_series[i] = lv_chart_add_series(s_chart, UI_HEX(TK.metric[i]), LV_CHART_AXIS_PRIMARY_Y);
        lv_chart_set_all_value(s_chart, s_series[i], LV_CHART_POINT_NONE);
        s_legend[i] = ui_hbox(legend, 6);
        ui_dot(s_legend[i], 8, TK.metric[i]);
        ui_label(s_legend[i], FT.caption, TK.text2, NAME[i]);
    }

    // Network speed and disk use.
    s_side = ui_card(bottom);
    lv_obj_set_height(s_side, LV_PCT(100));
    lv_obj_set_flex_grow(s_side, 2);
    lv_obj_set_flex_flow(s_side, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_side, LV_FLEX_ALIGN_SPACE_BETWEEN, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_START);
    s_net = ui_box(s_side);
    lv_obj_set_size(s_net, LV_PCT(100), 90);
    ui_section(s_net, TR("NETWORK", "RÉSEAU"), TK.text2);
    s_down = net_line(s_net, UI_GLYPH_DOWN, TK.ok, 28);
    s_up = net_line(s_net, UI_GLYPH_UP, TK.info, 60);
    s_disk = ui_box(s_side);
    lv_obj_set_size(s_disk, LV_PCT(100), 44);
    ui_section(s_disk, TR("DISK", "DISQUE"), TK.text2);
    s_disk_text = ui_label(s_disk, FT.caption, TK.text2, "");
    lv_obj_align(s_disk_text, LV_ALIGN_TOP_RIGHT, 0, 0);
    s_disk_bar = ui_bar(s_disk, TK.id[UI_ID_SYSTEM], TK.surface2);
    lv_obj_set_width(s_disk_bar, LV_PCT(100));
    lv_obj_align(s_disk_bar, LV_ALIGN_BOTTOM_MID, 0, 0);

    layout_refresh();
    stats_refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_STATS: stats_refresh(); break;
    case UI_EV_LAYOUT:
        layout_refresh();
        stats_refresh();
        break;
    default: break;
    }
}

static bool available(void)
{
    return g_ui.set.on[SET_TAB_SYSTEM] &&
           (g_ui.caps & (CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK | CAP_STATS_NET));
}

const ui_page_t ui_page_system = {
    .name_en = "System", .name_fr = "Système", .glyph = UI_GLYPH_BOLT, .identity = UI_ID_SYSTEM,
    .build = build, .event = event, .available = available,
};
