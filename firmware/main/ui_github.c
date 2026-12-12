// GitHub: an overview of the listed repositories (what needs you, CI, issues), one page per
// repository, and, for a companion that sends no repositories, the contribution chart (with
// months and weekdays), the year's total and streak, open work and CI.
//
// Unknown counts (-1) show "—", never 0. With nothing from GitHub the page says
// why it may be: the computer is away, it is still waiting, or (after a while)
// that the token in the Bureau app may need renewing.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef ESP_PLATFORM
#include "esp_app_desc.h"
#endif
#include "ui_actions.h"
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
    lv_obj_t *row, *repo;
    ui_chip_t chip;
} s_ci[UI_GH_REPOS];
static int s_cols;  // columns of the chart drawn so far (it sweeps in when the page opens)
static bool s_shown;
static uint32_t s_wait_from;
static uint32_t s_ticks;

// The chart is one object that paints its squares and labels itself: 140
// separate objects would be far heavier than 140 rectangles.
static void grid_draw(lv_event_t *e)
{
    static const char *const MON_EN[12] = {"Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"};
    static const char *const DAY_EN[3] = {"Mon", "Wed", "Fri"};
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
        ld.text = DAY_EN[k];
        lv_draw_label(layer, &ld, &a);
    }

    // Months over the column where each starts. The last column is this week.
    int first = UI_GH_WEEKS - gh->n_weeks;  // short history sits at the right
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    time_t week0 = now - (time_t)tm.tm_wday * 86400;  // this week's Sunday
    int last_mon = -1, last_x = -1000;
    // Before the clock is set the date is 1970: no month names rather than wrong ones.
    for (int w = 0; tm.tm_year >= 120 && w < gh->n_weeks; w++) {
        time_t t = week0 - (time_t)(gh->n_weeks - 1 - w) * 7 * 86400;
        struct tm wt;
        localtime_r(&t, &wt);
        int x = x0 + (first + w) * GH_STEP;
        // A month is named over its first column (the first column only if the month starts in it).
        bool starts = last_mon < 0 ? wt.tm_mday <= 7 : wt.tm_mon != last_mon;
        if (starts && x - last_x >= 3 * GH_STEP) {
            lv_area_t a = {x, area.y1, x + 60, area.y1 + MONTHS_H};
            ld.text = MON_EN[wt.tm_mon];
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
        lv_anim_set_duration(&a, UI_DUR_REVEAL);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);
    } else if (!lv_anim_get(s_grid, cols_cb)) {
        cols_cb(s_grid, UI_GH_WEEKS);
    }
    for (int i = 0; i < UI_GH_REPOS; i++) {
        bool pulse = s_shown && i < g_ui.github.n_ci && g_ui.github.ci[i].status == UI_CI_RUNNING;
        ui_pulse(s_ci[i].chip.dot, pulse, 700);
    }
}

static bool have_data(void)
{
    const ui_github_t *g = &g_ui.github;
    // An all-zero model is what "nothing received" looks like (the board clears it when the computer goes).
    return g->n_repos > 0 || g->n_weeks > 0 || g->n_ci > 0 || g->user[0] || g->total > 0 || g->prs > 0 || g->reviews > 0 || g->issues > 0;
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

static void refresh_view(void);

static void refresh(void)
{
    const ui_github_t *g = &g_ui.github;
    bool have = have_data();
    refresh_view();
    // The chart view is for a companion that sends no repositories.
    have = have && g->n_repos == 0;
    ui_show(s_top, have);
    ui_show(s_row, have);
    empty_refresh();
    if (g->user[0]) lv_label_set_text_fmt(s_user, "@%s", g->user);
    else lv_label_set_text(s_user, "");
    ui_show(s_grid, g->n_weeks > 0);

    char buf[24];
    ui_thousands(g->total, buf, sizeof(buf));
    ui_value_text(s_total, g->n_weeks > 0 || g->total > 0 ? buf : NULL, TK.text);
    // The streak comes with the contribution weeks: without them it is unknown, not 0.
    snprintf(buf, sizeof(buf), "%d", g->streak);
    ui_value_text(s_streak, g->n_weeks > 0 ? buf : NULL, g->streak ? TK.warn : TK.text3);
    lv_label_set_text(s_streak_text, "day streak");
    lv_obj_align_to(s_streak_text, s_streak, LV_ALIGN_OUT_RIGHT_BOTTOM, 8, -5);

    const int counts[3] = {g->prs, g->reviews, g->issues};
    for (int i = 0; i < 3; i++) {
        snprintf(buf, sizeof(buf), "%d", counts[i]);
        // Unknown: "—". Review requests waiting on you stand out.
        ui_value_text(s_count[i], counts[i] < 0 ? NULL : buf,
                      counts[i] == 0 ? TK.text2 : i == 1 ? TK.warn : TK.text);
    }
    lv_label_set_text(s_count_sub[1], g->reviews > 0 ? "waiting on you" : "");

    // CI: a chip per repository. Unknown is said plainly, in grey.
    const uint32_t ci_color[4] = {TK.text3, TK.ok, TK.hot, TK.warn};
    const char *ci_text[4] = {"Unknown", "Passing", "Failing",
                              "Running"};
    ui_show(s_ci_none, g->n_ci == 0);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        ui_show(s_ci[i].row, i < g->n_ci);
        if (i >= g->n_ci) continue;
        int st = g->ci[i].status;
        if (st < 0 || st > 3) st = UI_CI_UNKNOWN;
        lv_label_set_text(s_ci[i].repo, g->ci[i].repo);
        ui_chip_set(&s_ci[i].chip, ci_color[st], ci_text[st], st == UI_CI_UNKNOWN ? TK.text2 : ci_color[st]);
        ui_chip_bg(&s_ci[i].chip, st == UI_CI_UNKNOWN ? TK.surface2 : ui_mix(ci_color[st], TK.surface, TK.dark ? 16 : 12));
    }
    lv_obj_invalidate(s_grid);
    anim_refresh(false);
}

