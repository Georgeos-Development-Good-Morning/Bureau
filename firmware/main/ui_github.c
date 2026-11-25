// GitHub: the contribution chart (with months and weekdays), the year's total
// and streak, open work and CI.
//
// Unknown counts (-1) show "—", never 0. With nothing from GitHub the page says
// why it may be: the computer is away, it is still waiting, or (after a while)
// that the token in the Bureau app may need renewing.
#include <stdio.h>
#include <time.h>

#include "ui_internal.h"

#define GH_CELL  16
#define GH_GAP   4
#define GH_STEP  (GH_CELL + GH_GAP)
#define DAYS_W   38   // weekday labels left of the chart
#define MONTHS_H 22   // month labels above it
#define TOP_H    204
#define WAIT_MS  (20 * 1000)  // after this long online with nothing, suspect the token

static lv_obj_t *s_user, *s_grid, *s_total, *s_total_text, *s_streak, *s_streak_text, *s_count[3], *s_count_sub[3],
    *s_ci_card, *s_waiting, *s_nodata, *s_offline, *s_top, *s_row, *s_ci_none;
static struct {
    lv_obj_t *row, *repo, *chip, *chip_dot, *chip_text;
} s_ci[UI_GH_REPOS];
static int s_cols;  // columns of the chart drawn so far (it sweeps in when the page opens)
static bool s_shown;
static uint32_t s_wait_from;

// The chart is one object that paints its squares and labels itself: 140
// separate objects would be far heavier than 140 rectangles.
static void grid_draw(lv_event_t *e)
{
    static const char *const MON_EN[12] = {"Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"};
    static const char *const MON_FR[12] = {"janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."};
    static const char *const DAY_EN[3] = {"Mon", "Wed", "Fri"};
    static const char *const DAY_FR[3] = {"lun.", "mer.", "ven."};
    uint32_t g = TK.id[UI_ID_GITHUB];
    uint32_t base = TK.surface2;
    const uint32_t shade[5] = {base, ui_mix(g, base, 30), ui_mix(g, base, 55), ui_mix(g, base, 78), g};
    const ui_github_t *gh = &g_ui.github;
    lv_obj_t *obj = lv_event_get_target(e);
    lv_layer_t *layer = lv_event_get_layer(e);
    lv_area_t area;
    lv_obj_get_coords(obj, &area);
    int x0 = area.x1 + DAYS_W, y0 = area.y1 + MONTHS_H;

    lv_draw_label_dsc_t ld;
    lv_draw_label_dsc_init(&ld);
    ld.font = FT.caption;
    ld.color = UI_HEX(TK.text3);
    for (int k = 0; k < 3; k++) {  // Monday, Wednesday, Friday rows
        lv_area_t a = {area.x1, y0 + (1 + 2 * k) * GH_STEP - 2, area.x1 + DAYS_W - 4, y0 + (2 + 2 * k) * GH_STEP};
        ld.text = g_ui.fr ? DAY_FR[k] : DAY_EN[k];
        lv_draw_label(layer, &ld, &a);
    }

    // Months over the column where each starts. The last column is this week.
    int first = UI_GH_WEEKS - gh->n_weeks;  // short history sits at the right
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    time_t week0 = now - (time_t)tm.tm_wday * 86400;  // this week's Sunday
    int last_mon = -1, last_x = -1000;
    for (int w = 0; w < gh->n_weeks; w++) {
        time_t t = week0 - (time_t)(gh->n_weeks - 1 - w) * 7 * 86400;
        struct tm wt;
        localtime_r(&t, &wt);
        int x = x0 + (first + w) * GH_STEP;
        // A month is named over its first column (the first column only if the month starts in it).
        bool starts = last_mon < 0 ? wt.tm_mday <= 7 : wt.tm_mon != last_mon;
        if (starts && x - last_x >= 3 * GH_STEP) {
            lv_area_t a = {x, area.y1, x + 60, area.y1 + MONTHS_H};
            ld.text = g_ui.fr ? MON_FR[wt.tm_mon] : MON_EN[wt.tm_mon];
            lv_draw_label(layer, &ld, &a);
            last_x = x;
        }
        last_mon = wt.tm_mon;
    }

    lv_draw_rect_dsc_t dsc;
    lv_draw_rect_dsc_init(&dsc);
    dsc.radius = 4;
    dsc.bg_opa = LV_OPA_COVER;
    for (int w = 0; w < gh->n_weeks && w < s_cols; w++) {
        for (int d = 0; d < gh->days[w] && d < 7; d++) {
            lv_area_t cell;
            cell.x1 = x0 + (first + w) * GH_STEP;
            cell.y1 = y0 + d * GH_STEP;
            cell.x2 = cell.x1 + GH_CELL - 1;
            cell.y2 = cell.y1 + GH_CELL - 1;
            dsc.bg_color = UI_HEX(shade[gh->level[w][d] > 4 ? 4 : gh->level[w][d]]);
            lv_draw_rect(layer, &dsc, &cell);
        }
    }
}

