// Agenda: days until coming events, and whether watched websites answer.
#include "ui_internal.h"

static lv_obj_t *s_events, *s_sites, *s_waiting;
static struct {
    lv_obj_t *row, *number, *title, *date;
} s_ev[UI_MAX_COUNTDOWNS];
static struct {
    lv_obj_t *row, *dot, *name, *status;
} s_site[UI_MAX_SITES];
static bool s_shown;

static void refresh(void)
{
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        ui_show(s_ev[i].row, i < g_ui.n_countdowns);
        if (i >= g_ui.n_countdowns) continue;
        const ui_countdown_t *e = &g_ui.countdowns[i];
        // The nearer the date, the warmer the number.
        uint32_t color = e->days <= 0 ? TK.hot : e->days <= 3 ? TK.warn : e->days <= 14 ? TK.text : TK.text2;
        lv_label_set_text_fmt(s_ev[i].number, "%d", e->days < 0 ? 0 : e->days);
        ui_text_color(s_ev[i].number, color);
        lv_label_set_text(s_ev[i].title, e->title);
        const char *month = ui_month(e->month - 1);
        if (e->days <= 0) lv_label_set_text(s_ev[i].date, TR("Today", "Aujourd'hui"));
        else if (e->days == 1) lv_label_set_text(s_ev[i].date, TR("Tomorrow", "Demain"));
        else if (g_ui.fr) lv_label_set_text_fmt(s_ev[i].date, "%d %s", e->day, month);
        else lv_label_set_text_fmt(s_ev[i].date, "%s %d", month, e->day);
    }
    for (int i = 0; i < UI_MAX_SITES; i++) {
        ui_show(s_site[i].row, i < g_ui.n_sites);
        if (i >= g_ui.n_sites) continue;
        const ui_site_t *site = &g_ui.sites[i];
        lv_label_set_text(s_site[i].name, site->name);
        ui_bg(s_site[i].dot, site->up ? TK.ok : TK.hot);
        if (site->up) lv_label_set_text_fmt(s_site[i].status, "%d ms", site->ms);
        else lv_label_set_text(s_site[i].status, TR("down", "hors ligne"));
        ui_text_color(s_site[i].status, site->up ? TK.text2 : TK.hot);
        // A site that is down has a pulsing dot while the page is open.
        ui_pulse(s_site[i].dot, s_shown && !site->up, 600);
    }
    // Each half shows only when the computer sends it; the other takes the room.
    ui_show(s_events, g_ui.n_countdowns > 0);
    ui_show(s_sites, g_ui.n_sites > 0);
    ui_show(s_waiting, g_ui.n_countdowns == 0 && g_ui.n_sites == 0);
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_waiting = ui_empty(body, LV_SYMBOL_BELL, TR("Nothing coming up", "Rien de prévu"),
                         TR("Add countdowns and websites in the Bureau app.", "Ajoutez des comptes à rebours et des sites dans l'app Bureau."));
    lv_obj_t *row = ui_card_row(body, 0, UI_BODY_H);

    // Countdowns: days left as a big number, then what it is and when.
    s_events = ui_card(row);
    lv_obj_set_height(s_events, LV_PCT(100));
    lv_obj_set_flex_grow(s_events, 1);
    ui_section(s_events, TR("DAYS LEFT", "JOURS RESTANTS"), TK.text2);
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        lv_obj_t *line = ui_box(s_events);
        lv_obj_set_size(line, LV_PCT(100), 52);
        lv_obj_set_pos(line, 0, 30 + i * 56);
        s_ev[i].row = line;
        s_ev[i].number = ui_label(line, FT.metric, TK.text, "");
        lv_obj_set_width(s_ev[i].number, 52);
        lv_obj_set_style_text_align(s_ev[i].number, LV_TEXT_ALIGN_RIGHT, 0);
        lv_obj_align(s_ev[i].number, LV_ALIGN_LEFT_MID, 0, 0);
        s_ev[i].title = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_ev[i].title, LV_PCT(100));
        lv_obj_set_style_pad_right(s_ev[i].title, 68, 0);  // leaves room for the number column
        lv_obj_set_pos(s_ev[i].title, 68, 0);
        s_ev[i].date = ui_label(line, FT.caption, TK.text2, "");
        lv_obj_set_pos(s_ev[i].date, 68, 28);
    }

    // Sites: a dot, the name, and how fast it answered (or that it didn't).
    s_sites = ui_card(row);
    lv_obj_set_height(s_sites, LV_PCT(100));
    lv_obj_set_flex_grow(s_sites, 1);
    ui_section(s_sites, TR("WEBSITES", "SITES WEB"), TK.text2);
    for (int i = 0; i < UI_MAX_SITES; i++) {
        lv_obj_t *line = ui_box(s_sites);
        lv_obj_set_size(line, LV_PCT(100), 52);
        lv_obj_set_pos(line, 0, 30 + i * 56);
        s_site[i].row = line;
        s_site[i].dot = ui_dot(line, 12, TK.ok);
        lv_obj_align(s_site[i].dot, LV_ALIGN_LEFT_MID, 2, 0);
        s_site[i].name = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_site[i].name, LV_PCT(100));
        lv_obj_set_style_pad_right(s_site[i].name, 116, 0);  // dot on the left, status on the right
        lv_obj_align(s_site[i].name, LV_ALIGN_LEFT_MID, 26, 0);
        s_site[i].status = ui_label(line, FT.label, TK.text2, "");
        lv_obj_align(s_site[i].status, LV_ALIGN_RIGHT_MID, 0, 0);
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_AGENDA: refresh(); break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        refresh();
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_AGENDA] && (g_ui.caps & (CAP_COUNTDOWNS | CAP_UPTIME)); }

const ui_page_t ui_page_agenda = {
    .name_en = "Agenda", .name_fr = "Agenda", .glyph = UI_GLYPH_BELL, .identity = UI_ID_AGENDA,
    .build = build, .event = event, .available = available,
};
