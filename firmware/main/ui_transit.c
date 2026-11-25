// Transit: metro line status and the next buses. In the header, a little bus
// drives in, waits at the stop and drives off while the page is open.
#include <string.h>

#include "ui_internal.h"

// The four metro lines, in the order they are listed, with their map colours.
static const char *const LINE_ID[UI_TRANSIT_LINES] = {"1", "2", "4", "5"};
static const uint32_t LINE_COLOR[UI_TRANSIT_LINES] = {0x2DBE60, 0xF08A24, 0xFFD91A, 0x2E9BE6};

#define ROAD_W   400
#define BUS_W    70
#define BUS_STOP (ROAD_W - 40 - BUS_W)  // where the bus waits: just before the sign

typedef struct {
    lv_obj_t *disc, *name, *status, *track, *train;
    int anim;  // what is animating now: LINE_ANIM_*
} line_row_t;
enum { LINE_ANIM_NONE, LINE_ANIM_TRAIN, LINE_ANIM_PULSE };
typedef struct {
    lv_obj_t *row, *route, *label, *next, *later;
} dep_row_t;

static lv_obj_t *s_metro, *s_buses, *s_waiting, *s_road, *s_bus;
static line_row_t s_line[UI_TRANSIT_LINES];
static dep_row_t s_dep[UI_TRANSIT_DEPS];
static bool s_bus_driving, s_shown;

static void bus_arrive(lv_anim_t *done);

// The bus pulls away from the stop and drives off to the right...
static void bus_leave(lv_anim_t *done)
{
    (void)done;
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_bus);
    lv_anim_set_exec_cb(&a, ui_anim_x_cb);
    lv_anim_set_values(&a, BUS_STOP, ROAD_W + 10);
    lv_anim_set_delay(&a, 1800);  // time spent at the stop
    lv_anim_set_duration(&a, 1700);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in);
    lv_anim_set_completed_cb(&a, bus_arrive);
    lv_anim_start(&a);
}

// ...then the next one comes in from the left and slows down to the stop.
static void bus_arrive(lv_anim_t *done)
{
    lv_obj_set_x(s_bus, -BUS_W - 10);
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_bus);
    lv_anim_set_exec_cb(&a, ui_anim_x_cb);
    lv_anim_set_values(&a, -BUS_W - 10, BUS_STOP);
    lv_anim_set_delay(&a, done ? 900 : 0);
    lv_anim_set_duration(&a, 2600);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_set_completed_cb(&a, bus_leave);
    lv_anim_start(&a);
}

