// System's Internet view: how the computer's connection is doing.
//
//   [ CONNECTION  latency, jitter, loss, the last samples ][ STATUS     ]
//   [ SPEED TEST  down, up, ping, "Run test"              ][ DATA USED  ]
//
// The words and choices are ui_internet_view.c's; this paints them. A gap in the chart is a
// sample that got no answer. The speed test is asked of the computer (action internet/speedtest);
// the button is busy from the tap until the computer says the test is over.
#include <stdio.h>
#include <string.h>

#include "ui_actions.h"
#include "ui_age.h"
#include "ui_internal.h"
#include "ui_internet_view.h"

#define TEST_ID "speedtest"
#define ROW1_H  220
#define ROW2_H  (UI_BODY_H - ROW1_H - UI_GAP)
#define CHART_H 92

static lv_obj_t *s_net_root, *s_cards, *s_offline, *s_waiting;
static ui_metric_t s_latency, s_down, s_up, s_ping;
static lv_obj_t *s_jitter, *s_loss, *s_peak, *s_chart;
static lv_chart_series_t *s_ser;
static lv_obj_t *s_dot, *s_status, *s_since, *s_drop, *s_drop_for;
static lv_obj_t *s_tested, *s_btn, *s_note, *s_today, *s_month;
static bool s_chart_stale;      // the chart is drawn grey
static bool s_visible, s_live;  // this view is the one chosen; the page is open

static uint32_t tone_color(uint8_t tone)
{
    switch (tone) {
    case UI_NET_TONE_PLAIN: return TK.text2;
    case UI_NET_TONE_TEXT: return TK.text;
    case UI_NET_TONE_OK: return TK.ok;
    case UI_NET_TONE_WARN: return TK.warn;
    case UI_NET_TONE_HOT: return TK.hot;
    default: return TK.text3;
    }
}

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

static void amount_set(ui_metric_t *m, const ui_net_amount_t *a, uint32_t color)
{
    ui_metric_color(m, color);
    ui_metric_set(m, a->unit[0] ? a->value : NULL, a->unit);
    ui_text_color(m->unit, color == TK.text3 ? TK.text3 : TK.text2);
}

static void chart_refresh(const ui_internet_t *d, const ui_internet_view_t *v)
{
    int32_t *ys = lv_chart_get_y_array(s_chart, s_ser);
    int gap = UI_NET_SAMPLES - d->n_hist;  // the newest is at the right
    for (int i = 0; i < UI_NET_SAMPLES; i++) {
        int ms = i < gap ? -1 : d->hist[i - gap];
        ys[i] = ms < 0 ? LV_CHART_POINT_NONE : ms;
    }
    lv_chart_set_range(s_chart, LV_CHART_AXIS_PRIMARY_Y, 0, v->scale);
    lv_chart_set_x_start_point(s_chart, s_ser, 0);
    lv_chart_set_series_color(s_chart, s_ser, UI_HEX(v->stale ? TK.stale : TK.id[UI_ID_SYSTEM]));
    s_chart_stale = v->stale;
    lv_chart_refresh(s_chart);
}