// ---- the repositories view: an overview of the listed repositories, and one repository -----------
// What needs you across them (a strip of totals), one tile per repository; a tap on a tile opens
// that repository (the work queue: pull requests that wait on you, CI, issues, release). Nothing
// here is sent anywhere except a tap on a pull request, which names it by id (`action` github).
#define STRIP_H 84
#define STRIP_N 4
#define TILE_H  146
#define TILE_W  ((UI_BODY_W - 2 * UI_GAP) / 3)
#define RP_TOP_H 220
#define RP_CARD_W ((UI_BODY_W - UI_GAP) / 2)
#define PR_ROW_H 50

enum { VIEW_OVERVIEW, VIEW_REPO };
static int s_view;
static char s_sel[UI_GH_ID_LEN];  // the repository open (by id: a new message may reorder them)
static lv_obj_t *s_ov, *s_rp;
static lv_obj_t *s_sum_v[STRIP_N], *s_sum_c[STRIP_N], *s_sum_of;
static struct {
    lv_obj_t *card, *name, *ci, *prs, *issues;
    lv_obj_t *dot;
} s_tile[UI_GH_TILES];
static lv_obj_t *s_contrib, *s_contrib_v, *s_contrib_t, *s_contrib_s;
// The repository page.
static lv_obj_t *s_need_card, *s_need_head, *s_need_none;
static struct {
    lv_obj_t *row, *title, *meta, *dot;
    ui_chip_t chip;
} s_pr[UI_GH_PRS];
static lv_obj_t *s_rci_card, *s_rci_main, *s_rci_branch, *s_rci_age, *s_min_name, *s_min_val, *s_min_bar;
static ui_chip_t s_rci_main_chip, s_rci_branch_chip;
static lv_obj_t *s_iss_card, *s_iss_name[4], *s_iss_val[4];
static lv_obj_t *s_fw_card, *s_fw_head, *s_fw_name[3], *s_fw_val[3];
static ui_chip_t s_fw_chip;

static void ci_look(int st, uint32_t *color, const char **text)
{
    const uint32_t col[4] = {TK.text3, TK.ok, TK.hot, TK.warn};
    static const char *const txt[4] = {"Unknown", "Passing", "Failing", "Running"};
    if (st < 0 || st > 3) st = UI_CI_UNKNOWN;
    *color = col[st];
    *text = txt[st];
}

// An age sent as of the message, advanced by the time since it arrived. -1 stays unknown.
static int age_now(int base) { return base < 0 ? -1 : base + (int)((ui_model_now() - g_ui.github_tick) / 1000); }

static void age_text(char *buf, int n, int base)
{
    if (base < 0) snprintf(buf, n, UI_DASH);
    else ui_duration_text(buf, n, age_now(base), true);
}

// A count the way a tile has room for it: "1,284", and "99,999+" from there on (the tiles are
// narrow and nobody reads the digits of a number that large). Negative: "—", never 0.
#define BIG_COUNT 99999
static void big_text(char *buf, int n, int64_t v)
{
    if (v < 0) snprintf(buf, n, UI_DASH);
    else if (v > BIG_COUNT) snprintf(buf, n, "99,999+");
    else ui_thousands((int)v, buf, n);
}

static void count_text(char *buf, int n, int v) { big_text(buf, n, v); }

static const ui_gh_repo_t *selected(void)
{
    if (s_view != VIEW_REPO) return NULL;
    for (int i = 0; i < g_ui.github.n_repos; i++) {
        if (strcmp(g_ui.github.repos[i].id, s_sel) == 0) return &g_ui.github.repos[i];
    }
    return NULL;
}

// The state the tile shows for a repository: a failing main wins, then a run in progress.
static int tile_ci(const ui_gh_repo_t *r)
{
    if (r->ci_main == UI_CI_FAILURE) return UI_CI_FAILURE;
    if (r->ci_main == UI_CI_RUNNING || r->ci_branch == UI_CI_RUNNING) return UI_CI_RUNNING;
    return r->ci_main;
}

