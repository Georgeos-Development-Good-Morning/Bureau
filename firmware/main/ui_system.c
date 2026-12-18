// System: how hard the computer is working.
//
//   [ CPU gauge  ][ RAM gauge  ][ GPU gauge ]   arc + value, temperature, last-minute trend
//   [ network: rates + trend    ][ disk     ]
//
// Without a GPU (Macs) the disk takes the third gauge. Cards whose capability
// is missing leave and the others take the room; with nothing for the bottom
// row the gauges grow to the full height. Colours follow the load: a gauge
// turns amber from UI_LOAD_WARN and red from UI_LOAD_HOT, its card warms up,
// and the header says "Calm", "Busy" or "High load". Once the computer goes
// away the last numbers stay, greyed, with "Last seen 4 min ago": never zeros.
//
// With the computer's connection announced (`internet`), the header switches between Computer
// and Internet (ui_internet.c draws that view).
//
// "Performance" in the header opens a dense full-screen view for gaming, built
// when opened and deleted when closed, readable from a metre away.
//
// Objects are built once and updated in place; while the page is hidden,
// stats only mark it dirty and it catches up when shown.
#include <stdio.h>
#include <string.h>
#include <math.h>

#include "ui_age.h"
#include "ui_internal.h"

enum { K_NONE = -1, K_CPU, K_RAM, K_GPU, K_DISK };
#define SLOTS 3

typedef struct {
    lv_obj_t *card, *dot, *name, *chip, *arc, *value, *unit, *sub, *spark, *foot;
    lv_chart_series_t *ser;
    int kind;   // K_*
    int shown;  // number on screen (counting animation), -1 = unknown
    int w, h;
} gauge_t;

static gauge_t s_g[SLOTS];
static lv_obj_t *s_root, *s_body, *s_bottom, *s_net, *s_down, *s_down_unit, *s_up, *s_peak, *s_net_chart;
static lv_obj_t *s_down_icon, *s_up_icon;
static lv_obj_t *s_disk, *s_disk_pct, *s_disk_used, *s_disk_bar, *s_disk_free;
static lv_chart_series_t *s_net_ser[2];
static lv_obj_t *s_pill, *s_perf_btn;
static lv_obj_t *s_pc, *s_seg;  // everything of the Computer view; the Computer | Internet switch
static bool s_want_net;         // the switch was last left on Internet
// No stats yet since boot: a message instead of empty gauges (offline / connected, waiting).
static lv_obj_t *s_row1, *s_none_offline, *s_none_waiting;
static bool s_none, s_none_online, s_live;  // as last laid out
static bool s_shown, s_dirty;

// ---- performance mode (built on demand) -----------------------------------------------------
typedef struct {
    lv_obj_t *name, *temp, *value, *unit, *bar, *sub, *spark, *extra;
    lv_chart_series_t *ser;
    int kind;
} perf_col_t;

static struct {
    lv_obj_t *root, *pill, *clock, *strip, *cell[3], *cell_val[3];
    perf_col_t col[SLOTS];
} P;

static void perf_close(void);

// ---- what to show ---------------------------------------------------------------------------
static const char *kind_name(int k)
{
    switch (k) {
    case K_CPU: return "CPU";
    case K_RAM: return "RAM";
    case K_GPU: return "GPU";
    case K_DISK: return "Disk";
    default: return "";
    }
}

static uint32_t kind_color(int k) { return TK.metric[k == K_DISK ? 2 : k < 0 ? 0 : k]; }

// The kind of metric in each slot: CPU, RAM, then the GPU or (without one) the disk.
static void slot_kinds(int kinds[SLOTS])
{
    kinds[0] = (g_ui.caps & CAP_STATS_CPU) ? K_CPU : K_NONE;
    kinds[1] = (g_ui.caps & CAP_STATS_RAM) ? K_RAM : K_NONE;
    kinds[2] = (g_ui.caps & CAP_STATS_GPU) ? K_GPU : (g_ui.caps & CAP_STATS_DISK) ? K_DISK : K_NONE;
}

// Stats to draw: live, or the last ones greyed once the computer is gone. NULL = never had any.
static const ui_stats_t *stats(bool *stale)
{
    *stale = !g_ui.have_stats;
    return g_ui.have_stats || g_ui.stats_ever ? &g_ui.stats : NULL;
}

static float disk_pct(const ui_stats_t *s) { return s ? ui_disk_pct(s) : -1; }

// "541 GB free", "" when it can't be told.
static void disk_free_text(const ui_stats_t *s, char *buf, int n)
{
    buf[0] = 0;
    if (disk_pct(s) < 0) return;
    float free_gb = s->disk_total_gb - s->disk_used_gb;
    snprintf(buf, n, "%d GB free", (int)(free_gb < 0 ? 0 : free_gb + 0.5f));
}

static float kind_pct(int k, const ui_stats_t *s)
{
    if (!s) return -1;
    switch (k) {
    case K_CPU: return s->cpu_load;
    case K_RAM: return s->ram_pct;
    case K_GPU: return s->gpu_load;
    case K_DISK: return disk_pct(s);
    default: return -1;
    }
}

static float kind_temp(int k, const ui_stats_t *s)
{
    if (!s) return -1;
    return k == K_CPU ? s->cpu_temp : k == K_GPU ? s->gpu_temp : -1;
}

static int clamp_pct(float p) { return p < 0 ? -1 : p > 100 ? 100 : (int)(p + 0.5f); }

// The last minute's average of a load history ("avg 31 %"), -1 without samples.
static int hist_avg(const uint8_t *h)
{
    int sum = 0, n = 0;
    for (int i = 0; i < UI_CHART_POINTS; i++) {
        if (h[i] != 255) {
            sum += h[i];
            n++;
        }
    }
    return n ? (sum + n / 2) / n : -1;
}

