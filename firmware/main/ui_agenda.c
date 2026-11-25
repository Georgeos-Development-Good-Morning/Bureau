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

#include "ui_internal.h"

#define EV_H   54
#define SITE_H 54
#define LEAF   46
#define SLOW_MS 1000

static lv_obj_t *s_events, *s_sites, *s_waiting, *s_offline, *s_site_sum, *s_site_sum_dot, *s_site_sum_text;
static struct {
    lv_obj_t *row, *leaf, *mon, *day, *title, *when, *num, *unit;
} s_ev[UI_MAX_COUNTDOWNS];
static struct {
    lv_obj_t *row, *dot, *name, *detail, *pill, *pill_text, *ms;
} s_site[UI_MAX_SITES];
static bool s_shown;

static const char *mon_short(int m)
{
    static const char *const EN[12] = {"JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"};
    static const char *const FR[12] = {"JANV", "FÉVR", "MARS", "AVR", "MAI", "JUIN", "JUIL", "AOÛT", "SEPT", "OCT", "NOV", "DÉC"};
    if (m < 1 || m > 12) return "";
    return g_ui.fr ? FR[m - 1] : EN[m - 1];
}

static void events_refresh(void)
{
    time_t now = time(NULL);
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        ui_show(s_ev[i].row, i < g_ui.n_countdowns);
        if (i >= g_ui.n_countdowns) continue;
        const ui_countdown_t *e = &g_ui.countdowns[i];
        int days = e->days < 0 ? 0 : e->days;
        bool today = days == 0, tomorrow = days == 1;
        // Today: red; tomorrow: amber; this week: normal; later: quieter.
        uint32_t hi = today ? TK.hot : tomorrow ? TK.warn : 0;
        uint32_t row_bg = hi ? ui_mix(hi, TK.surface, TK.dark ? 12 : 9) : TK.surface;
        ui_bg(s_ev[i].row, row_bg);
        lv_obj_set_style_bg_opa(s_ev[i].row, hi ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
        uint32_t leaf_bg = hi ? hi : TK.surface2;
        ui_bg(s_ev[i].leaf, leaf_bg);
        ui_text_color(s_ev[i].mon, hi ? ui_ink_on(hi) : TK.id[UI_ID_AGENDA]);
        ui_text_color(s_ev[i].day, hi ? ui_ink_on(hi) : TK.text);
        lv_label_set_text(s_ev[i].mon, mon_short(e->month));
        lv_label_set_text_fmt(s_ev[i].day, "%d", e->day);
        lv_label_set_text(s_ev[i].title, e->title);

        // The weekday, from today's date and the days left.
        char when[48];
        if (today) snprintf(when, sizeof(when), "%s", TR("Today", "Aujourd'hui"));
        else if (tomorrow) snprintf(when, sizeof(when), "%s", TR("Tomorrow", "Demain"));
        else {
            time_t t = now + (time_t)days * 86400;
            struct tm tm;
            localtime_r(&t, &tm);
            snprintf(when, sizeof(when), "%s", ui_weekday(tm.tm_wday));
            if (g_ui.fr && when[0] >= 'a' && when[0] <= 'z') when[0] -= 'a' - 'A';
        }
        lv_label_set_text(s_ev[i].when, when);
        ui_text_color(s_ev[i].when, hi ? hi : TK.text2);
        lv_obj_set_style_text_font(s_ev[i].when, hi ? FT.heading : FT.caption, 0);

        // Days left on the right; not for today (the row already says it).
        ui_show(s_ev[i].num, !today);
        ui_show(s_ev[i].unit, !today);
        lv_label_set_text_fmt(s_ev[i].num, "%d", days);
        ui_text_color(s_ev[i].num, tomorrow ? TK.warn : days <= 7 ? TK.text : TK.text2);
        lv_label_set_text(s_ev[i].unit, days == 1 ? TR("day", "jour") : TR("days", "jours"));
    }
}

