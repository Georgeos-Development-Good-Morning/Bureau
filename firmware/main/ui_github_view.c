// The GitHub view (see ui_github_view.h): the GitHub page's words and numbers, without LVGL.
#include "ui_github_view.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_text.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

// ---- the page --------------------------------------------------------------------------------
int ui_github_page(const ui_github_t *g, bool online, uint32_t waited_ms)
{
    if (g->n_repos > 0) return UI_GH_PAGE_REPOS;
    // An all-zero model is what "nothing received" looks like (the board clears it when the computer goes).
    if (g->n_weeks > 0 || g->n_ci > 0 || g->user[0] || g->total > 0 || g->prs > 0 || g->reviews > 0 || g->issues > 0) {
        return UI_GH_PAGE_CHART;
    }
    return !online ? UI_GH_PAGE_OFFLINE : waited_ms >= UI_GH_WAIT_MS ? UI_GH_PAGE_NOTHING : UI_GH_PAGE_WAITING;
}

// ---- words -----------------------------------------------------------------------------------
static int known_ci(int ci) { return ci < 0 || ci > UI_CI_RUNNING ? UI_CI_UNKNOWN : ci; }

const char *ui_github_ci_text(int ci)
{
    static const char *const TEXT[] = {"Unknown", "Passing", "Failing", "Running"};
    return TEXT[known_ci(ci)];
}

uint8_t ui_github_ci_tone(int ci)
{
    static const uint8_t TONE[] = {UI_GH_TONE_QUIET, UI_GH_TONE_OK, UI_GH_TONE_HOT, UI_GH_TONE_WARN};
    return TONE[known_ci(ci)];
}

// Nobody reads the digits of a larger number, and the tiles are narrow.
#define BIG_COUNT 99999
void ui_github_count_text(char *buf, int n, int64_t count)
{
    if (count < 0) snprintf(buf, n, DASH);
    else if (count > BIG_COUNT) snprintf(buf, n, "99,999+");
    else ui_thousands((int)count, buf, n);
}

void ui_github_age_text(char *buf, int n, int age_s, int since_s)
{
    if (age_s < 0) snprintf(buf, n, DASH);
    else ui_duration_text(buf, n, age_s + since_s, true);
}

// ---- the repositories ------------------------------------------------------------------------
int ui_github_repo_ci(const ui_gh_repo_t *r)
{
    if (r->ci_main == UI_CI_FAILURE) return UI_CI_FAILURE;
    if (r->ci_main == UI_CI_RUNNING || r->ci_branch == UI_CI_RUNNING) return UI_CI_RUNNING;
    return r->ci_main;
}

int ui_github_failing(const ui_github_t *g, const char **name)
{
    int n = 0;
    const char *first = NULL;
    // The `ci` list is for a board without the repositories: four of them, any branch's last run.
    bool repos = g->n_repos > 0;
    for (int i = 0; i < (repos ? g->n_repos : g->n_ci); i++) {
        if ((repos ? ui_github_repo_ci(&g->repos[i]) : g->ci[i].status) != UI_CI_FAILURE) continue;
        if (!n++) first = repos ? g->repos[i].name : g->ci[i].repo;
    }
    if (name) *name = first;
    return n;
}

void ui_github_sum(const ui_github_t *g, int which, ui_github_sum_t *s)
{
    s->of[0] = 0;
    if (which == UI_GH_SUM_MINUTES) {
        s->known = g->actions_used >= 0;
        s->tone = UI_GH_TONE_TEXT;
        ui_github_count_text(s->value, sizeof(s->value), g->actions_used);
        if (s->known && g->actions_used < 10000) {  // no room for the allowance beside a wider number
            char inc[24];
            ui_github_count_text(inc, sizeof(inc), g->actions_included);
            snprintf(s->of, sizeof(s->of), "/ %s", inc);
        }
        return;
    }
    int64_t sum = 0;
    int known = 0;
    for (int i = 0; i < g->n_repos; i++) {
        const ui_gh_repo_t *r = &g->repos[i];
        int v = which == UI_GH_SUM_PRS      ? r->prs_need_you
                : which == UI_GH_SUM_ISSUES ? r->issues_for_you
                : ui_github_repo_ci(r) == UI_CI_UNKNOWN ? -1
                                                        : ui_github_repo_ci(r) == UI_CI_FAILURE;
        if (v < 0) continue;
        sum += v;
        known++;
    }
    s->known = known > 0;
    ui_github_count_text(s->value, sizeof(s->value), sum);
    if (known && known < g->n_repos) {
        // Some could not be read: the total must not look complete.
        if (which == UI_GH_SUM_CI) {
            snprintf(s->of, sizeof(s->of), "of %d known", known);
        } else {
            s->known = sum > 0;  // "none" isn't known
            if (sum <= BIG_COUNT) strcat(s->value, "+");
        }
    }
    s->tone = which == UI_GH_SUM_PRS  ? (sum ? UI_GH_TONE_WARN : UI_GH_TONE_TEXT)
              : which == UI_GH_SUM_CI ? (sum ? UI_GH_TONE_HOT : s->of[0] ? UI_GH_TONE_TEXT : UI_GH_TONE_OK)
                                      : (sum ? UI_GH_TONE_TEXT : UI_GH_TONE_PLAIN);
}