static int line_status(int i)
{
    for (int k = 0; k < g_ui.transit.n_lines; k++) {
        if (strcmp(g_ui.transit.lines[k].id, LINE_ID[i]) == 0) return g_ui.transit.lines[k].status;
    }
    return UI_LINE_UNKNOWN;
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
        ui_show(r->track, status != UI_LINE_UNKNOWN);
        ui_bg(r->train, status == UI_LINE_ALERT ? TK.warn : LINE_COLOR[i]);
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

static void refresh(void)
{
    const ui_transit_t *tr = &g_ui.transit;
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        const ui_transit_line_t *line = NULL;
        for (int k = 0; k < tr->n_lines; k++) {
            if (strcmp(tr->lines[k].id, LINE_ID[i]) == 0) line = &tr->lines[k];
        }
        int status = line ? line->status : UI_LINE_UNKNOWN;
        lv_label_set_text(s_line[i].status, status == UI_LINE_ALERT    ? line->text
                                            : status == UI_LINE_NORMAL ? TR("Normal service", "Service normal")
                                                                       : UI_DASH);
        ui_text_color(s_line[i].status, status == UI_LINE_ALERT ? TK.warn : status == UI_LINE_NORMAL ? TK.ok : TK.text3);
        // A disruption gets up to three lines; the rows below make room.
        int lines = status == UI_LINE_ALERT ? 3 : 1;
        lv_obj_set_height(s_line[i].status, lines * lv_font_get_line_height(FT.caption));
    }
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_dep[i];
        ui_show(r->row, i < tr->n_deps);
        if (i >= tr->n_deps) continue;
        const ui_transit_dep_t *d = &tr->deps[i];
        lv_label_set_text(r->route, d->route);
        lv_label_set_text(r->label, d->label);
        // Soonest time large; the next one or two small underneath.
        if (d->n_minutes == 0) lv_label_set_text(r->next, UI_DASH);
        else if (d->minutes[0] < 1) lv_label_set_text(r->next, TR("Now", "Maint."));
        else lv_label_set_text_fmt(r->next, "%d min", d->minutes[0]);
        // A bus about to arrive stands out in green.
        ui_text_color(r->next, !d->n_minutes ? TK.text3 : d->minutes[0] <= 1 ? TK.ok : TK.text);
        if (d->n_minutes >= 3) lv_label_set_text_fmt(r->later, "%d · %d", d->minutes[1], d->minutes[2]);
        else if (d->n_minutes == 2) lv_label_set_text_fmt(r->later, "%d", d->minutes[1]);
        else lv_label_set_text(r->later, "");
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, d->n_minutes >= 2 ? -11 : 0);
    }


    // Each half can be switched off in Settings.
    bool metro = tr->n_lines > 0 && g_ui.set.on[SET_TRANSIT_METRO];
    bool buses = tr->n_deps > 0 && g_ui.set.on[SET_TRANSIT_BUSES];
    ui_show(s_metro, metro);
    ui_show(s_buses, buses);
    ui_show(s_road, buses);
    ui_show(s_waiting, !metro && !buses);
    // The destination gets whatever width the card has (more when the metro is hidden).
    lv_obj_update_layout(s_buses);
    for (int i = 0; i < tr->n_deps; i++) {
        lv_obj_set_width(s_dep[i].label, lv_obj_get_content_width(s_dep[i].row) - 76 - 96);
    }
    anim_refresh();
}