// "14.2 / 32 GB", "avg 31 %"... what goes under a gauge's number. A dash for the part that is
// unknown ("— / 32 GB").
static void memory_text(int used_mb, int total_mb, char *buf, int n)
{
    if (used_mb < 0) snprintf(buf, n, "%s / %d GB", UI_DASH, (total_mb + 512) / 1024);
    else snprintf(buf, n, "%.1f / %d GB", used_mb / 1024.0f, (total_mb + 512) / 1024);
}

static void kind_sub(int k, const ui_stats_t *s, char *buf, int n)
{
    buf[0] = 0;
    if (!s) return;
    if (k == K_CPU) {
        int avg = hist_avg(g_ui.hist[0]);
        if (avg >= 0) snprintf(buf, n, "avg %d %%", avg);
    } else if (k == K_RAM && s->ram_total_mb > 0) {
        memory_text(s->ram_used_mb, s->ram_total_mb, buf, n);
    } else if (k == K_GPU && s->vram_total_mb > 0) {
        memory_text(s->vram_used_mb, s->vram_total_mb, buf, n);
    } else if (k == K_DISK && s->disk_total_gb > 0) {
        if (s->disk_used_gb < 0) snprintf(buf, n, "%s / %d GB", UI_DASH, (int)(s->disk_total_gb + 0.5f));
        else snprintf(buf, n, "%d / %d GB", (int)(s->disk_used_gb + 0.5f), (int)(s->disk_total_gb + 0.5f));
    }
}

// The Internet view is up: chosen, or all there is to show.
#define PC_CAPS (CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK | CAP_STATS_NET)
static bool net_view(void) { return (g_ui.caps & CAP_INTERNET) && (s_want_net || !(g_ui.caps & PC_CAPS)); }

static void temp_text(float c, char *buf, int n)
{
    if (c < 0) snprintf(buf, n, "%s", UI_DASH);
    else snprintf(buf, n, "%d%s", ui_degrees(c), ui_temp_unit());
}

// The load colour of the busiest metric decides the page's mood.
static int mood(const ui_stats_t *s)
{
    float top = -1;
    if (s && (g_ui.caps & CAP_STATS_CPU)) top = s->cpu_load;
    if (s && (g_ui.caps & CAP_STATS_GPU) && s->gpu_load > top) top = s->gpu_load;
    if (s && (g_ui.caps & CAP_STATS_RAM) && s->ram_pct >= UI_LOAD_HOT && s->ram_pct > top) top = s->ram_pct;
    bool hot_part = s && (s->cpu_temp >= 90 || s->gpu_temp >= 90);
    if (top >= UI_LOAD_HOT || hot_part) return 2;
    return top >= UI_LOAD_WARN ? 1 : 0;
}

// Header pill: the mood, "Last seen 4 min ago" or "Waiting for the computer".
static void pill_text(char *buf, int n, uint32_t *color)
{
    bool stale;
    const ui_stats_t *s = stats(&stale);
    if (!s) {
        snprintf(buf, n, "%s", "Waiting for the computer");
        *color = TK.warn;
    } else if (stale) {
        int min = ui_age_s(lv_tick_get(), g_ui.stats_tick) / 60;
        if (min < 1) snprintf(buf, n, "%s", "Last seen just now");
        else if (min < 60) snprintf(buf, n, "Last seen %d min ago", min);
        else snprintf(buf, n, "Last seen %d h ago", min / 60);
        *color = TK.stale;
    } else {
        static const char *const EN[3] = {"Calm", "Busy", "High load"};
        int m = mood(s);
        snprintf(buf, n, "%s", EN[m]);
        *color = m == 2 ? TK.hot : m == 1 ? TK.warn : TK.ok;
    }
}

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

// ---- gauges ---------------------------------------------------------------------------------
// The number in the middle of the ring, in the largest size that clears the stroke: the unit
// goes before the figure shrinks ("100" without "%"), then a size down.
static void gauge_value_place(gauge_t *g)
{
    const char *txt = lv_label_get_text(g->value);
    bool known = strcmp(txt, UI_DASH) != 0;
    // The style width, not lv_obj_get_width(): coordinates lag until the next layout pass.
    int a = (int)lv_obj_get_style_width(g->arc, LV_PART_MAIN), room = a - 2 * 12 - 14;
    const lv_font_t *const fonts[3] = {FT.display, FT.hero, FT.metric};
    const lv_font_t *const units[3] = {FT.metric, FT.title, FT.label};
    int fi = a >= 200 ? 0 : 1, unit = 0;
    for (; fi < 3; fi++) {
        // The text box's corners reach further out than its middle: the usable width is the
        // chord of the inner circle at half the digits' height, not the diameter.
        int r = a / 2 - (a >= 200 ? 16 : 12) - 6, half = (fonts[fi]->line_height - fonts[fi]->base_line) / 2 + 2;
        int fit = half < r ? 2 * (int)sqrtf((float)(r * r - half * half)) : 0;
        if (fit < room) room = fit;
        // Size from a fixed two-digit reference so every gauge uses the same size and the
        // figure does not jump between sizes as the value changes; only "100" may shrink further.
        int vw = lv_text_get_width(txt, strlen(txt), fonts[fi], 0);
        int rw = 0;  // two of the widest digit (in Inter "4" is wider than "8")
        for (char d = '0'; d <= '9'; d++) {
            int dw = lv_text_get_width(&d, 1, fonts[fi], 0);
            if (2 * dw > rw) rw = 2 * dw;
        }
        if (rw > vw) vw = rw;
        int uw = lv_text_get_width("%", 1, units[fi], 0) + 2;
        if (vw + uw <= room) { unit = 1; break; }
        if (fi == 2) break;
        room = a - 2 * 12 - 14;
    }
    if (fi > 2) fi = 2;
    const lv_font_t *f = fonts[fi], *uf = units[fi];
    if (lv_obj_get_style_text_font(g->value, 0) != f) lv_obj_set_style_text_font(g->value, f, 0);
    if (lv_obj_get_style_text_font(g->unit, 0) != uf) lv_obj_set_style_text_font(g->unit, uf, 0);
    ui_show(g->unit, known && unit);
    int vw = lv_text_get_width(txt, strlen(txt), f, 0), uw = known && unit ? lv_text_get_width("%", 1, uf, 0) + 2 : 0;
    lv_obj_set_pos(g->value, (a - vw - uw) / 2, (a - lv_font_get_line_height(f)) / 2 - (fi == 0 ? 8 : 4));
    lv_obj_align_to(g->unit, g->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 2, -(f->base_line - uf->base_line));
}