static void sites_refresh(void)
{
    int down = 0, failed = 0;
    for (int i = 0; i < UI_MAX_SITES; i++) {
        ui_show(s_site[i].row, i < g_ui.n_sites);
        if (i >= g_ui.n_sites) continue;
        const ui_site_t *site = &g_ui.sites[i];
        bool up = site->state == UI_SITE_UP, is_down = site->state == UI_SITE_DOWN;
        bool unknown = site->state == UI_SITE_ERROR, slow = up && site->ms >= SLOW_MS;
        down += is_down;
        failed += unknown;
        lv_label_set_text(s_site[i].name, site->name);
        ui_bg(s_site[i].dot, up ? (slow ? TK.warn : TK.ok) : is_down ? TK.hot : TK.warn);
        // Down: the row goes red and says it in a pill; the dot pulses while the page is open.
        // Check failed: no alarm, an amber dot and "—" where the time would be.
        lv_obj_set_style_bg_opa(s_site[i].row, is_down ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
        ui_bg(s_site[i].row, ui_mix(TK.hot, TK.surface, TK.dark ? 14 : 10));
        ui_show(s_site[i].pill, is_down);
        ui_show(s_site[i].ms, !is_down);
        if (up && site->ms > 0) lv_label_set_text_fmt(s_site[i].ms, "%d ms", site->ms);
        else lv_label_set_text(s_site[i].ms, UI_DASH);
        ui_text_color(s_site[i].ms, slow ? TK.warn : unknown ? TK.text3 : TK.text2);
        lv_label_set_text(s_site[i].detail, is_down   ? TR("Not answering", "Ne répond pas")
                                            : unknown ? TR("Check failed", "Vérification impossible")
                                            : slow    ? TR("Up · slow", "En ligne · lent")
                                                      : TR("Up", "En ligne"));
        ui_text_color(s_site[i].detail, is_down ? TK.hot : slow || unknown ? TK.warn : TK.text2);
        ui_pulse(s_site[i].dot, s_shown && is_down, 600);
    }
    // Card heading: everything fine, how many are down, or how many couldn't be checked.
    char buf[48];
    if (down) snprintf(buf, sizeof(buf), TR("%d down", "%d hors ligne"), down);
    else if (failed) snprintf(buf, sizeof(buf), g_ui.fr ? (failed > 1 ? "%d non vérifiés" : "%d non vérifié") : "%d not checked", failed);
    else if (g_ui.n_sites == 1) snprintf(buf, sizeof(buf), "%s", TR("Up", "En ligne"));
    else snprintf(buf, sizeof(buf), TR("All %d up", "Les %d en ligne"), g_ui.n_sites);
    lv_label_set_text(s_site_sum_text, buf);
    ui_bg(s_site_sum_dot, down ? TK.hot : failed ? TK.warn : TK.ok);
    ui_text_color(s_site_sum_text, down ? TK.hot : failed ? TK.warn : TK.text2);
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
    s_waiting = ui_empty(body, LV_SYMBOL_BELL, TR("Nothing coming up", "Rien de prévu"),
                         TR("Add countdowns and websites to watch in the Bureau app.",
                            "Ajoutez des comptes à rebours et des sites à surveiller dans l'app Bureau."));
    s_offline = ui_empty(body, LV_SYMBOL_BELL, TR("Computer offline", "Ordinateur hors ligne"),
                         TR("Countdowns and website checks come from the Bureau app.",
                            "Comptes à rebours et sites viennent de l'app Bureau."));
    lv_obj_t *row = ui_card_row(body, 0, UI_BODY_H);

    // Countdowns.
    s_events = half(row, 11, TR("COMING UP", "À VENIR"));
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
    s_sites = half(row, 9, TR("WEBSITES", "SITES WEB"));
    s_site_sum = ui_hbox(s_sites, 6);
    lv_obj_align(s_site_sum, LV_ALIGN_TOP_RIGHT, -UI_SP_S, 0);
    s_site_sum_dot = ui_dot(s_site_sum, 8, TK.ok);
    s_site_sum_text = ui_label(s_site_sum, FT.caption, TK.text2, "");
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
        s_site[i].pill_text = ui_label(s_site[i].pill, FT.caption, ui_ink_on(TK.hot), TR("DOWN", "EN PANNE"));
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

static bool available(void) { return g_ui.set.on[SET_TAB_AGENDA] && (g_ui.caps & (CAP_COUNTDOWNS | CAP_UPTIME)); }

const ui_page_t ui_page_agenda = {
    .name_en = "Agenda", .name_fr = "Agenda", .glyph = UI_GLYPH_BELL, .identity = UI_ID_AGENDA,
    .build = build, .event = event, .available = available,
};