static void build(lv_obj_t *body)
{
    s_bus_driving = s_shown = false;
    for (int i = 0; i < UI_TRANSIT_LINES; i++) s_line[i].anim = LINE_ANIM_NONE;
    s_waiting = ui_empty(body, LV_SYMBOL_GPS, TR("Waiting for transit data", "En attente des données de transport"), NULL);

    // In the header: a road with a bus stop at its right end.
    s_road = ui_box(ui_nav_header_actions(UI_TAB_TRANSIT));
    lv_obj_set_size(s_road, ROAD_W, 50);
    ui_rect(s_road, 0, 45, ROAD_W, 3, TK.surface2, 0);              // the road
    ui_rect(s_road, ROAD_W - 24, 14, 3, 31, TK.text3, 0);            // sign post
    lv_obj_t *sign = ui_rect(s_road, ROAD_W - 34, 2, 23, 23, TK.id[UI_ID_TRANSIT], 6);
    lv_obj_center(ui_label(sign, FT.icon_sm, ui_ink_on(TK.id[UI_ID_TRANSIT]), LV_SYMBOL_GPS));
    bus_make(s_road);

    lv_obj_t *row = ui_card_row(body, 0, UI_BODY_H);

    // Metro: a disc in the line's colour with its number, the line's name, and
    // its status (up to two lines of text when disrupted).
    static const char *const NAMES_EN[UI_TRANSIT_LINES] = {"Green", "Orange", "Yellow", "Blue"};
    static const char *const NAMES_FR[UI_TRANSIT_LINES] = {"Verte", "Orange", "Jaune", "Bleue"};
    s_metro = ui_card(row);
    lv_obj_set_height(s_metro, LV_PCT(100));
    lv_obj_set_flex_grow(s_metro, 4);
    ui_section(s_metro, TR("METRO", "MÉTRO"), TK.text2);
    lv_obj_set_flex_flow(s_metro, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(s_metro, 18, 0);
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        lv_obj_t *line = ui_box(s_metro);
        lv_obj_set_size(line, LV_PCT(100), LV_SIZE_CONTENT);
        lv_obj_t *disc = ui_dot(line, 40, LINE_COLOR[i]);
        lv_obj_set_pos(disc, 0, 2);
        lv_obj_center(ui_label(disc, FT.heading, 0x111111, LINE_ID[i]));
        s_line[i].disc = disc;
        // To the right of the name: a short track with a train on it.
        lv_obj_t *track = ui_box(line);
        lv_obj_set_size(track, 96, 10);
        lv_obj_align(track, LV_ALIGN_TOP_RIGHT, 0, 9);
        ui_rect(track, 0, 4, 96, 2, TK.surface2, 0);
        s_line[i].track = track;
        s_line[i].train = ui_rect(track, 36, 0, 24, 10, LINE_COLOR[i], UI_R_FULL);
        s_line[i].name = ui_label(line, FT.heading, TK.text, g_ui.fr ? NAMES_FR[i] : NAMES_EN[i]);
        lv_obj_set_pos(s_line[i].name, 54, 0);
        s_line[i].status = ui_label(line, FT.caption, TK.text3, UI_DASH);
        lv_obj_set_pos(s_line[i].status, 54, 28);
        lv_obj_set_size(s_line[i].status, LV_PCT(100), lv_font_get_line_height(FT.caption));
        lv_obj_set_style_pad_right(s_line[i].status, 54, 0);  // width is 100% minus the disc
        lv_label_set_long_mode(s_line[i].status, LV_LABEL_LONG_DOT);
    }

    // Buses: route badge, where it goes, minutes until the next ones.
    s_buses = ui_card(row);
    lv_obj_set_height(s_buses, LV_PCT(100));
    lv_obj_set_flex_grow(s_buses, 5);
    ui_section(s_buses, TR("NEXT BUSES", "PROCHAINS BUS"), TK.text2);
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_dep[i];
        r->row = ui_box(s_buses);
        lv_obj_set_size(r->row, LV_PCT(100), 52);
        lv_obj_set_pos(r->row, 0, 30 + i * 56);
        uint32_t ident = TK.id[UI_ID_TRANSIT];
        lv_obj_t *badge = ui_rect(r->row, 0, 0, 62, 36, TK.fill_tiles ? ident : ui_mix(ident, TK.surface, 20), 10);
        lv_obj_align(badge, LV_ALIGN_LEFT_MID, 0, 0);
        r->route = ui_label(badge, FT.heading, TK.fill_tiles ? ui_ink_on(ident) : ident, "");
        lv_obj_center(r->route);
        r->label = ui_label(r->row, FT.body, TK.text, "");
        ui_one_line(r->label, 176);
        lv_obj_align(r->label, LV_ALIGN_LEFT_MID, 76, 0);
        r->next = ui_label(r->row, FT.heading, TK.text, "");
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, 0);
        r->later = ui_label(r->row, FT.caption, TK.text2, "");
        lv_obj_align(r->later, LV_ALIGN_RIGHT_MID, 0, 14);
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_TRANSIT:
    case UI_EV_LAYOUT: refresh(); break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        anim_refresh();
        break;
    default: break;
    }
}

static bool available(void)
{
    return g_ui.set.on[SET_TAB_TRANSIT] && (g_ui.caps & CAP_TRANSIT) &&
           (g_ui.set.on[SET_TRANSIT_METRO] || g_ui.set.on[SET_TRANSIT_BUSES]);
}

const ui_page_t ui_page_transit = {
    .name_en = "Transit", .name_fr = "Transport", .glyph = UI_GLYPH_BUS, .identity = UI_ID_TRANSIT,
    .build = build, .event = event, .available = available,
};