// The number counts from what is on screen to the new value.
static void gauge_show(void *obj, int32_t v)
{
    gauge_t *g = lv_obj_get_user_data(obj);
    g->shown = v;
    lv_label_set_text_fmt(g->value, "%d", (int)v);
    gauge_value_place(g);
    ui_arc_set(g->arc, v);
}

static void gauge_refresh(gauge_t *g, const ui_stats_t *s, bool stale)
{
    if (g->kind == K_NONE) return;
    int pct = clamp_pct(kind_pct(g->kind, s));
    uint32_t base = kind_color(g->kind);
    uint32_t c = stale ? TK.stale : ui_load_color(pct, base);
    char buf[40];

    // Card warms up under load.
    uint32_t card = TK.surface;
    if (!stale && g->kind != K_DISK && pct >= UI_LOAD_HOT) card = ui_mix(TK.hot, TK.surface, TK.dark ? 10 : 7);
    else if (!stale && g->kind != K_DISK && pct >= UI_LOAD_WARN) card = ui_mix(TK.warn, TK.surface, TK.dark ? 7 : 6);
    ui_bg(g->card, card);
    ui_bg(g->dot, stale ? TK.stale : base);

    // Right of the name: the temperature, or the free space for the disk.
    if (g->kind == K_CPU || g->kind == K_GPU) {
        float t = kind_temp(g->kind, s);
        temp_text(t, buf, sizeof(buf));
        set_text(g->chip, buf);
        ui_text_color(g->chip, stale || t < 0 ? TK.text3 : t >= 80 ? ui_temp_color(t) : TK.text);
        ui_show(g->chip, s != NULL);
    } else {
        ui_show(g->chip, false);
    }

    lv_anim_delete(g->value, gauge_show);
    lv_obj_set_style_arc_color(g->arc, UI_HEX(c), LV_PART_INDICATOR);
    if (pct < 0) {
        g->shown = -1;
        ui_value_text(g->value, NULL, TK.text);
        ui_show(g->unit, false);
        ui_arc_set(g->arc, 0);
        gauge_value_place(g);
    } else {
        ui_text_color(g->value, stale ? TK.text3 : pct >= UI_LOAD_WARN && g->kind != K_DISK ? c : TK.text);
        ui_text_color(g->unit, stale ? TK.text3 : TK.text2);
        int from = g->shown < 0 ? 0 : g->shown;
        if (from == pct || !ANIM || !s_shown) {
            gauge_show(g->value, pct);
        } else {
            lv_anim_t a;
            lv_anim_init(&a);
            lv_anim_set_var(&a, g->value);
            lv_anim_set_exec_cb(&a, gauge_show);
            lv_anim_set_values(&a, from, pct);
            lv_anim_set_duration(&a, UI_DUR_SLOW);
            lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
            lv_anim_start(&a);
        }
    }
    kind_sub(g->kind, s, buf, sizeof(buf));
    set_text(g->sub, buf);
    ui_text_color(g->sub, stale ? TK.text3 : TK.text2);

    // The last minute (not for the disk, which barely moves: its free space instead).
    bool spark = g->kind != K_DISK;
    ui_show(g->spark, spark);
    ui_show(g->foot, !spark);
    if (spark) {
        ui_chart_history(g->spark, g->ser, g_ui.hist[g->kind]);
        lv_chart_set_series_color(g->spark, g->ser, UI_HEX(stale ? TK.stale : c));
        lv_chart_refresh(g->spark);
    } else {
        disk_free_text(s, buf, sizeof(buf));
        set_text(g->foot, buf);
        ui_text_color(g->foot, stale ? TK.text3 : TK.text);
    }
}

static void gauge_make(gauge_t *g, lv_obj_t *row)
{
    g->kind = K_NONE;
    g->shown = -1;
    g->card = ui_card(row);
    lv_obj_set_height(g->card, LV_PCT(100));
    lv_obj_set_flex_grow(g->card, 1);
    g->dot = ui_dot(g->card, 10, TK.metric[0]);
    lv_obj_set_pos(g->dot, 0, 6);
    g->name = ui_label(g->card, FT.heading, TK.text, "");
    lv_obj_set_pos(g->name, 18, -2);
    g->chip = ui_label(g->card, FT.title, TK.text2, "");
    lv_obj_align(g->chip, LV_ALIGN_TOP_RIGHT, 0, -5);
    g->arc = ui_arc(g->card, 150, 12, 135, 270, TK.metric[0], TK.surface2);
    g->value = ui_label(g->arc, FT.hero, TK.text3, UI_DASH);
    lv_obj_set_user_data(g->value, g);
    g->unit = ui_label(g->arc, FT.title, TK.text2, "%");
    ui_show(g->unit, false);
    g->sub = ui_label(g->card, FT.label, TK.text2, "");
    lv_obj_set_style_text_align(g->sub, LV_TEXT_ALIGN_CENTER, 0);
    g->spark = ui_sparkline(g->card, 100, 40, UI_CHART_POINTS, TK.metric[0]);
    g->ser = lv_chart_get_series_next(g->spark, NULL);
    g->foot = ui_label(g->card, FT.heading, TK.text, "");
    lv_obj_set_style_text_align(g->foot, LV_TEXT_ALIGN_CENTER, 0);
}