static void refresh_view(void);

static void tile_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;  // a swipe across the tiles is not a tap
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i < 0 || i >= g_ui.github.n_repos) return;
    snprintf(s_sel, sizeof(s_sel), "%s", g_ui.github.repos[i].id);
    s_view = VIEW_REPO;
    refresh_view();
}

static bool back(void)
{
    if (s_view != VIEW_REPO) return false;
    s_view = VIEW_OVERVIEW;
    if (s_ov) refresh_view();
    return true;
}

// A tap on a pull request: named to the companion by id, which opens it in the browser. The
// action ledger matches its answer (a toast) by id, and gives up after its wait (no toast).
static void pr_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;
    const ui_gh_repo_t *r = selected();
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (!r || i < 0 || i >= r->n_prs) return;
    char id[UI_ACT_ID_LEN];
    snprintf(id, sizeof(id), "pr:%s", r->prs[i].id);
    if (ui_actions_send(UI_ACT_GITHUB, id)->state == ACT_UNSENT) {  // nothing goes out with the computer away
        ui_toast("Computer offline", TK.warn);
        return;
    }
    ui_toast("Opening on your computer", TK.info);
}

// The answer to a pull request this board asked to open, built or not (a rebuild in between
// doesn't lose it); an answer to anything else is not toasted.
static void on_result(void)
{
    const ui_act_t *a = ui_actions_answer();
    if (!a || a->kind != UI_ACT_GITHUB) return;
    if (a->state == ACT_DONE) {
        ui_toast("Opened on your computer", TK.ok);
    } else {
        char msg[64];
        snprintf(msg, sizeof(msg), "Failed · %s", ui_reason_text(a->reason));
        ui_toast(msg, TK.hot);
    }
}

static void tile_refresh(int i, const ui_gh_repo_t *r)
{
    lv_label_set_text(s_tile[i].name, r->name);
    int st = tile_ci(r);
    uint32_t col;
    const char *word;
    ci_look(st, &col, &word);
    char buf[64], age[16];
    if (st == UI_CI_UNKNOWN) snprintf(buf, sizeof(buf), "CI " UI_DASH);
    else {
        static const char *const w[4] = {"", "passing", "failing", "running"};
        age_text(age, sizeof(age), r->ci_age_s);
        if (r->ci_age_s >= 0) snprintf(buf, sizeof(buf), "CI %s · %s", w[st], age);
        else snprintf(buf, sizeof(buf), "CI %s", w[st]);
    }
    ui_bg(s_tile[i].dot, col);
    lv_label_set_text(s_tile[i].ci, buf);
    ui_text_color(s_tile[i].ci, st == UI_CI_UNKNOWN ? TK.text3 : st == UI_CI_FAILURE ? TK.hot : TK.text2);
    // Counts: unknown is a dash in the quiet colour, a count that needs you stands out.
    char num[16];
    big_text(num, sizeof(num), r->prs_need_you);
    snprintf(buf, sizeof(buf), r->prs_need_you == 1 ? "%s PR needs you" : "%s PRs need you", num);
    lv_label_set_text(s_tile[i].prs, buf);
    ui_text_color(s_tile[i].prs, r->prs_need_you < 0 ? TK.text3 : r->prs_need_you > 0 ? TK.warn : TK.text2);
    big_text(num, sizeof(num), r->issues_for_you);
    snprintf(buf, sizeof(buf), r->issues_for_you == 1 ? "%s issue for you" : "%s issues for you", num);
    lv_label_set_text(s_tile[i].issues, buf);
    ui_text_color(s_tile[i].issues, r->issues_for_you < 0 ? TK.text3 : r->issues_for_you > 0 ? TK.text : TK.text2);
}

