// Transit: metro line status and the next buses. In the header, a little bus
// fades in, pulls up at the stop, waits and drives off the screen while the page
// is open.
//
// What is shown is only what the companion sent: line status (with the full
// disruption text a tap away) and bus predictions. The board never makes up a
// metro time. Predictions are "minutes from when they were sent", so once they
// are older than UI_TRANSIT_STALE_S they turn grey and say how old they are. The words and
// what counts as old are the transit view's (ui_transit_view.c), shared with Home and Standby.
#include <stdio.h>
#include <string.h>

#include "ui_internal.h"
#include "ui_transit_view.h"

// The metro lines' map colours, in the order of UI_METRO_ID.
static const uint32_t LINE_COLOR[UI_TRANSIT_LINES] = {0x2DBE60, 0xF08A24, 0xFFD91A, 0x2E9BE6};

#define ROAD_W   400
#define ROAD_X   (UI_SCREEN_W - UI_MARGIN - ROAD_W)  // where the header puts the road
#define BUS_W    70
#define BUS_STOP (ROAD_W - 46 - BUS_W)  // where the bus waits: just before the sign
#define DEP_H    56

typedef struct {
    lv_obj_t *row, *disc, *name, *status, *more, *track, *train;
    int anim;  // what is animating now: LINE_ANIM_*
} line_row_t;
enum { LINE_ANIM_NONE, LINE_ANIM_TRAIN, LINE_ANIM_PULSE };
typedef struct {
    lv_obj_t *row, *badge, *route, *label, *next, *later;
} dep_row_t;

static lv_obj_t *s_metro, *s_buses, *s_waiting, *s_offline, *s_nodata, *s_road, *s_bus;
static ui_chip_t s_fresh;  // "Live" / "4 min old"
static line_row_t s_line[UI_TRANSIT_LINES];
static dep_row_t s_dep[UI_TRANSIT_DEPS];
static bool s_bus_driving, s_shown, s_stale;

static void bus_arrive(lv_anim_t *done);
static void opa_cb(void *obj, int32_t v) { lv_obj_set_style_opa(obj, (lv_opa_t)v, 0); }

// The bus pulls away from the stop and drives off the right edge of the screen...
static void bus_leave(lv_anim_t *done)
{
    (void)done;
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_bus);
    lv_anim_set_exec_cb(&a, ui_anim_x_cb);
    lv_anim_set_values(&a, BUS_STOP, ROAD_W + UI_MARGIN + 10);
    lv_anim_set_delay(&a, 1800);  // time spent at the stop
    lv_anim_set_duration(&a, 1500);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in);
    lv_anim_set_completed_cb(&a, bus_arrive);
    lv_anim_start(&a);
}

// ...then the next one fades in at the start of the road and slows down to the stop.
static void bus_arrive(lv_anim_t *done)
{
    lv_obj_set_x(s_bus, 0);
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_bus);
    lv_anim_set_exec_cb(&a, ui_anim_x_cb);
    lv_anim_set_values(&a, 0, BUS_STOP);
    lv_anim_set_delay(&a, done ? 900 : 0);
    lv_anim_set_duration(&a, 2600);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_set_completed_cb(&a, bus_leave);
    lv_anim_start(&a);
    lv_anim_set_exec_cb(&a, opa_cb);
    lv_anim_set_values(&a, LV_OPA_TRANSP, LV_OPA_COVER);
    lv_anim_set_duration(&a, 700);
    lv_anim_set_path_cb(&a, lv_anim_path_linear);
    lv_anim_set_completed_cb(&a, NULL);
    lv_obj_set_style_opa(s_bus, LV_OPA_TRANSP, 0);
    lv_anim_start(&a);
}

static int line_status(int i)
{
    ui_transit_metro_t v;
    ui_transit_metro(&g_ui.transit, i, &v);
    return v.status;
}

