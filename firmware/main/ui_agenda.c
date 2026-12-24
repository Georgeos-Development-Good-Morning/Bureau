// Agenda: days until coming events, and whether watched websites answer.
//
// Events: a little calendar leaf (month, day), the title, the weekday, and the
// days left. Today and tomorrow stand out (the leaf filled, the row tinted).
// Websites: up with how fast they answered (slow in amber), down (the site answered
// with an error or refused: the row turns red and says so), or "Check failed" (the
// companion couldn't find out: DNS or a timeout on its side) in a neutral amber with
// no alarm. Older companions only say up / down, so there "down" covers both.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_agenda_view.h"
#include "ui_internal.h"
#include "ui_summary.h"

#define EV_H   54
#define SITE_H 54
#define LEAF   46

static lv_obj_t *s_events, *s_sites, *s_waiting, *s_offline;
static ui_chip_t s_site_sum;
static struct {
    lv_obj_t *row, *leaf, *mon, *day, *title, *when, *num, *unit;
} s_ev[UI_MAX_COUNTDOWNS];
static struct {
    lv_obj_t *row, *dot, *name, *detail, *pill, *pill_text, *ms;
} s_site[UI_MAX_SITES];
static bool s_shown;

// A tone of the view (ui_agenda_view.h) as a theme colour.
static uint32_t tone(uint8_t t)
{
    switch (t) {
    case UI_AG_TONE_TEXT2: return TK.text2;
    case UI_AG_TONE_TEXT3: return TK.text3;
    case UI_AG_TONE_OK: return TK.ok;
    case UI_AG_TONE_WARN: return TK.warn;
    case UI_AG_TONE_HOT: return TK.hot;
    case UI_AG_TONE_AGENDA: return TK.id[UI_ID_AGENDA];
    default: return TK.text;
    }
}

static void events_refresh(void)
{
    time_t now = time(NULL);
    struct tm now_tm;
    localtime_r(&now, &now_tm);
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        ui_show(s_ev[i].row, i < g_ui.n_countdowns);
        if (i >= g_ui.n_countdowns) continue;
        const ui_countdown_t *e = &g_ui.countdowns[i];
        ui_agenda_event_t v;
        ui_agenda_event(e, &now_tm, &v);
        uint32_t hi = v.hi ? tone(v.hi) : 0;
        uint32_t row_bg = hi ? ui_mix(hi, TK.surface, TK.dark ? 12 : 9) : TK.surface;
        ui_bg(s_ev[i].row, row_bg);
        lv_obj_set_style_bg_opa(s_ev[i].row, hi ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
        uint32_t leaf_bg = hi ? hi : TK.surface2;
        ui_bg(s_ev[i].leaf, leaf_bg);
        ui_text_color(s_ev[i].mon, hi ? ui_ink_on(hi) : TK.id[UI_ID_AGENDA]);
        ui_text_color(s_ev[i].day, hi ? ui_ink_on(hi) : TK.text);
        lv_label_set_text(s_ev[i].mon, v.mon);
        lv_label_set_text(s_ev[i].day, v.day);
        if (!v.day_known && !hi) ui_text_color(s_ev[i].day, TK.text3);
        lv_label_set_text(s_ev[i].title, e->title);

        lv_label_set_text(s_ev[i].when, v.when);
        ui_text_color(s_ev[i].when, tone(v.when_tone));
        lv_obj_set_style_text_font(s_ev[i].when, v.when_big ? FT.heading : FT.caption, 0);

        ui_show(s_ev[i].num, v.num_shown);
        ui_show(s_ev[i].unit, v.unit_shown);
        if (!v.num_known) {
            ui_value_text(s_ev[i].num, NULL, TK.text);
        } else {
            lv_label_set_text(s_ev[i].num, v.num);
            ui_text_color(s_ev[i].num, tone(v.num_tone));
        }
        lv_label_set_text(s_ev[i].unit, v.unit);
    }
}