static void cols_cb(void *obj, int32_t v)
{
    s_cols = v;
    lv_obj_invalidate(obj);
}

// When the page opens, the chart sweeps in from the left. A CI run in progress
// has a pulsing dot while the page is open.
static void anim_refresh(bool opened)
{
    if (s_shown && opened && ANIM) {
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_grid);
        lv_anim_set_exec_cb(&a, cols_cb);
        lv_anim_set_values(&a, 0, UI_GH_WEEKS);
        lv_anim_set_duration(&a, 700);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);
    } else if (!lv_anim_get(s_grid, cols_cb)) {
        cols_cb(s_grid, UI_GH_WEEKS);
    }
    for (int i = 0; i < UI_GH_REPOS; i++) {
        bool pulse = s_shown && i < g_ui.github.n_ci && g_ui.github.ci[i].status == UI_CI_RUNNING;
        ui_pulse(s_ci[i].chip_dot, pulse, 700);
    }
}

static bool have_data(void)
{
    const ui_github_t *g = &g_ui.github;
    // An all-zero model is what "nothing received" looks like (the board clears it when the computer goes).
    return g->n_weeks > 0 || g->n_ci > 0 || g->user[0] || g->total > 0 || g->prs > 0 || g->reviews > 0 || g->issues > 0;
}

// Nothing to show: say which of the three reasons it most likely is.
static void empty_refresh(void)
{
    bool have = have_data();
    bool waited = g_ui.online && s_wait_from && lv_tick_elaps(s_wait_from) >= WAIT_MS;
    ui_show(s_offline, !have && !g_ui.online);
    ui_show(s_waiting, !have && g_ui.online && !waited);
    ui_show(s_nodata, !have && g_ui.online && waited);
}

static void refresh(void)
{
    const ui_github_t *g = &g_ui.github;
    bool have = have_data();
    ui_show(s_top, have);
    ui_show(s_row, have);
    empty_refresh();
    if (g->user[0]) lv_label_set_text_fmt(s_user, "@%s", g->user);
    else lv_label_set_text(s_user, "");
    ui_show(s_grid, g->n_weeks > 0);

    char buf[24];
    snprintf(buf, sizeof(buf), "%d", g->total);
    ui_value_text(s_total, g->n_weeks > 0 || g->total > 0 ? buf : NULL, TK.text);
    lv_label_set_text_fmt(s_streak, "%d", g->streak);
    ui_text_color(s_streak, g->streak ? TK.warn : TK.text3);
    lv_label_set_text(s_streak_text, g->streak == 1 ? TR("day streak", "jour de suite") : TR("day streak", "jours de suite"));
    lv_obj_align_to(s_streak_text, s_streak, LV_ALIGN_OUT_RIGHT_BOTTOM, 8, -5);

    const int counts[3] = {g->prs, g->reviews, g->issues};
    for (int i = 0; i < 3; i++) {
        snprintf(buf, sizeof(buf), "%d", counts[i]);
        // Unknown: "—". Review requests waiting on you stand out.
        ui_value_text(s_count[i], counts[i] < 0 ? NULL : buf,
                      counts[i] == 0 ? TK.text2 : i == 1 ? TK.warn : TK.text);
    }
    lv_label_set_text(s_count_sub[1], g->reviews > 0 ? TR("waiting on you", "vous attendent") : "");

    // CI: a chip per repository. Unknown is said plainly, in grey.
    const uint32_t ci_color[4] = {TK.text3, TK.ok, TK.hot, TK.warn};
    const char *ci_text[4] = {TR("Unknown", "Inconnu"), TR("Passing", "Réussi"), TR("Failing", "Échec"),
                              TR("Running", "En cours")};
    ui_show(s_ci_none, g->n_ci == 0);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        ui_show(s_ci[i].row, i < g->n_ci);
        if (i >= g->n_ci) continue;
        int st = g->ci[i].status;
        if (st < 0 || st > 3) st = UI_CI_UNKNOWN;
        lv_label_set_text(s_ci[i].repo, g->ci[i].repo);
        lv_label_set_text(s_ci[i].chip_text, ci_text[st]);
        ui_text_color(s_ci[i].chip_text, st == UI_CI_UNKNOWN ? TK.text2 : ci_color[st]);
        ui_bg(s_ci[i].chip_dot, ci_color[st]);
        ui_bg(s_ci[i].chip, st == UI_CI_UNKNOWN ? TK.surface2 : ui_mix(ci_color[st], TK.surface, TK.dark ? 16 : 12));
    }
    lv_obj_invalidate(s_grid);
    anim_refresh(false);
}