static void overview_refresh(void)
{
    const ui_github_t *g = &g_ui.github;
    int64_t prs = 0, issues = 0;
    int failing = 0, known_prs = 0, known_ci = 0, known_iss = 0;
    for (int i = 0; i < g->n_repos; i++) {
        const ui_gh_repo_t *r = &g->repos[i];
        if (r->prs_need_you >= 0) { prs += r->prs_need_you; known_prs++; }
        if (r->issues_for_you >= 0) { issues += r->issues_for_you; known_iss++; }
        if (tile_ci(r) != UI_CI_UNKNOWN) known_ci++;
        if (tile_ci(r) == UI_CI_FAILURE) failing++;
    }
    char buf[24];
    big_text(buf, sizeof(buf), prs);
    ui_value_text(s_sum_v[0], known_prs ? buf : NULL, prs > 0 ? TK.warn : TK.text);
    snprintf(buf, sizeof(buf), "%d", failing);
    ui_value_text(s_sum_v[1], known_ci ? buf : NULL, failing > 0 ? TK.hot : TK.ok);
    big_text(buf, sizeof(buf), issues);
    ui_value_text(s_sum_v[2], known_iss ? buf : NULL, issues > 0 ? TK.text : TK.text2);
    // CI minutes: used, and the allowance after it when it is known. Unknown: a dash, and the strip
    // says so rather than leaving a hole.
    big_text(buf, sizeof(buf), g->actions_used);
    ui_value_text(s_sum_v[3], g->actions_used >= 0 ? buf : NULL, TK.text);
    if (g->actions_used >= 0 && g->actions_used < 10000) {  // no room for "/ allowance" beside a wider number
        char inc[24];
        big_text(inc, sizeof(inc), g->actions_included);
        char of[40];
        snprintf(of, sizeof(of), "/ %s", inc);
        lv_label_set_text(s_sum_of, of);
        lv_obj_align_to(s_sum_of, s_sum_v[3], LV_ALIGN_OUT_RIGHT_BOTTOM, 6, -5);
        ui_show(s_sum_of, true);
    } else {
        ui_show(s_sum_of, false);
    }
    for (int i = 0; i < UI_GH_TILES; i++) {
        bool on = i < g->n_repos;
        ui_show(s_tile[i].card, on);
        if (on) tile_refresh(i, &g->repos[i]);
    }
    // The contributions tile takes the next free slot, or none when all six are repositories.
    bool contrib = g->n_repos < UI_GH_TILES && g->n_weeks > 0;
    ui_show(s_contrib, contrib);
    if (contrib) {
        lv_obj_set_pos(s_contrib, (g->n_repos % 3) * (TILE_W + UI_GAP), STRIP_H + UI_GAP + (g->n_repos / 3) * (TILE_H + UI_GAP));
        ui_thousands(g->total, buf, sizeof(buf));
        ui_value_text(s_contrib_v, buf, TK.text);
        snprintf(buf, sizeof(buf), g->streak == 1 ? "1 day streak" : "%d day streak", g->streak);
        lv_label_set_text(s_contrib_s, buf);
        ui_text_color(s_contrib_s, g->streak ? TK.warn : TK.text3);
    }
}

// Rows of the repository page.
static void kv_row(lv_obj_t *name, lv_obj_t *val, const char *n, const char *v, uint32_t color)
{
    lv_label_set_text(name, n);
    lv_label_set_text(val, v);
    ui_text_color(val, color);
}

static int ver_num(const char *s, int part)
{
    if (*s == 'v' || *s == 'V') s++;
    for (int k = 0; k < part; k++) {
        while (*s && *s != '.') s++;
        if (*s == '.') s++;
    }
    long n = strtol(s, NULL, 10);  /* a part that is not a number is 0; huge ones are capped */
    return n < 0 ? 0 : n > 999999 ? 999999 : (int)n;
}

// 1 when `a` is a newer version than `b` ("v0.4.12" vs "0.4.11"), else 0.
static int newer(const char *a, const char *b)
{
    for (int k = 0; k < 3; k++) {
        int x = ver_num(a, k), y = ver_num(b, k);
        if (x != y) return x > y;
    }
    return 0;
}

static const char *board_version(const ui_gh_repo_t *r)
{
    if (r->fw_board[0]) return r->fw_board;
#ifdef ESP_PLATFORM
    return esp_app_get_description()->version;
#else
    return "";
#endif
}