// Sizes the arc and the trend to the card (three cards over two rows, two over the whole height...).
static void gauge_place(gauge_t *g, int w, int h)
{
    int iw = w - 2 * UI_PAD_CARD, ih = h - 2 * UI_PAD_CARD;
    int spark_h = ih > 300 ? 96 : 40;
    int a = ih - 28 - spark_h - 16;
    if (a > iw - 24) a = iw - 24;
    if (a > 232) a = 232;
    if (a < 96) a = 96;
    lv_obj_set_size(g->arc, a, a);
    lv_obj_set_pos(g->arc, (iw - a) / 2, 28);
    lv_obj_set_style_arc_width(g->arc, a >= 200 ? 16 : 12, LV_PART_MAIN);
    lv_obj_set_style_arc_width(g->arc, a >= 200 ? 16 : 12, LV_PART_INDICATOR);
    // In the gap at the bottom of the 270 degree ring.
    ui_one_line(g->sub, iw);
    lv_obj_set_pos(g->sub, 0, 28 + a - lv_font_get_line_height(FT.label) + (a >= 200 ? -8 : 11));
    lv_obj_set_size(g->spark, iw, spark_h);
    lv_obj_set_pos(g->spark, 0, ih - spark_h);
    ui_one_line(g->foot, iw);
    lv_obj_set_pos(g->foot, 0, ih - spark_h + (spark_h - lv_font_get_line_height(FT.heading)) / 2);
    ui_one_line(g->name, iw / 2);
    gauge_value_place(g);
}

// ---- network and disk -----------------------------------------------------------------------
static void net_refresh(const ui_stats_t *s, bool stale)
{
    char num[16];
    const char *unit;
    ui_icon_color(s_down_icon, stale || !s ? TK.stale : TK.ok);
    ui_icon_color(s_up_icon, stale || !s ? TK.stale : TK.info);
    if (!s) {
        ui_value_text(s_down, NULL, TK.text);
        ui_value_text(s_up, NULL, TK.text);
        ui_show(s_down_unit, false);
    } else {
        // A speed below 0 is unknown (the computer sent none): a dash, and a gap in the chart.
        bool down = s->net_down_kbps >= 0, up = s->net_up_kbps >= 0;
        if (down) ui_rate_text(s->net_down_kbps, num, sizeof(num), &unit);
        ui_value_text(s_down, down ? num : NULL, stale ? TK.text3 : TK.text);
        ui_show(s_down_unit, down);
        if (down) {
            set_text(s_down_unit, unit);
            lv_obj_align_to(s_down_unit, s_down, LV_ALIGN_OUT_RIGHT_BOTTOM, 6, -(FT.metric->base_line - FT.label->base_line));
        }
        char buf[32];
        if (up) {
            ui_rate_text(s->net_up_kbps, num, sizeof(num), &unit);
            snprintf(buf, sizeof(buf), "%s %s", num, unit);
        }
        ui_value_text(s_up, up ? buf : NULL, stale ? TK.text3 : TK.text);
    }
    // Both lines on one scale: the busiest moment of the minute fills the chart.
    float peak = 0;
    for (int k = 0; k < 2; k++) {
        for (int i = 0; i < UI_CHART_POINTS; i++) {
            if (g_ui.net_hist[k][i] > peak) peak = g_ui.net_hist[k][i];
        }
    }
    if (s && peak > 0) {
        char buf[40];
        ui_rate_text(peak, num, sizeof(num), &unit);
        snprintf(buf, sizeof(buf), "peak %s %s", num, unit);
        set_text(s_peak, buf);
    } else {
        set_text(s_peak, "");  // a quiet minute has no peak: not the one before it
    }
    float scale = peak < 100 ? 100 : peak;
    for (int k = 0; k < 2; k++) {
        int32_t *ys = lv_chart_get_y_array(s_net_chart, s_net_ser[k]);
        for (int i = 0; i < UI_CHART_POINTS; i++) {
            float v = g_ui.net_hist[k][i];
            ys[i] = v < 0 ? LV_CHART_POINT_NONE : (int32_t)(1000.0f * v / scale);
        }
        lv_chart_set_x_start_point(s_net_chart, s_net_ser[k], 0);
        lv_chart_set_series_color(s_net_chart, s_net_ser[k], UI_HEX(stale ? TK.stale : k ? TK.info : TK.ok));
    }
    lv_chart_refresh(s_net_chart);
}

static void disk_refresh(const ui_stats_t *s, bool stale)
{
    const char *gb = "GB";
    char buf[40];
    float pct = disk_pct(s);
    if (pct < 0) {
        if (s && s->disk_total_gb > 0) {  // only the used part is unknown
            char total[16];
            ui_thousands((int)(s->disk_total_gb + 0.5f), total, sizeof(total));
            snprintf(buf, sizeof(buf), "%s / %s %s", UI_DASH, total, gb);
        }
        ui_value_text(s_disk_used, s && s->disk_total_gb > 0 ? buf : NULL, stale ? TK.text3 : TK.text);
        set_text(s_disk_pct, "");
        set_text(s_disk_free, "");
        lv_bar_set_value(s_disk_bar, 0, LV_ANIM_OFF);
        return;
    }
    snprintf(buf, sizeof(buf), "%d %%", clamp_pct(pct));
    set_text(s_disk_pct, buf);
    char used[16], total[16];
    ui_thousands((int)(s->disk_used_gb + 0.5f), used, sizeof(used));
    ui_thousands((int)(s->disk_total_gb + 0.5f), total, sizeof(total));
    snprintf(buf, sizeof(buf), "%s / %s %s", used, total, gb);
    ui_value_text(s_disk_used, buf, stale ? TK.text3 : TK.text);
    disk_free_text(s, buf, sizeof(buf));
    set_text(s_disk_free, buf);
    uint32_t c = stale ? TK.stale : pct >= 95 ? TK.hot : pct >= 85 ? TK.warn : TK.id[UI_ID_SYSTEM];
    lv_obj_set_style_bg_color(s_disk_bar, UI_HEX(c), LV_PART_INDICATOR);
    lv_bar_set_value(s_disk_bar, clamp_pct(pct), LV_ANIM_OFF);
}