static void build(lv_obj_t *body)
{
    static const char *const EN[3] = {"Pull requests", "Reviews", "Issues"};
    static const char *const FR[3] = {"Pull requests", "Revues", "Issues"};
    static const char *const EN2[3] = {"opened by you", "", "assigned to you"};
    static const char *const FR2[3] = {"ouvertes par vous", "", "qui vous sont assignées"};
    s_shown = false;
    s_wait_from = lv_tick_get() | 1;
    s_user = ui_label(ui_nav_header_actions(UI_TAB_GITHUB), FT.label, TK.text2, "");
    ui_one_line(s_user, 300);
    lv_obj_set_style_text_align(s_user, LV_TEXT_ALIGN_RIGHT, 0);
    s_waiting = ui_empty(body, LV_SYMBOL_REFRESH, TR("Waiting for GitHub", "En attente de GitHub"),
                         TR("The computer sends it every few minutes.", "L'ordinateur l'envoie toutes les quelques minutes."));
    s_nodata = ui_empty(body, LV_SYMBOL_WARNING, TR("Nothing from GitHub", "Rien de GitHub"),
                        TR("If this lasts, the GitHub token in the Bureau app may have expired.",
                           "Si cela dure, le jeton GitHub de l'app Bureau a peut-être expiré."));
    s_offline = ui_empty(body, LV_SYMBOL_REFRESH, TR("Computer offline", "Ordinateur hors ligne"),
                         TR("GitHub activity comes from the Bureau app on your computer.",
                            "L'activité GitHub vient de l'app Bureau sur votre ordinateur."));

    // Contribution chart on the left, the year's total and the streak on the right.
    s_top = ui_card(body);
    lv_obj_set_size(s_top, LV_PCT(100), TOP_H);
    lv_obj_set_style_pad_hor(s_top, 20, 0);
    lv_obj_set_style_pad_ver(s_top, UI_SP_M, 0);
    s_grid = ui_box(s_top);
    lv_obj_set_size(s_grid, DAYS_W + UI_GH_WEEKS * GH_STEP, MONTHS_H + 7 * GH_STEP);
    lv_obj_align(s_grid, LV_ALIGN_LEFT_MID, 0, 0);
    lv_obj_add_event_cb(s_grid, grid_draw, LV_EVENT_DRAW_MAIN, NULL);
    s_cols = UI_GH_WEEKS;
    lv_obj_t *side = ui_box(s_top);
    lv_obj_set_size(side, 250, LV_PCT(100));
    lv_obj_align(side, LV_ALIGN_RIGHT_MID, 0, 0);
    s_total = ui_label(side, FT.hero, TK.text, "");
    lv_obj_set_pos(s_total, 0, 4);
    s_total_text = ui_label(side, FT.label, TK.text2, TR("contributions this year", "contributions cette année"));
    lv_obj_set_width(s_total_text, 250);
    lv_obj_set_pos(s_total_text, 0, 62);
    s_streak = ui_label(side, FT.metric, TK.text3, "0");
    lv_obj_align(s_streak, LV_ALIGN_BOTTOM_LEFT, 0, -4);
    s_streak_text = ui_label(side, FT.label, TK.text2, "");

    s_row = ui_card_row(body, TOP_H + UI_GAP, UI_BODY_H - TOP_H - UI_GAP);

    // Open work: three big counts side by side.
    lv_obj_t *work = ui_card(s_row);
    lv_obj_set_height(work, LV_PCT(100));
    lv_obj_set_flex_grow(work, 1);
    ui_section(work, TR("OPEN WORK", "EN COURS"), TK.text2);
    lv_obj_t *cols = ui_box(work);
    lv_obj_set_size(cols, LV_PCT(100), LV_PCT(100));
    lv_obj_set_style_pad_top(cols, 26, 0);
    lv_obj_set_flex_flow(cols, LV_FLEX_FLOW_ROW);
    for (int i = 0; i < 3; i++) {
        lv_obj_t *c = ui_box(cols);
        lv_obj_set_height(c, LV_PCT(100));
        lv_obj_set_flex_grow(c, 1);
        s_count[i] = ui_label(c, FT.hero, TK.text3, UI_DASH);
        lv_obj_set_pos(s_count[i], 0, 0);
        lv_obj_t *name = ui_label(c, FT.heading, TK.text, g_ui.fr ? FR[i] : EN[i]);
        lv_obj_set_pos(name, 0, 60);
        s_count_sub[i] = ui_label(c, FT.caption, TK.text2, g_ui.fr ? FR2[i] : EN2[i]);
        lv_obj_set_width(s_count_sub[i], LV_PCT(96));
        lv_obj_set_pos(s_count_sub[i], 0, 86);
    }

    // CI: the latest run of each chosen repository.
    s_ci_card = ui_card(s_row);
    lv_obj_set_height(s_ci_card, LV_PCT(100));
    lv_obj_set_width(s_ci_card, 300);
    ui_section(s_ci_card, TR("CI · LATEST RUN", "CI · DERNIÈRE EXÉCUTION"), TK.text2);
    s_ci_none = ui_label(s_ci_card, FT.label, TK.text3, TR("No repositories chosen in the Bureau app.",
                                                           "Aucun dépôt choisi dans l'app Bureau."));
    lv_obj_set_width(s_ci_none, LV_PCT(100));
    lv_obj_set_pos(s_ci_none, 0, 34);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        lv_obj_t *line = ui_box(s_ci_card);
        lv_obj_set_size(line, LV_PCT(100), 32);
        lv_obj_set_pos(line, 0, 26 + i * 34);
        s_ci[i].row = line;
        s_ci[i].repo = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_ci[i].repo, 148);
        lv_obj_align(s_ci[i].repo, LV_ALIGN_LEFT_MID, 0, 0);
        s_ci[i].chip = ui_hbox(line, 6);
        lv_obj_set_style_bg_opa(s_ci[i].chip, LV_OPA_COVER, 0);
        lv_obj_set_style_radius(s_ci[i].chip, UI_R_FULL, 0);
        lv_obj_set_style_pad_hor(s_ci[i].chip, 10, 0);
        lv_obj_set_style_pad_ver(s_ci[i].chip, 4, 0);
        lv_obj_align(s_ci[i].chip, LV_ALIGN_RIGHT_MID, 0, 0);
        s_ci[i].chip_dot = ui_dot(s_ci[i].chip, 8, TK.text3);
        s_ci[i].chip_text = ui_label(s_ci[i].chip, FT.caption, TK.text2, "");
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_GITHUB: refresh(); break;
    case UI_EV_ONLINE:
        s_wait_from = lv_tick_get() | 1;  // the wait for data starts again
        refresh();
        break;
    case UI_EV_TICK:
        if (!have_data()) empty_refresh();
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        anim_refresh(s_shown);
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_GITHUB] && (g_ui.caps & CAP_GITHUB); }

const ui_page_t ui_page_github = {
    .name_en = "GitHub", .name_fr = "GitHub", .glyph = UI_GLYPH_BRANCH, .identity = UI_ID_GITHUB,
    .build = build, .event = event, .available = available,
};
