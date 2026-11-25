// GitHub: the contribution chart, the year's total and streak, open work and CI.
#include "ui_internal.h"

#define GH_CELL 18
#define GH_GAP  4

static lv_obj_t *s_user, *s_grid, *s_total, *s_streak, *s_streak_text, *s_count[3], *s_ci_card, *s_waiting, *s_top, *s_row;
static struct {
    lv_obj_t *row, *dot, *repo, *status;
} s_ci[UI_GH_REPOS];
static int s_cols;  // columns of the chart drawn so far (it sweeps in when the page opens)
static bool s_shown;

// The chart is one object that paints its squares itself: 140 separate
// objects would be far heavier than 140 rectangles.
static void grid_draw(lv_event_t *e)
{
    uint32_t g = TK.id[UI_ID_GITHUB];
    uint32_t base = TK.surface2;
    const uint32_t shade[5] = {base, ui_mix(g, base, 30), ui_mix(g, base, 55), ui_mix(g, base, 78), g};
    const ui_github_t *gh = &g_ui.github;
    lv_obj_t *obj = lv_event_get_target(e);
    lv_area_t area;
    lv_obj_get_coords(obj, &area);
    lv_draw_rect_dsc_t dsc;
    lv_draw_rect_dsc_init(&dsc);
    dsc.radius = 4;
    dsc.bg_opa = LV_OPA_COVER;
    int first = UI_GH_WEEKS - gh->n_weeks;  // short history sits at the right
    for (int w = 0; w < gh->n_weeks && w < s_cols; w++) {
        for (int d = 0; d < gh->days[w] && d < 7; d++) {
            lv_area_t cell;
            cell.x1 = area.x1 + (first + w) * (GH_CELL + GH_GAP);
            cell.y1 = area.y1 + d * (GH_CELL + GH_GAP);
            cell.x2 = cell.x1 + GH_CELL - 1;
            cell.y2 = cell.y1 + GH_CELL - 1;
            dsc.bg_color = UI_HEX(shade[gh->level[w][d] > 4 ? 4 : gh->level[w][d]]);
            lv_draw_rect(lv_event_get_layer(e), &dsc, &cell);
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
        ui_pulse(s_ci[i].dot, pulse, 700);
    }
}

static void refresh(void)
{
    const uint32_t ci_color[4] = {TK.text3, TK.ok, TK.hot, TK.warn};
    const char *ci_text[4] = {UI_DASH, TR("passing", "réussi"), TR("failing", "échec"), TR("running", "en cours")};
    const ui_github_t *g = &g_ui.github;
    bool have = g->n_weeks > 0 || g->prs >= 0 || g->n_ci > 0;
    // Nothing yet (or the computer is away): say so rather than show zeros.
    ui_show(s_waiting, !have);
    ui_show(s_top, have);
    ui_show(s_row, have);
    if (g->user[0]) lv_label_set_text_fmt(s_user, "@%s", g->user);
    else lv_label_set_text(s_user, "");
    lv_label_set_text_fmt(s_total, "%d", g->total);
    lv_label_set_text_fmt(s_streak, "%d", g->streak);
    ui_text_color(s_streak, g->streak ? TK.warn : TK.text3);
    lv_obj_align_to(s_streak_text, s_streak, LV_ALIGN_OUT_RIGHT_BOTTOM, 8, -5);

    const int counts[3] = {g->prs, g->reviews, g->issues};
    for (int i = 0; i < 3; i++) {
        if (counts[i] < 0) lv_label_set_text(s_count[i], UI_DASH);
        else lv_label_set_text_fmt(s_count[i], "%d", counts[i]);
        // Something waiting on you (a review request) stands out.
        ui_text_color(s_count[i], counts[i] < 0 ? TK.text3 : counts[i] == 0 ? TK.text2 : i == 1 ? TK.warn : TK.text);
    }
    ui_show(s_ci_card, g->n_ci > 0);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        ui_show(s_ci[i].row, i < g->n_ci);
        if (i >= g->n_ci) continue;
        int st = g->ci[i].status;
        if (st < 0 || st > 3) st = UI_CI_UNKNOWN;
        lv_label_set_text(s_ci[i].repo, g->ci[i].repo);
        lv_label_set_text(s_ci[i].status, ci_text[st]);
        ui_text_color(s_ci[i].status, ci_color[st]);
        ui_bg(s_ci[i].dot, ci_color[st]);
    }
    lv_obj_invalidate(s_grid);
    anim_refresh(false);
}