static void repo_refresh(const ui_gh_repo_t *r)
{
    char buf[64], age[16];
    // Needs you.
    if (r->prs_need_you > r->n_prs) {
        char more[16];
        big_text(more, sizeof(more), r->prs_need_you);
        snprintf(buf, sizeof(buf), "NEEDS YOU · %s", more);
    } else {
        snprintf(buf, sizeof(buf), "NEEDS YOU");
    }
    lv_label_set_text(s_need_head, buf);
    ui_show(s_need_none, r->n_prs == 0);
    lv_label_set_text(s_need_none, r->prs_need_you < 0 ? UI_DASH "  couldn't be read" : "Nothing is waiting on you.");
    ui_text_color(s_need_none, r->prs_need_you < 0 ? TK.text3 : TK.text2);
    static const char *const REV[5] = {"", "Approved", "Changes", "Review", "Draft"};
    const uint32_t rev_col[5] = {TK.text3, TK.ok, TK.hot, TK.warn, TK.text3};
    for (int i = 0; i < UI_GH_PRS; i++) {
        bool on = i < r->n_prs;
        ui_show(s_pr[i].row, on);
        if (!on) continue;
        const ui_gh_pr_t *p = &r->prs[i];
        lv_label_set_text(s_pr[i].title, p->title[0] ? p->title : "Untitled");
        uint32_t cc;
        const char *ct;
        ci_look(p->ci, &cc, &ct);
        ui_bg(s_pr[i].dot, cc);
        age_text(age, sizeof(age), p->age_s);
        if (p->number >= 0) snprintf(buf, sizeof(buf), "#%d · %s", p->number, age);
        else snprintf(buf, sizeof(buf), "%s", age);
        lv_label_set_text(s_pr[i].meta, buf);
        ui_show(s_pr[i].chip.obj, p->review != UI_REV_NONE);
        if (p->review != UI_REV_NONE) {
            ui_chip_set(&s_pr[i].chip, rev_col[p->review], REV[p->review], p->review == UI_REV_DRAFT ? TK.text3 : TK.text2);
        }
    }
    // CI: main and the latest other branch, each a chip.
    uint32_t c;
    const char *t;
    ci_look(r->ci_main, &c, &t);
    ui_chip_set(&s_rci_main_chip, c, t, r->ci_main == UI_CI_UNKNOWN ? TK.text3 : c);
    bool have_branch = r->branch_name[0] || r->ci_branch != UI_CI_UNKNOWN;
    ui_show(s_rci_branch, have_branch);
    ui_show(s_rci_branch_chip.obj, have_branch);
    if (have_branch) {
        lv_label_set_text(s_rci_branch, r->branch_name[0] ? r->branch_name : "other branch");
        ci_look(r->ci_branch, &c, &t);
        ui_chip_set(&s_rci_branch_chip, c, t, r->ci_branch == UI_CI_UNKNOWN ? TK.text3 : c);
    }
    age_text(age, sizeof(age), r->ci_age_s);
    snprintf(buf, sizeof(buf), "Latest run %s", r->ci_age_s < 0 ? UI_DASH : age);
    if (r->ci_age_s >= 0) snprintf(buf, sizeof(buf), "Latest run %s ago", age);
    lv_label_set_text(s_rci_age, buf);
    // Minutes: shown when the companion could read them.
    const ui_github_t *g = &g_ui.github;
    bool mins = g->actions_used >= 0;
    ui_show(s_min_name, mins);
    ui_show(s_min_val, mins);
    ui_show(s_min_bar, mins && g->actions_included > 0);
    if (mins) {
        char u[24], inc[24];
        big_text(u, sizeof(u), g->actions_used);
        big_text(inc, sizeof(inc), g->actions_included);
        snprintf(buf, sizeof(buf), "%s / %s", u, inc);
        lv_label_set_text(s_min_val, buf);
        if (g->actions_included > 0) {
            int64_t wide = (int64_t)g->actions_used * 100 / g->actions_included;
            int pct = (int)(wide < 0 ? 0 : wide > 100 ? 100 : wide);
            lv_bar_set_value(s_min_bar, pct, LV_ANIM_OFF);
            lv_obj_set_style_bg_color(s_min_bar, UI_HEX(pct >= 100 ? TK.hot : pct >= 80 ? TK.warn : TK.accent), LV_PART_INDICATOR);
        }
    }
    // Issues.
    static const char *const TRI_N[4] = {"needs triage", "ready for agent", "ready for human", "needs info"};
    const int tri_v[4] = {r->needs_triage, r->ready_for_agent, r->ready_for_human, r->needs_info};
    const char *const open_n[2] = {"open", "assigned to you"};
    const int open_v[2] = {r->open, r->assigned};
    for (int i = 0; i < 4; i++) {
        bool on = r->triage || i < 2;
        ui_show(s_iss_name[i], on);
        ui_show(s_iss_val[i], on);
        if (!on) continue;
        int v = r->triage ? tri_v[i] : open_v[i];
        count_text(buf, sizeof(buf), v);
        kv_row(s_iss_name[i], s_iss_val[i], r->triage ? TRI_N[i] : open_n[i], buf,
               v < 0 ? TK.text3 : (r->triage && i == 2 && v > 0) ? TK.warn : v == 0 ? TK.text2 : TK.text);
    }
    // Bottom right: the firmware (on the repository that publishes it), else the release.
    ui_show(s_fw_chip.obj, r->has_firmware);
    if (r->has_firmware) {
        const char *board = board_version(r);
        lv_label_set_text(s_fw_head, "FIRMWARE");
        kv_row(s_fw_name[0], s_fw_val[0], "On the board", board[0] ? board : UI_DASH, board[0] ? TK.text : TK.text3);
        kv_row(s_fw_name[1], s_fw_val[1], "Latest release", r->fw_latest, TK.text);
        bool upd = board[0] && newer(r->fw_latest, board);
        ui_show(s_fw_name[2], false);
        ui_show(s_fw_val[2], false);
        if (!board[0]) ui_chip_set(&s_fw_chip, TK.text3, "Version unknown", TK.text3);
        else if (upd) ui_chip_set(&s_fw_chip, TK.info, "Update available", TK.text);
        else ui_chip_set(&s_fw_chip, TK.ok, "Up to date", TK.text2);
    } else {
        lv_label_set_text(s_fw_head, "RELEASE");
        kv_row(s_fw_name[0], s_fw_val[0], "Latest release", r->release[0] ? r->release : UI_DASH, r->release[0] ? TK.text : TK.text3);
        age_text(age, sizeof(age), r->last_commit_age_s);
        snprintf(buf, sizeof(buf), "%s", r->last_commit_age_s < 0 ? UI_DASH : age);
        if (r->last_commit_age_s >= 0) snprintf(buf, sizeof(buf), "%s ago", age);
        kv_row(s_fw_name[1], s_fw_val[1], "Last commit", buf, r->last_commit_age_s < 0 ? TK.text3 : TK.text);
        ui_show(s_fw_name[2], false);
        ui_show(s_fw_val[2], false);
    }
}