// `samples`: the message changed, not only the time.
static void refresh(bool samples)
{
    if (!s_visible || !s_live) return;
    bool have = g_ui.internet_tick != 0;
    ui_show(s_cards, have);
    ui_show(s_offline, !have && !g_ui.online);
    ui_show(s_waiting, !have && g_ui.online);
    if (!have) return;
    const ui_internet_t *d = &g_ui.internet;
    ui_internet_view_t v;
    ui_internet_view(d, ui_age_s(lv_tick_get(), g_ui.internet_tick), ui_actions_find(UI_ACT_INTERNET, TEST_ID)->state, &v);
    uint32_t text = v.stale ? TK.text3 : TK.text;

    amount_set(&s_latency, &v.latency, tone_color(v.latency_tone));
    set_text(s_jitter, v.jitter);
    ui_text_color(s_jitter, d->jitter_ms < 0 ? TK.text3 : text);
    set_text(s_loss, v.loss);
    ui_text_color(s_loss, tone_color(v.loss_tone));
    set_text(s_peak, v.peak);
    if (samples || v.stale != s_chart_stale) chart_refresh(d, &v);

    uint32_t status = tone_color(v.status_tone);
    ui_bg(s_dot, status);
    set_text(s_status, v.status);
    ui_text_color(s_status, v.status_tone == UI_NET_TONE_OK ? TK.text : status);
    set_text(s_since, v.since);
    set_text(s_drop, v.drop);
    ui_text_color(s_drop, d->online < 0 && !d->has_drop ? TK.text3 : text);
    set_text(s_drop_for, v.drop_for);

    amount_set(&s_down, &v.down, TK.text);
    amount_set(&s_up, &v.up, TK.text);
    amount_set(&s_ping, &v.ping, TK.text);
    set_text(s_tested, v.tested);
    set_text(ui_btn_label(s_btn), v.button);
    ui_enable(s_btn, v.can_test);
    set_text(s_note, v.note);
    ui_text_color(s_note, tone_color(v.note_tone));

    set_text(s_today, v.today);
    ui_text_color(s_today, d->today_mb < 0 ? TK.text3 : text);
    set_text(s_month, v.month);
    ui_text_color(s_month, d->month_mb < 0 ? TK.text3 : text);
}

static void test_cb(lv_event_t *e)
{
    (void)e;
    if (!g_ui.online) return;
    ui_actions_send(UI_ACT_INTERNET, TEST_ID);
    refresh(false);
}

// ---- building -------------------------------------------------------------------------------
static lv_obj_t *card(lv_obj_t *row, int grow, const char *title)
{
    lv_obj_t *c = ui_card(row);
    lv_obj_set_height(c, LV_PCT(100));
    lv_obj_set_flex_grow(c, grow);
    ui_section(c, title, TK.text2);
    return c;
}

// A caption over its value.
static lv_obj_t *field(lv_obj_t *c, int x, int y, const char *name)
{
    lv_obj_set_pos(ui_label(c, FT.caption, TK.text2, name), x, y);
    lv_obj_t *v = ui_label(c, FT.heading, TK.text, UI_DASH);
    lv_obj_set_pos(v, x, y + 20);
    return v;
}

static void speed_field(lv_obj_t *c, ui_metric_t *m, int x, const char *name)
{
    lv_obj_set_pos(ui_label(c, FT.caption, TK.text2, name), x, 28);
    ui_metric_make(m, c, FT.title, FT.caption, TK.text);
    ui_metric_pos(m, x, 46);
}

static lv_obj_t *data_row(lv_obj_t *c, int y, const char *name)
{
    lv_obj_set_pos(ui_label(c, FT.label, TK.text2, name), 0, y + 4);
    lv_obj_t *v = ui_label(c, FT.title, TK.text, UI_DASH);
    lv_obj_align(v, LV_ALIGN_TOP_RIGHT, 0, y);
    return v;
}