// Starts or stops the animations so they match what is on screen: the bus
// drives while the page is open; a line running normally has a little train
// gliding along its track; a disrupted line's disc pulses.
static void anim_refresh(void)
{
    bool active = ANIM && s_shown;
    bool drive = active && !lv_obj_has_flag(s_road, LV_OBJ_FLAG_HIDDEN);
    if (drive != s_bus_driving) {
        s_bus_driving = drive;
        lv_anim_delete(s_bus, ui_anim_x_cb);
        lv_anim_delete(s_bus, opa_cb);
        lv_obj_set_style_opa(s_bus, LV_OPA_COVER, 0);
        if (drive) bus_arrive(NULL);
        else lv_obj_set_x(s_bus, BUS_STOP);  // parked at the stop
    }
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        line_row_t *r = &s_line[i];
        int status = line_status(i);
        int32_t travel = lv_obj_get_width(r->track) - lv_obj_get_width(r->train);
        int want = !active                    ? LINE_ANIM_NONE
                   : status == UI_LINE_NORMAL ? LINE_ANIM_TRAIN
                   : status == UI_LINE_ALERT  ? LINE_ANIM_PULSE
                                              : LINE_ANIM_NONE;
        ui_show(r->track, status == UI_LINE_NORMAL);
        if (want == r->anim) continue;
        r->anim = want;
        lv_anim_delete(r->train, ui_anim_x_cb);
        ui_pulse(r->disc, false, 0);
        lv_obj_set_x(r->train, travel / 2);  // stopped mid-track
        if (want == LINE_ANIM_PULSE) {
            ui_pulse(r->disc, true, 800);
        } else if (want == LINE_ANIM_TRAIN) {
            lv_anim_t a;
            lv_anim_init(&a);
            lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
            lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
            lv_anim_set_var(&a, r->train);
            lv_anim_set_exec_cb(&a, ui_anim_x_cb);
            lv_anim_set_values(&a, 0, travel);
            lv_anim_set_duration(&a, 2400 + i * 450);  // each line at its own pace
            lv_anim_set_playback_duration(&a, 2400 + i * 450);
            lv_anim_set_repeat_delay(&a, 500);
            lv_anim_set_playback_delay(&a, 500);
            lv_anim_start(&a);
        }
    }
}

// A side view of a bus, built from rectangles and circles (70 x 38), facing right.
static void bus_make(lv_obj_t *road)
{
    s_bus = ui_box(road);
    lv_obj_set_size(s_bus, BUS_W, 38);
    lv_obj_set_pos(s_bus, BUS_STOP, 6);
    uint32_t body_c = TK.id[UI_ID_TRANSIT], glass = ui_mix(0xFFFFFF, body_c, 80);
    lv_obj_t *body = ui_rect(s_bus, 0, 0, BUS_W, 31, body_c, 8);
    for (int i = 0; i < 4; i++) ui_rect(body, 6 + i * 12, 5, 9, 9, glass, 2);  // windows
    ui_rect(body, 56, 5, 9, 13, glass, 3);                                       // windscreen
    ui_rect(body, 65, 22, 4, 4, TK.sun, 2);                                      // headlight
    for (int i = 0; i < 2; i++) {
        lv_obj_t *wheel = ui_rect(s_bus, i ? 49 : 9, 25, 13, 13, TK.bg, UI_R_FULL);
        lv_obj_set_style_border_width(wheel, 3, 0);
        lv_obj_set_style_border_color(wheel, UI_HEX(TK.text2), 0);
    }
}

// ---- disruption details ---------------------------------------------------------------------
static void line_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    ui_transit_metro_t v;
    ui_transit_metro(&g_ui.transit, i, &v);
    if (v.status != UI_LINE_ALERT) return;
    char title[48];
    snprintf(title, sizeof(title), "%s line", UI_METRO_NAME[i]);
    ui_dialog(title, v.line->text[0] ? v.line->text : "Service disrupted.", "Close", NULL,
              NULL, NULL);
}