void ui_github_tile(const ui_gh_repo_t *r, int since_s, ui_github_tile_t *t)
{
    static const char *const CI[] = {DASH, "passing", "failing", "running"};
    int ci = known_ci(ui_github_repo_ci(r));
    char num[24];
    t->dot_tone = ui_github_ci_tone(ci);
    t->ci_tone = ci == UI_CI_UNKNOWN ? UI_GH_TONE_QUIET : ci == UI_CI_FAILURE ? UI_GH_TONE_HOT : UI_GH_TONE_PLAIN;
    ui_github_age_text(num, sizeof(num), r->ci_age_s, since_s);
    if (ci == UI_CI_UNKNOWN || r->ci_age_s < 0) snprintf(t->ci, sizeof(t->ci), "CI %s", CI[ci]);
    else snprintf(t->ci, sizeof(t->ci), "CI %s · %s", CI[ci], num);
    // Counts: unknown is a dash in the quiet colour, a count that needs you stands out.
    ui_github_count_text(num, sizeof(num), r->prs_need_you);
    snprintf(t->prs, sizeof(t->prs), r->prs_need_you == 1 ? "%s PR needs you" : "%s PRs need you", num);
    t->prs_tone = r->prs_need_you < 0 ? UI_GH_TONE_QUIET : r->prs_need_you ? UI_GH_TONE_WARN : UI_GH_TONE_PLAIN;
    ui_github_count_text(num, sizeof(num), r->issues_for_you);
    snprintf(t->issues, sizeof(t->issues), r->issues_for_you == 1 ? "%s issue for you" : "%s issues for you", num);
    t->issues_tone = r->issues_for_you < 0 ? UI_GH_TONE_QUIET : r->issues_for_you ? UI_GH_TONE_TEXT : UI_GH_TONE_PLAIN;
}

// ---- the board's firmware -----------------------------------------------------------------------
static int ver_num(const char *s, int part)
{
    if (*s == 'v' || *s == 'V') s++;
    for (int k = 0; k < part; k++) {
        while (*s && *s != '.') s++;
        if (*s == '.') s++;
    }
    long n = strtol(s, NULL, 10);  // a part that is not a number is 0; huge ones are capped
    return n < 0 ? 0 : n > 999999 ? 999999 : (int)n;
}

// "0.4.12", "v0.5": a number where the major goes. A tag like "latest" names no version.
static bool is_version(const char *s)
{
    if (*s == 'v' || *s == 'V') s++;
    return *s >= '0' && *s <= '9';
}

int ui_github_firmware(const char *latest, const char *board)
{
    if (!is_version(latest) || !is_version(board)) return UI_GH_FW_UNKNOWN;
    for (int k = 0; k < 3; k++) {
        int x = ver_num(latest, k), y = ver_num(board, k);
        if (x != y) return x > y ? UI_GH_FW_UPDATE : UI_GH_FW_CURRENT;
    }
    return UI_GH_FW_CURRENT;
}

bool ui_github_line(const ui_github_t *g, char *buf, int n)
{
    buf[0] = 0;
    if (ui_github_failing(g, NULL) > 0) {
        snprintf(buf, n, "CI failing");
        return true;
    }
    ui_github_sum_t prs;
    ui_github_sum(g, UI_GH_SUM_PRS, &prs);
    if (g->n_repos && prs.known && strcmp(prs.value, "0") != 0) {
        snprintf(buf, n, strcmp(prs.value, "1") == 0 ? "%s PR for you" : "%s PRs for you", prs.value);
        return false;
    }
    if (g->n_repos) {
        int passing = 0;
        for (int i = 0; i < g->n_repos; i++) passing += ui_github_repo_ci(&g->repos[i]) == UI_CI_SUCCESS;
        if (passing == g->n_repos) snprintf(buf, n, "CI passing");
        return false;
    }
    if (g->prs > 0) snprintf(buf, n, g->prs == 1 ? "1 open PR" : "%d open PRs", g->prs);
    return false;
}