static bool have_repos(void) { return g_ui.github.n_repos > 0; }

static void refresh_view(void)
{
    const ui_gh_repo_t *r = selected();
    if (s_view == VIEW_REPO && !r) s_view = VIEW_OVERVIEW;  // it is no longer listed
    bool repos = have_repos();
    ui_show(s_ov, repos && s_view == VIEW_OVERVIEW);
    ui_show(s_rp, repos && s_view == VIEW_REPO);
    lv_obj_t *title = ui_nav_header_title(UI_TAB_GITHUB);
    if (title) lv_label_set_text(title, repos && s_view == VIEW_REPO ? r->name : "GitHub");
    // The repository's name needs the room the login takes.
    if (s_user) ui_show(s_user, !(repos && s_view == VIEW_REPO));
    if (!repos) return;
    if (s_view == VIEW_REPO) repo_refresh(r);
    else overview_refresh();
}

static void kv_make(lv_obj_t *parent, lv_obj_t **name, lv_obj_t **val, int y)
{
    *name = ui_label(parent, FT.label, TK.text2, "");
    lv_obj_set_pos(*name, 0, y);
    *val = ui_label(parent, FT.heading, TK.text, "");
    lv_obj_set_width(*val, 170);
    lv_obj_set_style_text_align(*val, LV_TEXT_ALIGN_RIGHT, 0);
    ui_one_line(*val, 170);
    lv_obj_align(*val, LV_ALIGN_TOP_RIGHT, 0, y - 2);
}