// ---- refresh --------------------------------------------------------------------------------
static int age_s(void) { return ui_transit_age_s(&g_ui, ui_model_now()); }

static void dep_colors(int i, uint8_t tone)
{
    ui_text_color(s_dep[i].next, tone == UI_BUS_TONE_GREY ? TK.text3 : tone == UI_BUS_TONE_NOW ? TK.ok : TK.text);
    ui_text_color(s_dep[i].later, s_stale ? TK.text3 : TK.text2);
}

// "Live", or how old the predictions are once they are out of date.
static void fresh_refresh(void)
{
    char buf[48];
    bool stale = ui_transit_fresh_text(buf, sizeof(buf), age_s());
    ui_chip_set(&s_fresh, stale ? TK.warn : TK.ok, buf, stale ? TK.warn : TK.text2);
    if (stale == s_stale) return;
    s_stale = stale;
    for (int i = 0; i < g_ui.transit.n_deps && i < UI_TRANSIT_DEPS; i++) {
        ui_transit_bus_t b;
        ui_transit_bus(&g_ui.transit.deps[i], age_s(), 2, &b);
        dep_colors(i, b.tone);
    }
}

static void refresh(void)
{
    const ui_transit_t *tr = &g_ui.transit;
    s_stale = age_s() >= UI_TRANSIT_STALE_S;
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        line_row_t *r = &s_line[i];
        ui_transit_metro_t v;
        ui_transit_metro(tr, i, &v);
        int status = v.status;
        bool alert = status == UI_LINE_ALERT;
        lv_label_set_text(r->status, v.text);
        ui_text_color(r->status, alert ? TK.warn : status == UI_LINE_NORMAL ? TK.ok : TK.text3);
        // A disruption gets two lines and a way to read the rest.
        int lh = lv_font_get_line_height(FT.caption);
        lv_obj_set_height(r->status, alert ? 2 * lh : lh);
        ui_show(r->more, alert);
        lv_obj_set_style_opa(r->disc, status == UI_LINE_UNKNOWN ? LV_OPA_50 : LV_OPA_COVER, 0);
        if (alert) {
            lv_obj_add_flag(r->row, LV_OBJ_FLAG_CLICKABLE);
            ui_press_style(r->row, TK.surface, TK.press);
        } else {
            lv_obj_remove_flag(r->row, LV_OBJ_FLAG_CLICKABLE);
        }
    }
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_dep[i];
        ui_show(r->row, i < tr->n_deps);
        if (i >= tr->n_deps) continue;
        const ui_transit_dep_t *d = &tr->deps[i];
        ui_transit_bus_t b;
        ui_transit_bus(d, age_s(), 2, &b);
        lv_label_set_text(r->route, d->route);
        lv_label_set_text(r->label, d->label);
        // Soonest time large; the next one or two small underneath, with their unit.
        lv_label_set_text_fmt(r->next, "%s%s", b.min, b.unit ? " min" : "");
        const char *later = d->n_minutes ? b.then : "none coming";
        lv_label_set_text(r->later, later);
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, later[0] ? -10 : 0);
        dep_colors(i, b.tone);
    }

    // Each half can be switched off in Settings; one the companion didn't send stays hidden.
    bool metro = tr->n_lines > 0 && g_ui.set.on[SET_TRANSIT_METRO];
    bool buses = tr->n_deps > 0 && g_ui.set.on[SET_TRANSIT_BUSES];
    ui_show(s_metro, metro);
    ui_show(s_buses, buses);
    ui_show(s_road, buses);
    // Nothing to show: offline, not heard from yet, or the feed sent nothing.
    bool none = !metro && !buses;
    ui_show(s_offline, none && !g_ui.online);
    ui_show(s_waiting, none && g_ui.online && !g_ui.transit_tick);
    ui_show(s_nodata, none && g_ui.online && g_ui.transit_tick);
    // The destination gets whatever width the card has (more when the metro is hidden).
    lv_obj_update_layout(s_buses);
    int w = lv_obj_get_content_width(s_buses);
    for (int i = 0; i < tr->n_deps && i < UI_TRANSIT_DEPS; i++) {
        int tw = lv_obj_get_width(s_dep[i].next), lw = lv_obj_get_width(s_dep[i].later);
        ui_one_line(s_dep[i].label, w - 78 - (tw > lw ? tw : lw) - UI_SP_M);
    }
    fresh_refresh();
    anim_refresh();
}