static lv_obj_t *net_build(lv_obj_t *row)
{
    lv_obj_t *c = ui_card(row);
    lv_obj_set_height(c, LV_PCT(100));
    lv_obj_set_flex_grow(c, 3);
    ui_section(c, "NETWORK", TK.text2);
    s_peak = ui_label(c, FT.caption, TK.text3, "");
    lv_obj_align(s_peak, LV_ALIGN_TOP_RIGHT, 0, 0);
    lv_obj_t *d = s_down_icon = ui_icon(c, UI_GLYPH_DOWN, 24, TK.ok);
    lv_obj_set_pos(d, 0, 34);
    s_down = ui_label(c, FT.metric, TK.text, UI_DASH);
    lv_obj_set_pos(s_down, 32, 26);
    s_down_unit = ui_label(c, FT.label, TK.text2, "");
    lv_obj_t *u = s_up_icon = ui_icon(c, UI_GLYPH_UP, 20, TK.info);
    lv_obj_set_pos(u, 2, 80);
    s_up = ui_label(c, FT.heading, TK.text, UI_DASH);
    lv_obj_set_pos(s_up, 32, 78);
    s_net_chart = ui_sparkline(c, 100, 76, UI_CHART_POINTS, TK.ok);
    lv_chart_set_range(s_net_chart, LV_CHART_AXIS_PRIMARY_Y, 0, 1000);
    s_net_ser[0] = lv_chart_get_series_next(s_net_chart, NULL);
    s_net_ser[1] = lv_chart_add_series(s_net_chart, UI_HEX(TK.info), LV_CHART_AXIS_PRIMARY_Y);
    lv_chart_set_all_value(s_net_chart, s_net_ser[1], LV_CHART_POINT_NONE);
    return c;
}

static lv_obj_t *disk_build(lv_obj_t *row)
{
    lv_obj_t *c = ui_card(row);
    lv_obj_set_height(c, LV_PCT(100));
    lv_obj_set_flex_grow(c, 2);
    ui_section(c, "DISK", TK.text2);
    s_disk_pct = ui_label(c, FT.heading, TK.text2, "");
    lv_obj_align(s_disk_pct, LV_ALIGN_TOP_RIGHT, 0, -2);
    s_disk_used = ui_label(c, FT.title, TK.text, UI_DASH);
    lv_obj_set_pos(s_disk_used, 0, 30);
    s_disk_bar = ui_bar(c, TK.id[UI_ID_SYSTEM], TK.surface2);
    lv_obj_set_size(s_disk_bar, LV_PCT(100), 10);
    lv_obj_set_pos(s_disk_bar, 0, 72);
    s_disk_free = ui_label(c, FT.label, TK.text2, "");
    lv_obj_align(s_disk_free, LV_ALIGN_BOTTOM_LEFT, 0, 4);
    return c;
}

// ---- layout ---------------------------------------------------------------------------------
#define ROW1_H 244

static void layout_refresh(void)
{
    int kinds[SLOTS];
    slot_kinds(kinds);
    int n = 0;
    for (int i = 0; i < SLOTS; i++) {
        s_g[i].kind = kinds[i];
        ui_show(s_g[i].card, kinds[i] != K_NONE);
        n += kinds[i] != K_NONE;
        if (kinds[i] != K_NONE) set_text(s_g[i].name, kind_name(kinds[i]));
    }
    bool net = g_ui.caps & CAP_STATS_NET;
    bool disk = (g_ui.caps & CAP_STATS_DISK) && kinds[2] != K_DISK;
    ui_show(s_net, net);
    ui_show(s_disk, disk);
    bool bottom = net || disk;
    // Never had any stats: nothing to draw, say why instead.
    bool stale;
    s_none = stats(&stale) == NULL;
    s_none_online = g_ui.online;
    ui_show(s_row1, !s_none);
    ui_show(s_none_offline, s_none && !g_ui.online);
    ui_show(s_none_waiting, s_none && g_ui.online);
    ui_show(s_bottom, bottom && !s_none);
    int h1 = bottom ? ROW1_H : UI_BODY_H;
    lv_obj_set_height(lv_obj_get_parent(s_g[0].card), h1);
    lv_obj_set_y(s_bottom, ROW1_H + UI_GAP);
    lv_obj_set_height(s_bottom, UI_BODY_H - ROW1_H - UI_GAP);
    int w = n ? (UI_BODY_W - (n - 1) * UI_GAP) / n : UI_BODY_W;
    for (int i = 0; i < SLOTS; i++) {
        if (kinds[i] != K_NONE) gauge_place(&s_g[i], w, h1);
    }
    // The network chart takes what the rates leave.
    lv_obj_update_layout(s_bottom);
    int nw = lv_obj_get_content_width(s_net);
    lv_obj_set_size(s_net_chart, nw - 200 > 120 ? nw - 200 : 120, 76);
    lv_obj_align(s_net_chart, LV_ALIGN_BOTTOM_RIGHT, 0, 0);
    // The two views, and what of the header belongs to which.
    bool inet = g_ui.caps & CAP_INTERNET, on_net = net_view();
    ui_show(s_seg, inet && (g_ui.caps & PC_CAPS));
    ui_segmented_set(s_seg, on_net);
    ui_show(s_pc, !on_net);
    ui_show(s_pill, !on_net);
    // Beside the switch there is no room for the button with "Waiting for the computer" or "Last seen
    // 4 min ago": nothing is live then.
    ui_show(s_perf_btn, n > 0 && !on_net && !(inet && !g_ui.have_stats));
    s_live = g_ui.have_stats;
    ui_internet_show(on_net);
}