void ui_internet_build(lv_obj_t *body)
{
    s_net_root = ui_box(body);
    lv_obj_set_size(s_net_root, UI_BODY_W, UI_BODY_H);
    ui_show(s_net_root, false);
    s_visible = s_live = false;
    s_cards = ui_box(s_net_root);
    lv_obj_set_size(s_cards, UI_BODY_W, UI_BODY_H);

    lv_obj_t *row = ui_card_row(s_cards, 0, ROW1_H);
    lv_obj_t *c = card(row, 3, "CONNECTION");
    s_peak = ui_label(c, FT.caption, TK.text3, "");
    lv_obj_align(s_peak, LV_ALIGN_TOP_RIGHT, 0, 0);
    ui_metric_make(&s_latency, c, FT.hero, FT.label, TK.text);
    ui_metric_pos(&s_latency, 0, 26);
    s_jitter = field(c, 200, 34, "Jitter");
    s_loss = field(c, 312, 34, "Loss");
    s_chart = ui_sparkline(c, 100, CHART_H, UI_NET_SAMPLES, TK.id[UI_ID_SYSTEM]);
    lv_obj_set_width(s_chart, LV_PCT(100));
    lv_obj_align(s_chart, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    // A dot per sample, as thick as the line: one between two that were lost has no line to show it.
    lv_obj_set_style_width(s_chart, UI_CHART_LINE_W + 1, LV_PART_INDICATOR);
    lv_obj_set_style_height(s_chart, UI_CHART_LINE_W + 1, LV_PART_INDICATOR);
    s_ser = lv_chart_get_series_next(s_chart, NULL);

    c = card(row, 2, "STATUS");
    s_dot = ui_dot(c, 12, TK.text3);
    lv_obj_set_pos(s_dot, 0, 41);
    s_status = ui_label(c, FT.title, TK.text, UI_DASH);
    lv_obj_set_pos(s_status, 22, 32);
    s_since = ui_label(c, FT.label, TK.text2, "");
    lv_obj_set_pos(s_since, 22, 64);
    s_drop = field(c, 0, 110, "Last drop");
    s_drop_for = ui_label(c, FT.label, TK.text2, "");
    lv_obj_set_pos(s_drop_for, 0, 157);

    row = ui_card_row(s_cards, ROW1_H + UI_GAP, ROW2_H);
    c = card(row, 3, "SPEED TEST");
    s_tested = ui_label(c, FT.caption, TK.text3, "");
    lv_obj_align(s_tested, LV_ALIGN_TOP_RIGHT, 0, 0);
    speed_field(c, &s_down, 0, "Download");
    speed_field(c, &s_up, 150, "Upload");
    speed_field(c, &s_ping, 300, "Ping");
    s_btn = ui_button(c, "Run test", UI_BTN_SECONDARY, test_cb, NULL);
    lv_obj_set_width(s_btn, 148);
    lv_obj_set_style_pad_hor(s_btn, 0, 0);
    lv_obj_align(s_btn, LV_ALIGN_BOTTOM_LEFT, 0, 4);
    s_note = ui_label(c, FT.caption, TK.text3, "");
    lv_obj_align(s_note, LV_ALIGN_BOTTOM_LEFT, 164, -10);

    c = card(row, 2, "DATA USED");
    s_today = data_row(c, 30, "Today");
    s_month = data_row(c, 70, "This month");
    lv_obj_align(ui_label(c, FT.caption, TK.text3, "Local network included"), LV_ALIGN_BOTTOM_LEFT, 0, 4);

    s_offline = ui_empty(s_net_root, LV_SYMBOL_WIFI, "The computer isn't connected", "Its connection shows here once it is.");
    s_waiting = ui_empty(s_net_root, LV_SYMBOL_WIFI, "Measuring...", "The first numbers take a few seconds.");
}

void ui_internet_show(bool on)
{
    if (on == s_visible) return;
    s_visible = on;
    ui_show(s_net_root, on);
    refresh(true);
}

void ui_internet_event(int ev)
{
    switch (ev) {
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_live = ev == UI_EV_SHOW;
        refresh(true);
        break;
    case UI_EV_INTERNET:
    case UI_EV_LAYOUT:
    case UI_EV_ONLINE: refresh(true); break;
    case UI_EV_TICK: refresh(false); break;
    case UI_EV_RESULT: {
        const ui_act_t *a = ui_actions_answer();
        if (a && a->kind == UI_ACT_INTERNET && a->state == ACT_REFUSED) {
            char msg[96];
            const char *why = ui_reason_text(a->reason);
            snprintf(msg, sizeof(msg), why[0] ? "Speed test not started · %s" : "Speed test not started%s", why);
            ui_toast(msg, TK.warn);
        }
        refresh(false);
        break;
    }
    case UI_EV_DESTROY: s_visible = s_live = false; break;
    default: break;
    }
}