// ---- building -------------------------------------------------------------------------------
static void build(lv_obj_t *body)
{
    s_bus_driving = s_shown = s_stale = false;
    for (int i = 0; i < UI_TRANSIT_LINES; i++) s_line[i].anim = LINE_ANIM_NONE;
    s_waiting = ui_empty(body, LV_SYMBOL_GPS, "Waiting for transit data",
                         "The computer sends it about once a minute.");
    s_nodata = ui_empty(body, LV_SYMBOL_WARNING, "Transit feed unavailable",
                        "The computer got nothing from the STM. It will try again.");
    s_offline = ui_empty(body, LV_SYMBOL_GPS, "Computer offline",
                         "Transit times come from the Bureau app on your computer.");

    // In the header: a road with a bus stop near its right end, running to the
    // screen's edge so the bus drives off the screen rather than into a wall. It
    // sits on the page itself, beside the header's actions.
    lv_obj_t *root = lv_obj_get_parent(ui_nav_header_actions(UI_TAB_TRANSIT));
    s_road = ui_box(root);
    lv_obj_set_size(s_road, ROAD_W + UI_MARGIN, 50);
    lv_obj_set_pos(s_road, ROAD_X, (UI_HEADER_H - 50) / 2 + 2);
    lv_obj_t *road = ui_rect(s_road, 0, 45, ROAD_W + UI_MARGIN, 3, TK.surface2, 0);
    lv_obj_set_style_radius(road, 2, 0);
    bus_make(s_road);
    // The sign stands in front of the bus.
    ui_rect(s_road, ROAD_W - 30, 14, 3, 31, TK.text3, 0);  // post
    lv_obj_t *sign = ui_rect(s_road, ROAD_W - 40, 2, 23, 23, TK.id[UI_ID_TRANSIT], 6);
    lv_obj_center(ui_label(sign, FT.icon_sm, ui_ink_on(TK.id[UI_ID_TRANSIT]), LV_SYMBOL_GPS));

    lv_obj_t *row = ui_card_row(body, 0, UI_BODY_H);

    // Metro: a disc in the line's colour with its number, the line's name, and its
    // status. A disrupted line shows two lines of the notice; tap for all of it.
    s_metro = ui_card(row);
    lv_obj_set_height(s_metro, LV_PCT(100));
    lv_obj_set_flex_grow(s_metro, 4);
    lv_obj_set_style_pad_hor(s_metro, UI_SP_S, 0);
    lv_obj_t *mt = ui_section(s_metro, "METRO", TK.text2);
    lv_obj_set_style_pad_left(mt, UI_SP_S, 0);
    lv_obj_set_flex_flow(s_metro, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(s_metro, 6, 0);
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        line_row_t *r = &s_line[i];
        r->row = ui_box(s_metro);
        lv_obj_set_size(r->row, LV_PCT(100), LV_SIZE_CONTENT);
        lv_obj_set_style_radius(r->row, UI_R_CHIP, 0);
        lv_obj_set_style_pad_all(r->row, UI_SP_S, 0);
        lv_obj_set_style_min_height(r->row, UI_TAP_L, 0);
        lv_obj_add_event_cb(r->row, line_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        r->disc = ui_dot(r->row, 40, LINE_COLOR[i]);
        lv_obj_set_pos(r->disc, 0, 0);
        lv_obj_center(ui_label(r->disc, FT.heading, 0x111111, UI_METRO_ID[i]));
        // To the right of the name: a short track with a train on it.
        r->track = ui_box(r->row);
        lv_obj_set_size(r->track, 80, 10);
        lv_obj_align(r->track, LV_ALIGN_TOP_RIGHT, 0, 8);
        ui_rect(r->track, 0, 4, 80, 2, TK.surface2, 0);
        r->train = ui_rect(r->track, 28, 0, 24, 10, LINE_COLOR[i], UI_R_FULL);
        r->name = ui_label(r->row, FT.heading, TK.text, UI_METRO_NAME[i]);
        lv_obj_set_pos(r->name, 54, -1);
        // "Details ›" where the train would be.
        r->more = ui_label(r->row, FT.caption, TK.text2, "Details \xE2\x80\xBA");
        lv_obj_align(r->more, LV_ALIGN_TOP_RIGHT, 0, 2);
        r->status = ui_label(r->row, FT.caption, TK.text3, UI_DASH);
        lv_obj_set_pos(r->status, 54, 26);
        lv_obj_set_size(r->status, LV_PCT(100), lv_font_get_line_height(FT.caption));
        lv_obj_set_style_pad_right(r->status, 54, 0);  // width is 100% minus the disc
        lv_label_set_long_mode(r->status, LV_LABEL_LONG_DOT);
    }

    // Buses: route badge, where it goes, minutes until the next ones.
    s_buses = ui_card(row);
    lv_obj_set_height(s_buses, LV_PCT(100));
    lv_obj_set_flex_grow(s_buses, 5);
    ui_section(s_buses, "NEXT BUSES", TK.text2);
    ui_chip_make(&s_fresh, s_buses, -1);
    lv_obj_align(s_fresh.obj, LV_ALIGN_TOP_RIGHT, 0, 0);
    uint32_t ident = TK.id[UI_ID_TRANSIT];
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_dep[i];
        r->row = ui_box(s_buses);
        lv_obj_set_size(r->row, LV_PCT(100), DEP_H - 4);
        lv_obj_set_pos(r->row, 0, 30 + i * DEP_H);
        r->badge = ui_rect(r->row, 0, 0, 64, 38, TK.fill_tiles ? ident : ui_mix(ident, TK.surface, 20), 10);
        lv_obj_align(r->badge, LV_ALIGN_LEFT_MID, 0, 0);
        r->route = ui_label(r->badge, FT.heading, TK.fill_tiles ? ui_ink_on(ident) : ident, "");
        lv_obj_center(r->route);
        r->label = ui_label(r->row, FT.body, TK.text, "");
        ui_one_line(r->label, 176);
        lv_obj_align(r->label, LV_ALIGN_LEFT_MID, 78, 0);
        r->next = ui_label(r->row, FT.title, TK.text, "");
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, 0);
        r->later = ui_label(r->row, FT.caption, TK.text2, "");
        lv_obj_align(r->later, LV_ALIGN_RIGHT_MID, 0, 15);
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_TRANSIT:
    case UI_EV_ONLINE:
    case UI_EV_LAYOUT: refresh(); break;
    case UI_EV_TICK:
        if (g_ui.transit.n_deps) fresh_refresh();
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        anim_refresh();
        break;
    default: break;
    }
}

// With both of its sections switched off there is nothing to show.
static bool available(void) { return g_ui.set.on[SET_TRANSIT_METRO] || g_ui.set.on[SET_TRANSIT_BUSES]; }

const ui_page_t ui_page_transit = {
    .name = "Transit", .key = "transit", .glyph = UI_GLYPH_BUS, .identity = UI_ID_TRANSIT,
    .setting = SET_TAB_TRANSIT, .caps = CAP_TRANSIT, .dock_rank = 5,
    .build = build, .event = event, .available = available,
};