static void refresh(void);
static void view_cb(lv_event_t *e)
{
    s_want_net = (intptr_t)lv_event_get_user_data(e) == 1;
    layout_refresh();
    refresh();
}

static void perf_refresh(void);

static void refresh(void)
{
    if (!s_shown) {
        s_dirty = true;
        return;
    }
    s_dirty = false;
    bool stale;
    const ui_stats_t *s = stats(&stale);
    // The first stats arrived, or the computer came or went before any did.
    if ((s == NULL) != s_none || stale == s_live || (s_none && g_ui.online != s_none_online)) layout_refresh();
    for (int i = 0; i < SLOTS; i++) gauge_refresh(&s_g[i], s, stale);
    net_refresh(s, stale);
    disk_refresh(s, stale);
    char buf[48];
    uint32_t c;
    pill_text(buf, sizeof(buf), &c);
    ui_pill_set(s_pill, c, buf);
    ui_pulse(lv_obj_get_child(s_pill, 0), !s, UI_DUR_PULSE);
    ui_enable(s_perf_btn, s != NULL);
    perf_refresh();
}

// ---- performance mode -----------------------------------------------------------------------
#define PERF_TOP   60
#define PERF_COL_H 292
#define PERF_STRIP_Y (PERF_TOP + PERF_COL_H + UI_GAP)

static void perf_close_cb(lv_event_t *e)
{
    (void)e;
    perf_close();
}

static void perf_clock(void)
{
    if (!P.root) return;
    char buf[16];
    ui_clock_text(buf, sizeof(buf), NULL);
    set_text(P.clock, buf);
}

static void perf_col_make(perf_col_t *c, lv_obj_t *parent, int kind, int x, int w, int h)
{
    c->kind = kind;
    lv_obj_t *card = ui_rect(parent, x, PERF_TOP, w, h, TK.surface, UI_R_CARD);
    lv_obj_set_style_pad_all(card, UI_PAD_CARD + 2, 0);
    uint32_t col = kind_color(kind);
    c->name = ui_label(card, FT.title, col, kind_name(kind));
    c->temp = ui_label(card, FT.metric, TK.text2, "");
    lv_obj_align(c->temp, LV_ALIGN_TOP_RIGHT, 0, -6);
    c->value = ui_label(card, FT.display, TK.text, UI_DASH);
    lv_obj_set_style_text_letter_space(c->value, -2, 0);
    lv_obj_set_pos(c->value, -4, 22);
    c->unit = ui_label(card, FT.metric, TK.text2, "%");
    int iw = w - 2 * (UI_PAD_CARD + 2);
    c->bar = ui_bar(card, col, TK.surface2);
    lv_obj_set_size(c->bar, iw, 14);
    lv_obj_set_pos(c->bar, 0, 140);
    lv_obj_set_style_anim_duration(c->bar, 0, 0);
    c->sub = ui_label(card, FT.body, TK.text2, "");
    lv_obj_set_pos(c->sub, 0, 166);
    ui_one_line(c->sub, iw);
    int sh = h - 2 * (UI_PAD_CARD + 2) - 204;
    c->spark = NULL;
    if (kind != K_DISK && sh >= 30) {
        c->spark = ui_sparkline(card, iw, sh, UI_CHART_POINTS, col);
        lv_obj_set_pos(c->spark, 0, 204);
        lv_chart_set_div_line_count(c->spark, 3, 0);
        lv_obj_set_style_line_color(c->spark, UI_HEX(TK.line), LV_PART_MAIN);
        lv_obj_set_style_line_width(c->spark, 3, LV_PART_ITEMS);
        c->ser = lv_chart_get_series_next(c->spark, NULL);
    }
    c->extra = NULL;
    if (kind == K_DISK) {
        // The disk barely moves: its free space where the others have their trend.
        c->extra = ui_label(card, FT.metric, TK.text, "");
        lv_obj_set_pos(c->extra, 0, 210);
    }
}

static void perf_col_refresh(perf_col_t *c, const ui_stats_t *s, bool stale)
{
    int pct = clamp_pct(kind_pct(c->kind, s));
    uint32_t col = stale ? TK.stale : ui_load_color(pct, kind_color(c->kind));
    if (c->kind == K_DISK) col = stale ? TK.stale : kind_color(c->kind);
    char buf[40];
    if (pct < 0) {
        ui_value_text(c->value, NULL, TK.text);
        ui_show(c->unit, false);
        lv_bar_set_value(c->bar, 0, LV_ANIM_OFF);
    } else {
        lv_label_set_text_fmt(c->value, "%d", pct);
        ui_text_color(c->value, stale ? TK.text3 : pct >= UI_LOAD_WARN && c->kind != K_DISK ? col : TK.text);
        ui_show(c->unit, true);
        lv_obj_align_to(c->unit, c->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 4, -(FT.display->base_line - FT.metric->base_line));
        lv_bar_set_value(c->bar, pct, LV_ANIM_OFF);
    }
    lv_obj_set_style_bg_color(c->bar, UI_HEX(col), LV_PART_INDICATOR);
    float t = kind_temp(c->kind, s);
    if (c->kind == K_CPU || c->kind == K_GPU) {
        if (t < 0) snprintf(buf, sizeof(buf), "%s", UI_DASH);
        else snprintf(buf, sizeof(buf), "%d°", ui_degrees(t));
        set_text(c->temp, buf);
        ui_text_color(c->temp, stale ? TK.text3 : t >= 80 ? ui_temp_color(t) : TK.text);
    }
    kind_sub(c->kind, s, buf, sizeof(buf));
    set_text(c->sub, buf);
    if (c->extra) {
        disk_free_text(s, buf, sizeof(buf));
        set_text(c->extra, buf);
        ui_text_color(c->extra, stale ? TK.text3 : TK.text);
    }
    if (c->spark) {
        ui_chart_history(c->spark, c->ser, g_ui.hist[c->kind]);
        lv_chart_set_series_color(c->spark, c->ser, UI_HEX(col));
        lv_chart_refresh(c->spark);
    }
}