static void views_build(lv_obj_t *body)
{
    lv_obj_t *title = ui_nav_header_title(UI_TAB_GITHUB);
    if (title) ui_one_line(title, 600);  // a repository's name can be long
    // ---- overview
    s_ov = ui_box(body);
    lv_obj_set_size(s_ov, UI_BODY_W, UI_BODY_H);
    static const char *const SUM[STRIP_N] = {"PRs that need you", "CI failing", "issues for you", "CI minutes"};
    int sw = (UI_BODY_W - (STRIP_N - 1) * UI_GAP) / STRIP_N;
    for (int i = 0; i < STRIP_N; i++) {
        lv_obj_t *c = ui_card(s_ov);
        lv_obj_set_size(c, sw, STRIP_H);
        lv_obj_set_pos(c, i * (sw + UI_GAP), 0);
        lv_obj_set_style_pad_all(c, UI_SP_M, 0);
        lv_obj_set_style_pad_hor(c, UI_SP_L, 0);
        s_sum_v[i] = ui_label(c, FT.metric, TK.text3, UI_DASH);
        lv_obj_set_pos(s_sum_v[i], 0, 0);
        s_sum_c[i] = ui_label(c, FT.caption, TK.text2, SUM[i]);
        lv_obj_set_pos(s_sum_c[i], 0, 40);
    }
    s_sum_of = ui_label(lv_obj_get_parent(s_sum_v[3]), FT.label, TK.text2, "");
    for (int i = 0; i < UI_GH_TILES; i++) {
        lv_obj_t *c = ui_card(s_ov);
        s_tile[i].card = c;
        lv_obj_set_size(c, TILE_W, TILE_H);
        lv_obj_set_pos(c, (i % 3) * (TILE_W + UI_GAP), STRIP_H + UI_GAP + (i / 3) * (TILE_H + UI_GAP));
        lv_obj_add_flag(c, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(c, TK.surface, TK.press);
        lv_obj_add_event_cb(c, tile_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        int w = TILE_W - 2 * UI_PAD_CARD;
        s_tile[i].name = ui_label(c, FT.heading, TK.text, "");
        ui_one_line(s_tile[i].name, w);
        lv_obj_set_pos(s_tile[i].name, 0, 0);
        s_tile[i].dot = ui_dot(c, 10, TK.text3);
        lv_obj_set_pos(s_tile[i].dot, 0, 38);
        s_tile[i].ci = ui_label(c, FT.label, TK.text2, "");
        ui_one_line(s_tile[i].ci, w - 18);
        lv_obj_set_pos(s_tile[i].ci, 18, 31);
        s_tile[i].prs = ui_label(c, FT.label, TK.text2, "");
        ui_one_line(s_tile[i].prs, w);
        lv_obj_set_pos(s_tile[i].prs, 0, 59);
        s_tile[i].issues = ui_label(c, FT.label, TK.text2, "");
        ui_one_line(s_tile[i].issues, w);
        lv_obj_set_pos(s_tile[i].issues, 0, 87);
    }
    s_contrib = ui_card(s_ov);
    lv_obj_set_size(s_contrib, TILE_W, TILE_H);
    ui_section(s_contrib, "CONTRIBUTIONS", TK.text2);
    s_contrib_v = ui_label(s_contrib, FT.hero, TK.text, "");
    lv_obj_set_pos(s_contrib_v, 0, 26);
    s_contrib_t = ui_label(s_contrib, FT.label, TK.text2, "this year");
    lv_obj_set_pos(s_contrib_t, 0, 84);
    s_contrib_s = ui_label(s_contrib, FT.label, TK.text3, "");
    lv_obj_align(s_contrib_s, LV_ALIGN_TOP_RIGHT, 0, 84);

    // ---- one repository
    s_rp = ui_box(body);
    lv_obj_set_size(s_rp, UI_BODY_W, UI_BODY_H);
    int iw = RP_CARD_W - 2 * UI_PAD_CARD;
    s_need_card = ui_card(s_rp);
    lv_obj_set_size(s_need_card, RP_CARD_W, RP_TOP_H);
    lv_obj_set_style_pad_ver(s_need_card, 12, 0);
    s_need_head = ui_section(s_need_card, "NEEDS YOU", TK.text2);
    s_need_none = ui_label(s_need_card, FT.label, TK.text2, "");
    ui_one_line(s_need_none, iw);
    lv_obj_set_pos(s_need_none, 0, 40);
    for (int i = 0; i < UI_GH_PRS; i++) {
        lv_obj_t *row = ui_box(s_need_card);
        s_pr[i].row = row;
        lv_obj_set_size(row, iw, PR_ROW_H);
        lv_obj_set_pos(row, 0, 28 + i * (PR_ROW_H + 2));
        lv_obj_set_style_radius(row, UI_R_CHIP, 0);
        lv_obj_add_flag(row, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(row, TK.surface2, TK.press);
        lv_obj_add_event_cb(row, pr_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        ui_chip_make(&s_pr[i].chip, row, -1);
        lv_obj_align(s_pr[i].chip.obj, LV_ALIGN_RIGHT_MID, -10, 0);
        s_pr[i].title = ui_label(row, FT.body, TK.text, "");
        ui_one_line(s_pr[i].title, iw - 20 - 104);
        lv_obj_set_pos(s_pr[i].title, 10, 2);
        s_pr[i].dot = ui_dot(row, 8, TK.text3);
        lv_obj_set_pos(s_pr[i].dot, 10, 33);
        s_pr[i].meta = ui_label(row, FT.caption, TK.text2, "");
        ui_one_line(s_pr[i].meta, iw - 20 - 104 - 16);
        lv_obj_set_pos(s_pr[i].meta, 26, 26);
    }

    s_rci_card = ui_card(s_rp);
    lv_obj_set_size(s_rci_card, RP_CARD_W, RP_TOP_H);
    lv_obj_set_pos(s_rci_card, RP_CARD_W + UI_GAP, 0);
    lv_obj_set_style_pad_ver(s_rci_card, 12, 0);
    ui_section(s_rci_card, "CI", TK.text2);
    s_rci_main = ui_label(s_rci_card, FT.body, TK.text, "main");
    lv_obj_set_pos(s_rci_main, 0, 32);
    ui_chip_make(&s_rci_main_chip, s_rci_card, -1);
    lv_obj_align(s_rci_main_chip.obj, LV_ALIGN_TOP_RIGHT, 0, 32);
    s_rci_branch = ui_label(s_rci_card, FT.body, TK.text, "");
    ui_one_line(s_rci_branch, iw - 120);
    lv_obj_set_pos(s_rci_branch, 0, 68);
    ui_chip_make(&s_rci_branch_chip, s_rci_card, -1);
    lv_obj_align(s_rci_branch_chip.obj, LV_ALIGN_TOP_RIGHT, 0, 68);
    s_rci_age = ui_label(s_rci_card, FT.caption, TK.text2, "");
    lv_obj_set_pos(s_rci_age, 0, 102);
    s_min_name = ui_label(s_rci_card, FT.label, TK.text2, "Actions minutes");
    lv_obj_set_pos(s_min_name, 0, 136);
    s_min_val = ui_label(s_rci_card, FT.heading, TK.text, "");
    lv_obj_align(s_min_val, LV_ALIGN_TOP_RIGHT, 0, 134);
    s_min_bar = ui_bar(s_rci_card, TK.accent, TK.surface2);
    lv_obj_set_size(s_min_bar, iw, 8);
    lv_obj_set_pos(s_min_bar, 0, 166);

    int bh = UI_BODY_H - RP_TOP_H - UI_GAP;
    s_iss_card = ui_card(s_rp);
    lv_obj_set_size(s_iss_card, RP_CARD_W, bh);
    lv_obj_set_pos(s_iss_card, 0, RP_TOP_H + UI_GAP);
    lv_obj_set_style_pad_ver(s_iss_card, 12, 0);
    ui_section(s_iss_card, "ISSUES", TK.text2);
    for (int i = 0; i < 4; i++) kv_make(s_iss_card, &s_iss_name[i], &s_iss_val[i], 28 + i * 28);

    s_fw_card = ui_card(s_rp);
    lv_obj_set_size(s_fw_card, RP_CARD_W, bh);
    lv_obj_set_pos(s_fw_card, RP_CARD_W + UI_GAP, RP_TOP_H + UI_GAP);
    lv_obj_set_style_pad_ver(s_fw_card, 12, 0);
    s_fw_head = ui_section(s_fw_card, "RELEASE", TK.text2);
    for (int i = 0; i < 3; i++) kv_make(s_fw_card, &s_fw_name[i], &s_fw_val[i], 28 + i * 28);
    ui_chip_make(&s_fw_chip, s_fw_card, 6);
    ui_chip_bg(&s_fw_chip, TK.surface2);
    lv_obj_align(s_fw_chip.obj, LV_ALIGN_TOP_LEFT, 0, 28 + 2 * 28 + 2);
}

static void build(lv_obj_t *body)
{
    static const char *const EN[3] = {"Pull requests", "Reviews", "Issues"};
    static const char *const EN2[3] = {"opened by you", "", "assigned to you"};
    s_shown = false;
    if (!s_wait_from) s_wait_from = lv_tick_get() | 1;
    s_user = ui_label(ui_nav_header_actions(UI_TAB_GITHUB), FT.label, TK.text2, "");
    ui_one_line(s_user, 300);
    lv_obj_set_style_text_align(s_user, LV_TEXT_ALIGN_RIGHT, 0);
    s_waiting = ui_empty(body, LV_SYMBOL_REFRESH, "Waiting for GitHub",
                         "The computer sends it every few minutes.");
    s_nodata = ui_empty(body, LV_SYMBOL_WARNING, "Nothing from GitHub",
                        "If this lasts, the GitHub token in the Bureau app may have expired.");
    s_offline = ui_empty(body, LV_SYMBOL_REFRESH, "Computer offline",
                         "GitHub activity comes from the Bureau app on your computer.");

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
    s_total_text = ui_label(side, FT.label, TK.text2, "contributions this year");
    lv_obj_set_width(s_total_text, 250);
    lv_obj_set_pos(s_total_text, 0, 62);
    s_streak = ui_label(side, FT.metric, TK.text3, "0");
    lv_obj_align(s_streak, LV_ALIGN_BOTTOM_LEFT, 0, -4);
    s_streak_text = ui_label(side, FT.label, TK.text2, "");

    s_row = ui_card_row(body, TOP_H + UI_GAP, UI_BODY_H - TOP_H - UI_GAP);
    views_build(body);

    // Open work: three big counts side by side.
    lv_obj_t *work = ui_card(s_row);
    lv_obj_set_height(work, LV_PCT(100));
    lv_obj_set_flex_grow(work, 1);
    ui_section(work, "OPEN WORK", TK.text2);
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
        lv_obj_t *name = ui_label(c, FT.heading, TK.text, EN[i]);
        lv_obj_set_pos(name, 0, 60);
        s_count_sub[i] = ui_label(c, FT.caption, TK.text2, EN2[i]);
        lv_obj_set_width(s_count_sub[i], LV_PCT(96));
        lv_obj_set_pos(s_count_sub[i], 0, 86);
    }

    // CI: the latest run of each chosen repository.
    s_ci_card = ui_card(s_row);
    lv_obj_set_height(s_ci_card, LV_PCT(100));
    lv_obj_set_width(s_ci_card, 300);
    ui_section(s_ci_card, "CI · LATEST RUN", TK.text2);
    s_ci_none = ui_label(s_ci_card, FT.label, TK.text3, "No repositories chosen in the Bureau app.");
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
        ui_chip_make(&s_ci[i].chip, line, 4);
        lv_obj_align(s_ci[i].chip.obj, LV_ALIGN_RIGHT_MID, 0, 0);
    }
    refresh();
}

// How long the computer has been there without sending anything, timed whether or not the
// page is built: from the first event after boot, and again from each (re)connection. And the
// answer to an opened pull request, also built or not.
static void model(int ev)
{
    if (ev == UI_EV_ONLINE || !s_wait_from) s_wait_from = lv_tick_get() | 1;
    if (ev == UI_EV_RESULT) on_result();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_GITHUB: refresh(); break;
    case UI_EV_ONLINE: refresh(); break;
    case UI_EV_TICK:
        if (!have_data()) empty_refresh();
        else if (s_shown && have_repos() && ++s_ticks % 30 == 0) refresh_view();  // the ages move on
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        if (!s_shown) {
            s_view = VIEW_OVERVIEW;  // the next visit starts at the overview
            refresh_view();
        }
        anim_refresh(s_shown);
        break;
    default: break;
    }
}

const ui_page_t ui_page_github = {
    .name = "GitHub", .key = "github", .glyph = UI_GLYPH_BRANCH, .identity = UI_ID_GITHUB,
    .setting = SET_TAB_GITHUB, .caps = CAP_GITHUB, .dock_rank = 7,
    .build = build, .event = event, .model = model, .back = back,
};