static void build(lv_obj_t *body)
{
    static const char *const EN[3] = {"Open pull requests", "Review requests", "Assigned issues"};
    static const char *const FR[3] = {"Pull requests ouvertes", "Revues demandées", "Issues assignées"};
    s_shown = false;
    s_user = ui_label(ui_nav_header_actions(UI_TAB_GITHUB), FT.label, TK.text2, "");
    s_waiting = ui_empty(body, LV_SYMBOL_SHUFFLE, TR("Waiting for GitHub", "En attente de GitHub"), NULL);

    // Contribution chart on the left, the year's total and the streak on the right.
    s_top = ui_card(body);
    lv_obj_set_size(s_top, LV_PCT(100), 190);
    lv_obj_set_style_pad_hor(s_top, 20, 0);
    s_grid = ui_box(s_top);
    lv_obj_set_size(s_grid, UI_GH_WEEKS * (GH_CELL + GH_GAP), 7 * (GH_CELL + GH_GAP));
    lv_obj_align(s_grid, LV_ALIGN_LEFT_MID, 0, 2);
    lv_obj_add_event_cb(s_grid, grid_draw, LV_EVENT_DRAW_MAIN, NULL);
    s_cols = UI_GH_WEEKS;
    lv_obj_t *side = ui_box(s_top);
    lv_obj_set_size(side, 240, LV_PCT(100));
    lv_obj_align(side, LV_ALIGN_RIGHT_MID, 0, 0);
    s_total = ui_label(side, FT.hero, TK.text, "0");
    lv_obj_set_pos(s_total, 0, -4);
    lv_obj_t *total_text = ui_label(side, FT.label, TK.text2, TR("contributions this year", "contributions cette année"));
    lv_obj_set_width(total_text, 240);
    lv_obj_set_pos(total_text, 0, 54);
    s_streak = ui_label(side, FT.metric, TK.text3, "0");
    lv_obj_align(s_streak, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    s_streak_text = ui_label(side, FT.label, TK.text2, TR("day streak", "jours de suite"));

    s_row = ui_card_row(body, 190 + UI_GAP, UI_BODY_H - 190 - UI_GAP);

    // Open work: three counts.
    lv_obj_t *work = ui_card(s_row);
    lv_obj_set_height(work, LV_PCT(100));
    lv_obj_set_flex_grow(work, 1);
    for (int i = 0; i < 3; i++) {
        lv_obj_t *line = ui_box(work);
        lv_obj_set_size(line, LV_PCT(100), 52);
        lv_obj_set_pos(line, 0, 2 + i * 56);
        lv_obj_t *name = ui_label(line, FT.body, TK.text2, g_ui.fr ? FR[i] : EN[i]);
        lv_obj_align(name, LV_ALIGN_LEFT_MID, 0, 0);
        s_count[i] = ui_label(line, FT.metric, TK.text3, UI_DASH);
        lv_obj_align(s_count[i], LV_ALIGN_RIGHT_MID, 0, 0);
    }

    // CI: the latest run of each chosen repository.
    s_ci_card = ui_card(s_row);
    lv_obj_set_height(s_ci_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_ci_card, 1);
    ui_section(s_ci_card, "CI", TK.text2);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        lv_obj_t *line = ui_box(s_ci_card);
        lv_obj_set_size(line, LV_PCT(100), 34);
        lv_obj_set_pos(line, 0, 28 + i * 36);
        s_ci[i].row = line;
        s_ci[i].dot = ui_dot(line, 12, TK.text3);
        lv_obj_align(s_ci[i].dot, LV_ALIGN_LEFT_MID, 2, 0);
        s_ci[i].repo = ui_label(line, FT.body, TK.text, "");
        ui_one_line(s_ci[i].repo, 200);
        lv_obj_align(s_ci[i].repo, LV_ALIGN_LEFT_MID, 26, 0);
        s_ci[i].status = ui_label(line, FT.label, TK.text3, "");
        lv_obj_align(s_ci[i].status, LV_ALIGN_RIGHT_MID, 0, 0);
    }
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_GITHUB: refresh(); break;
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