static void perf_refresh(void)
{
    if (!P.root) return;
    bool stale;
    const ui_stats_t *s = stats(&stale);
    for (int i = 0; i < SLOTS; i++) {
        if (P.col[i].kind != K_NONE) perf_col_refresh(&P.col[i], s, stale);
    }
    char buf[48];
    uint32_t c;
    pill_text(buf, sizeof(buf), &c);
    ui_pill_set(P.pill, c, buf);
    if (P.strip) {
        char num[16];
        const char *unit;
        for (int k = 0; k < 2; k++) {
            if (!P.cell[k]) continue;   // built only when stats.net is announced
            float v = !s ? -1 : k ? s->net_up_kbps : s->net_down_kbps;
            if (v < 0) {  // no stats, or the computer sent no speed
                ui_value_text(P.cell_val[k], NULL, TK.text);
                continue;
            }
            ui_rate_text(v, num, sizeof(num), &unit);
            snprintf(buf, sizeof(buf), "%s %s", num, unit);
            ui_value_text(P.cell_val[k], buf, stale ? TK.text3 : TK.text);
        }
        if (P.cell[2]) {
            int p = clamp_pct(disk_pct(s));
            if (p >= 0) snprintf(buf, sizeof(buf), "%d %%", p);
            ui_value_text(P.cell_val[2], p >= 0 ? buf : NULL, stale ? TK.text3 : TK.text);
        }
    }
}

static lv_obj_t *perf_cell(lv_obj_t *strip, int i, int x, int w, int glyph, uint32_t color, const char *name)
{
    lv_obj_t *cell = ui_box(strip);
    lv_obj_set_pos(cell, x, 0);
    lv_obj_set_size(cell, w, LV_PCT(100));
    if (glyph >= 0) {
        lv_obj_t *ic = ui_icon(cell, glyph, 28, color);
        lv_obj_align(ic, LV_ALIGN_LEFT_MID, 0, 0);
    } else {
        // The disk: a drive, from two rounded rectangles.
        lv_obj_t *b = ui_rect(cell, 0, 0, 28, 20, ui_mix(color, TK.surface, 30), 6);
        lv_obj_align(b, LV_ALIGN_LEFT_MID, 0, 0);
        ui_rect(b, 17, 7, 6, 6, color, 3);
    }
    lv_obj_t *l = ui_label(cell, FT.caption, TK.text2, name);
    int top = (UI_SCREEN_H - PERF_STRIP_Y - UI_MARGIN - 18 - lv_font_get_line_height(FT.metric)) / 2;
    lv_obj_set_pos(l, 44, top);
    P.cell_val[i] = ui_label(cell, FT.metric, TK.text, UI_DASH);
    lv_obj_set_pos(P.cell_val[i], 44, top + 18);
    P.cell[i] = cell;
    return cell;
}