static void sites_refresh(void)
{
    const ui_sites_t sum = ui_summary_sites(&g_ui);
    for (int i = 0; i < UI_MAX_SITES; i++) {
        ui_show(s_site[i].row, i < g_ui.n_sites);
        if (i >= g_ui.n_sites) {
            ui_pulse(s_site[i].dot, false, 0);  // a hidden row (the list got shorter) stops breathing
            continue;
        }
        ui_agenda_site_t v;
        ui_agenda_site(&g_ui.sites[i], &v);
        lv_label_set_text(s_site[i].name, g_ui.sites[i].name);
        ui_bg(s_site[i].dot, tone(v.dot));
        // Down: the row goes red and says it in a pill; the dot pulses while the page is open.
        // Check failed: no alarm, an amber dot and "—" where the time would be.
        lv_obj_set_style_bg_opa(s_site[i].row, v.down ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
        ui_bg(s_site[i].row, ui_mix(TK.hot, TK.surface, TK.dark ? 14 : 10));
        ui_show(s_site[i].pill, v.down);
        ui_show(s_site[i].ms, v.ms_shown);
        lv_label_set_text(s_site[i].ms, v.ms);
        ui_text_color(s_site[i].ms, tone(v.ms_tone));
        lv_label_set_text(s_site[i].detail, v.detail);
        ui_text_color(s_site[i].detail, tone(v.detail_tone));
        ui_pulse(s_site[i].dot, s_shown && v.down, 600);
    }
    char buf[48];
    uint8_t dot, text;
    ui_agenda_sites_chip(&sum, g_ui.n_sites, buf, sizeof(buf), &dot, &text);
    ui_chip_set(&s_site_sum, tone(dot), buf, tone(text));
}

static void refresh(void)
{
    events_refresh();
    sites_refresh();
    // Each half shows only when the computer sends it; the other takes the room.
    bool none = g_ui.n_countdowns == 0 && g_ui.n_sites == 0;
    ui_show(s_events, g_ui.n_countdowns > 0);
    ui_show(s_sites, g_ui.n_sites > 0);
    ui_show(s_waiting, none && g_ui.online);
    ui_show(s_offline, none && !g_ui.online);
}

static lv_obj_t *half(lv_obj_t *row, int grow, const char *title)
{
    lv_obj_t *c = ui_card(row);
    lv_obj_set_height(c, LV_PCT(100));
    lv_obj_set_flex_grow(c, grow);
    lv_obj_set_style_pad_hor(c, UI_SP_S, 0);
    lv_obj_t *t = ui_section(c, title, TK.text2);
    lv_obj_set_pos(t, UI_SP_S, 0);
    return c;
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_waiting = ui_empty(body, LV_SYMBOL_BELL, "Nothing coming up",
                         "Add countdowns and websites to watch in the Bureau app.");
    s_offline = ui_empty(body, LV_SYMBOL_BELL, "Computer offline",
                         "Countdowns and website checks come from the Bureau app.");
    lv_obj_t *row = ui_card_row(body, 0, UI_BODY_H);

    // Countdowns.
    s_events = half(row, 11, "COMING UP");
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        lv_obj_t *line = ui_box(s_events);
        lv_obj_set_size(line, LV_PCT(100), EV_H);
        lv_obj_set_pos(line, 0, 28 + i * (EV_H + 2));
        lv_obj_set_style_radius(line, UI_R_CHIP, 0);
        lv_obj_set_style_pad_hor(line, UI_SP_S, 0);
        s_ev[i].row = line;
        lv_obj_t *leaf = ui_rect(line, 0, 0, LEAF, LEAF, TK.surface2, 12);
        lv_obj_align(leaf, LV_ALIGN_LEFT_MID, 0, 0);
        s_ev[i].leaf = leaf;
        s_ev[i].mon = ui_label(leaf, FT.caption, TK.id[UI_ID_AGENDA], "");
        lv_obj_set_style_text_letter_space(s_ev[i].mon, 1, 0);
        lv_obj_align(s_ev[i].mon, LV_ALIGN_TOP_MID, 0, 3);
        lv_obj_set_style_text_font(s_ev[i].mon, FT.caption, 0);
        s_ev[i].day = ui_label(leaf, FT.heading, TK.text, "");
        lv_obj_align(s_ev[i].day, LV_ALIGN_BOTTOM_MID, 0, -2);
        s_ev[i].title = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_ev[i].title, LV_PCT(100));
        lv_obj_set_style_pad_right(s_ev[i].title, LEAF + 12 + 64, 0);  // leaf on the left, days on the right
        lv_obj_set_pos(s_ev[i].title, LEAF + 12, 4);
        s_ev[i].when = ui_label(line, FT.caption, TK.text2, "");
        lv_obj_set_pos(s_ev[i].when, LEAF + 12, 29);
        s_ev[i].num = ui_label(line, FT.title, TK.text, "");
        lv_obj_align(s_ev[i].num, LV_ALIGN_RIGHT_MID, 0, -8);
        s_ev[i].unit = ui_label(line, FT.caption, TK.text2, "");
        lv_obj_align(s_ev[i].unit, LV_ALIGN_RIGHT_MID, 0, 14);
    }

    // Websites.
    s_sites = half(row, 9, "WEBSITES");
    ui_chip_make(&s_site_sum, s_sites, -1);
    lv_obj_align(s_site_sum.obj, LV_ALIGN_TOP_RIGHT, -UI_SP_S, 0);
    for (int i = 0; i < UI_MAX_SITES; i++) {
        lv_obj_t *line = ui_box(s_sites);
        lv_obj_set_size(line, LV_PCT(100), SITE_H);
        lv_obj_set_pos(line, 0, 28 + i * (SITE_H + 2));
        lv_obj_set_style_radius(line, UI_R_CHIP, 0);
        lv_obj_set_style_pad_hor(line, UI_SP_M, 0);
        s_site[i].row = line;
        s_site[i].dot = ui_dot(line, 12, TK.ok);
        lv_obj_align(s_site[i].dot, LV_ALIGN_LEFT_MID, 0, 0);
        s_site[i].name = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_site[i].name, LV_PCT(100));
        lv_obj_set_style_pad_right(s_site[i].name, 24 + 84, 0);  // dot on the left, status on the right
        lv_obj_set_pos(s_site[i].name, 24, 4);
        s_site[i].detail = ui_label(line, FT.caption, TK.text2, "");
        lv_obj_set_pos(s_site[i].detail, 24, 29);
        s_site[i].ms = ui_label(line, FT.label, TK.text2, "");
        lv_obj_align(s_site[i].ms, LV_ALIGN_RIGHT_MID, 0, 0);
        s_site[i].pill = ui_rect(line, 0, 0, 10, 28, TK.hot, UI_R_FULL);
        lv_obj_set_size(s_site[i].pill, LV_SIZE_CONTENT, 28);
        lv_obj_set_style_pad_hor(s_site[i].pill, 12, 0);
        lv_obj_align(s_site[i].pill, LV_ALIGN_RIGHT_MID, 0, 0);
        s_site[i].pill_text = ui_label(s_site[i].pill, FT.caption, ui_ink_on(TK.hot), "DOWN");
        lv_obj_set_style_text_letter_space(s_site[i].pill_text, 1, 0);
        lv_obj_center(s_site[i].pill_text);
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_AGENDA:
    case UI_EV_ONLINE: refresh(); break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        sites_refresh();
        break;
    default: break;
    }
}

const ui_page_t ui_page_agenda = {
    .name = "Agenda", .key = "agenda", .glyph = UI_GLYPH_BELL, .identity = UI_ID_AGENDA,
    .setting = SET_TAB_AGENDA, .caps = CAP_COUNTDOWNS | CAP_UPTIME, .dock_rank = 6,
    .build = build, .event = event,
};