static void perf_open_cb(lv_event_t *e)
{
    (void)e;
    if (P.root) return;
    memset(&P, 0, sizeof(P));
    lv_obj_t *r = ui_box(s_root);
    P.root = r;
    lv_obj_set_size(r, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(r, UI_HEX(TK.bg), 0);
    lv_obj_set_style_bg_opa(r, LV_OPA_COVER, 0);
    lv_obj_add_flag(r, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath takes a tap
    g_ui.hold_ambient |= UI_HOLD_PERF;

    // Top bar: name and mood on the left, the time and a close button on the right.
    lv_obj_t *ic = ui_icon(r, UI_GLYPH_BOLT, 26, TK.id[UI_ID_SYSTEM]);
    lv_obj_set_pos(ic, UI_MARGIN + 4, (PERF_TOP - 26) / 2);
    lv_obj_t *t = ui_section(r, "PERFORMANCE", TK.text2);
    lv_obj_set_style_text_font(t, FT.heading, 0);
    lv_obj_set_style_text_letter_space(t, 2, 0);
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, UI_MARGIN + 40, (PERF_TOP - lv_font_get_line_height(FT.heading)) / 2);
    P.pill = ui_pill(r, TK.ok, "");
    lv_obj_align_to(P.pill, t, LV_ALIGN_OUT_RIGHT_MID, 16, 0);
    lv_obj_t *x = ui_icon_btn(r, LV_SYMBOL_CLOSE, UI_TAP, UI_BTN_SECONDARY, perf_close_cb, NULL);
    lv_obj_set_style_bg_color(x, UI_HEX(TK.surface), 0);
    lv_obj_set_ext_click_area(x, 8);
    lv_obj_align(x, LV_ALIGN_TOP_RIGHT, -UI_MARGIN, (PERF_TOP - UI_TAP) / 2);
    P.clock = ui_label(r, FT.title, TK.text, "");
    lv_obj_align(P.clock, LV_ALIGN_TOP_RIGHT, -UI_MARGIN - UI_TAP - 20, (PERF_TOP - lv_font_get_line_height(FT.title)) / 2);

    int kinds[SLOTS], n = 0;
    slot_kinds(kinds);
    for (int i = 0; i < SLOTS; i++) n += kinds[i] != K_NONE;
    bool net = g_ui.caps & CAP_STATS_NET;
    bool disk = (g_ui.caps & CAP_STATS_DISK) && kinds[2] != K_DISK;
    bool strip = net || disk;
    int h = strip ? PERF_COL_H : UI_SCREEN_H - PERF_TOP - UI_MARGIN;
    int w = n ? (UI_SCREEN_W - 2 * UI_MARGIN - (n - 1) * UI_GAP) / n : 0, x0 = UI_MARGIN;
    for (int i = 0; i < SLOTS; i++) {
        P.col[i].kind = K_NONE;
        if (kinds[i] == K_NONE) continue;
        perf_col_make(&P.col[i], r, kinds[i], x0, w, h);
        x0 += w + UI_GAP;
    }
    if (strip) {
        P.strip = ui_rect(r, UI_MARGIN, PERF_STRIP_Y, UI_SCREEN_W - 2 * UI_MARGIN, UI_SCREEN_H - PERF_STRIP_Y - UI_MARGIN,
                          TK.surface, UI_R_CARD);
        lv_obj_set_style_pad_hor(P.strip, UI_PAD_CARD + 8, 0);
        int cells = (net ? 2 : 0) + (disk ? 1 : 0), cw = (UI_SCREEN_W - 2 * UI_MARGIN - 2 * (UI_PAD_CARD + 8)) / cells, k = 0;
        if (net) {
            perf_cell(P.strip, 0, cw * k++, cw, UI_GLYPH_DOWN, TK.ok, "Download");
            perf_cell(P.strip, 1, cw * k++, cw, UI_GLYPH_UP, TK.info, "Upload");
        }
        if (disk) perf_cell(P.strip, 2, cw * k++, cw, -1, TK.id[UI_ID_SYSTEM], "Disk");
    }
    perf_clock();
    perf_refresh();
}

static void perf_close(void)
{
    if (!P.root) return;
    lv_obj_delete(P.root);
    memset(&P, 0, sizeof(P));
    g_ui.hold_ambient &= (uint8_t)~UI_HOLD_PERF;
}

// ---- page -----------------------------------------------------------------------------------
static void build(lv_obj_t *body)
{
    memset(&P, 0, sizeof(P));
    s_shown = false;
    s_dirty = true;
    s_body = body;
    s_root = lv_obj_get_parent(body);
    s_pc = ui_box(body);
    lv_obj_set_size(s_pc, UI_BODY_W, UI_BODY_H);
    ui_internet_build(body);
    lv_obj_t *row = s_row1 = ui_card_row(s_pc, 0, ROW1_H);
    for (int i = 0; i < SLOTS; i++) gauge_make(&s_g[i], row);
    s_none_offline = ui_empty(s_pc, LV_SYMBOL_CHARGE, "Computer offline",
                              "System stats come from the Bureau app on your computer.");
    s_none_waiting = ui_empty(s_pc, LV_SYMBOL_CHARGE, "Waiting for stats",
                              "They arrive a few seconds after the Bureau app connects.");
    s_bottom = ui_card_row(s_pc, ROW1_H + UI_GAP, UI_BODY_H - ROW1_H - UI_GAP);
    s_net = net_build(s_bottom);
    s_disk = disk_build(s_bottom);

    // Header: the mood (or "last seen"), and the way into performance mode.
    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_SYSTEM);
    static const char *const VIEWS[] = {"Computer", "Internet"};
    s_seg = ui_segmented(actions, VIEWS, 2, 0, view_cb);
    lv_obj_set_width(s_seg, 224);
    s_pill = ui_pill(actions, TK.ok, "");
    s_perf_btn = ui_button(actions, "Performance", UI_BTN_SECONDARY, perf_open_cb, NULL);
    lv_obj_set_style_bg_color(s_perf_btn, UI_HEX(TK.surface), 0);
    layout_refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_STATS: refresh(); break;
    case UI_EV_ONLINE:
        refresh();
        ui_internet_event(ev);
        break;
    case UI_EV_INTERNET:
    case UI_EV_RESULT: ui_internet_event(ev); break;
    case UI_EV_LAYOUT:
        layout_refresh();
        if (P.root) perf_close();
        refresh();
        ui_internet_event(ev);
        break;
    case UI_EV_TICK:
        // Only the clock in performance mode and the "last seen" minutes move by themselves.
        perf_clock();
        if (s_shown && !g_ui.have_stats && g_ui.stats_ever) {
            char buf[48];
            uint32_t c;
            pill_text(buf, sizeof(buf), &c);
            if (strcmp(lv_label_get_text(lv_obj_get_child(s_pill, 1)), buf) != 0) ui_pill_set(s_pill, c, buf);
        }
        ui_internet_event(ev);
        break;
    case UI_EV_SHOW:
        s_shown = true;
        ui_internet_event(ev);
        if (s_dirty) refresh();
        break;
    case UI_EV_HIDE:
        s_shown = false;
        ui_pulse(lv_obj_get_child(s_pill, 0), false, UI_DUR_PULSE);
        perf_close();
        ui_internet_event(ev);
        break;
    case UI_EV_DESTROY:
        s_shown = false;
        ui_internet_event(ev);
        for (int i = 0; i < SLOTS; i++) lv_anim_delete(s_g[i].value, gauge_show);
        g_ui.hold_ambient &= (uint8_t)~UI_HOLD_PERF;
        memset(&P, 0, sizeof(P));  // the objects go with the screen
        break;
    default: break;
    }
}

const ui_page_t ui_page_system = {
    .name = "System", .key = "system", .glyph = UI_GLYPH_BOLT, .identity = UI_ID_SYSTEM,
    .setting = SET_TAB_SYSTEM,
    .caps = CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK | CAP_STATS_NET | CAP_INTERNET, .dock_rank = 4,
    .build = build, .event = event,
};
