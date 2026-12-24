// The GitHub view (main/ui_github_view.c): what the page shows, the totals, the tiles, the words of
// CI, which repositories are failing and whether the firmware is behind. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_github_view.h"
#include "ui_model.h"

// ui_text.c reads its settings from the model.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

#define DASH "\xE2\x80\x94"

static ui_github_t g;
static void reset(void)
{
    memset(&g, 0, sizeof(g));
    g.actions_used = g.actions_included = -1;
}

// A repository: its CI on the default branch and elsewhere, and its two counts (-1 unknown).
static ui_gh_repo_t *repo(const char *name, int ci_main, int ci_branch, int prs, int issues)
{
    ui_gh_repo_t *r = &g.repos[g.n_repos++];
    memset(r, 0, sizeof(*r));
    snprintf(r->name, sizeof(r->name), "%s", name);
    r->ci_main = ci_main;
    r->ci_branch = ci_branch;
    r->prs_need_you = prs;
    r->issues_for_you = issues;
    r->ci_age_s = 60;
    return r;
}

static ui_github_sum_t sum(int which)
{
    ui_github_sum_t s;
    ui_github_sum(&g, which, &s);
    return s;
}

static void test_page(void)
{
    reset();
    CHECK(ui_github_page(&g, false, 0) == UI_GH_PAGE_OFFLINE);
    CHECK(ui_github_page(&g, false, UI_GH_WAIT_MS) == UI_GH_PAGE_OFFLINE);
    CHECK(ui_github_page(&g, true, UI_GH_WAIT_MS - 1) == UI_GH_PAGE_WAITING);
    CHECK(ui_github_page(&g, true, UI_GH_WAIT_MS) == UI_GH_PAGE_NOTHING);
    g.prs = g.reviews = g.issues = -1;  // counts that couldn't be read are not data
    CHECK(ui_github_page(&g, true, 0) == UI_GH_PAGE_WAITING);
    snprintf(g.user, sizeof(g.user), "octo");
    CHECK(ui_github_page(&g, true, UI_GH_WAIT_MS) == UI_GH_PAGE_CHART);
    repo("bureau", UI_CI_UNKNOWN, UI_CI_UNKNOWN, -1, -1);
    CHECK(ui_github_page(&g, true, UI_GH_WAIT_MS) == UI_GH_PAGE_REPOS);
}

static void test_words(void)
{
    CHECK_STR(ui_github_ci_text(UI_CI_UNKNOWN), "Unknown");
    CHECK_STR(ui_github_ci_text(UI_CI_SUCCESS), "Passing");
    CHECK_STR(ui_github_ci_text(UI_CI_FAILURE), "Failing");
    CHECK_STR(ui_github_ci_text(UI_CI_RUNNING), "Running");
    CHECK_STR(ui_github_ci_text(-1), "Unknown");
    CHECK_STR(ui_github_ci_text(4), "Unknown");
    CHECK(ui_github_ci_tone(UI_CI_FAILURE) == UI_GH_TONE_HOT && ui_github_ci_tone(9) == UI_GH_TONE_QUIET);
    char b[24];
    ui_github_count_text(b, sizeof(b), -1);
    CHECK_STR(b, DASH);
    ui_github_count_text(b, sizeof(b), 0);
    CHECK_STR(b, "0");
    ui_github_count_text(b, sizeof(b), 99999);
    CHECK_STR(b, "99,999");
    ui_github_count_text(b, sizeof(b), 6000000000LL);
    CHECK_STR(b, "99,999+");
    ui_github_age_text(b, sizeof(b), -1, 500);
    CHECK_STR(b, DASH);
    ui_github_age_text(b, sizeof(b), 240, 60);
    CHECK_STR(b, "5 min");
}

static void test_sums(void)
{
    reset();
    repo("a", UI_CI_SUCCESS, UI_CI_SUCCESS, 2, 0);
    repo("b", UI_CI_FAILURE, UI_CI_RUNNING, 1, 4);
    ui_github_sum_t s = sum(UI_GH_SUM_PRS);
    CHECK_STR(s.value, "3");
    CHECK(s.known && s.tone == UI_GH_TONE_WARN && !s.of[0]);
    s = sum(UI_GH_SUM_CI);
    CHECK_STR(s.value, "1");
    CHECK(s.known && s.tone == UI_GH_TONE_HOT && !s.of[0]);
    s = sum(UI_GH_SUM_ISSUES);
    CHECK_STR(s.value, "4");
    CHECK(s.tone == UI_GH_TONE_TEXT);
    // All well, and every repository read.
    reset();
    repo("a", UI_CI_SUCCESS, UI_CI_FAILURE, 0, 0);  // a branch that fails is not the repository failing
    CHECK(sum(UI_GH_SUM_PRS).tone == UI_GH_TONE_TEXT && sum(UI_GH_SUM_CI).tone == UI_GH_TONE_OK);
    CHECK_STR(sum(UI_GH_SUM_CI).value, "0");
    CHECK(sum(UI_GH_SUM_ISSUES).tone == UI_GH_TONE_PLAIN);
    // Nothing could be read: a dash, never 0.
    reset();
    repo("a", UI_CI_UNKNOWN, UI_CI_UNKNOWN, -1, -1);
    for (int i = 0; i < UI_GH_SUM_COUNT; i++) CHECK(!sum(i).known && !sum(i).of[0]);
    // Some could not be read: what is known is a lower bound, and "none" isn't known at all.
    reset();
    repo("a", UI_CI_SUCCESS, UI_CI_UNKNOWN, 2, 0);
    repo("b", UI_CI_UNKNOWN, UI_CI_UNKNOWN, -1, -1);
    s = sum(UI_GH_SUM_PRS);
    CHECK_STR(s.value, "2+");
    CHECK(s.known && s.tone == UI_GH_TONE_WARN);
    CHECK(!sum(UI_GH_SUM_ISSUES).known);
    // CI is often unknown for good (a repository without any): say how many it is out of, and
    // don't call it all well.
    s = sum(UI_GH_SUM_CI);
    CHECK_STR(s.value, "0");
    CHECK_STR(s.of, "of 1 known");
    CHECK(s.known && s.tone == UI_GH_TONE_TEXT);
    g.repos[0].ci_main = UI_CI_FAILURE;
    s = sum(UI_GH_SUM_CI);
    CHECK_STR(s.value, "1");
    CHECK_STR(s.of, "of 1 known");
    CHECK(s.tone == UI_GH_TONE_HOT);
    g.repos[0].prs_need_you = 1000000000;
    CHECK_STR(sum(UI_GH_SUM_PRS).value, "99,999+");  // one "+" is enough
    // Six of the largest counts the parser lets through.
    reset();
    for (int i = 0; i < UI_GH_TILES; i++) repo("x", UI_CI_FAILURE, UI_CI_FAILURE, 1000000000, 1000000000);
    CHECK_STR(sum(UI_GH_SUM_PRS).value, "99,999+");
    CHECK_STR(sum(UI_GH_SUM_CI).value, "6");

    // CI minutes: the allowance beside them when there is room.
    g.actions_used = 1240;
    s = sum(UI_GH_SUM_MINUTES);
    CHECK(s.known);
    CHECK_STR(s.value, "1,240");
    CHECK_STR(s.of, "/ " DASH);
    g.actions_included = 3000;
    CHECK_STR(sum(UI_GH_SUM_MINUTES).of, "/ 3,000");
    g.actions_used = 10000;
    CHECK(!sum(UI_GH_SUM_MINUTES).of[0]);
}

static void test_tile(void)
{
    ui_github_tile_t t;
    reset();
    ui_gh_repo_t *r = repo("a", UI_CI_SUCCESS, UI_CI_RUNNING, 1, 1);
    ui_github_tile(r, 60, &t);
    CHECK_STR(t.ci, "CI running · 2 min");
    CHECK(t.dot_tone == UI_GH_TONE_WARN && t.ci_tone == UI_GH_TONE_PLAIN);
    CHECK_STR(t.prs, "1 PR needs you");
    CHECK_STR(t.issues, "1 issue for you");
    CHECK(t.prs_tone == UI_GH_TONE_WARN && t.issues_tone == UI_GH_TONE_TEXT);
    r->ci_main = UI_CI_FAILURE;  // a failing default branch wins over a run in progress
    r->ci_age_s = -1;
    r->prs_need_you = r->issues_for_you = 0;
    ui_github_tile(r, 60, &t);
    CHECK_STR(t.ci, "CI failing");
    CHECK(t.dot_tone == UI_GH_TONE_HOT && t.ci_tone == UI_GH_TONE_HOT);
    CHECK_STR(t.prs, "0 PRs need you");
    CHECK(t.prs_tone == UI_GH_TONE_PLAIN && t.issues_tone == UI_GH_TONE_PLAIN);
    r->ci_main = r->ci_branch = UI_CI_UNKNOWN;
    r->ci_age_s = 60;
    r->prs_need_you = r->issues_for_you = -1;
    ui_github_tile(r, 60, &t);
    CHECK_STR(t.ci, "CI " DASH);
    CHECK_STR(t.prs, DASH " PRs need you");
    CHECK_STR(t.issues, DASH " issues for you");
    CHECK(t.ci_tone == UI_GH_TONE_QUIET && t.prs_tone == UI_GH_TONE_QUIET && t.issues_tone == UI_GH_TONE_QUIET);
}

static void test_failing(void)
{
    const char *name = "x";
    reset();
    CHECK(ui_github_failing(&g, &name) == 0 && name == NULL);
    for (int i = 0; i < UI_GH_TILES; i++) repo("ok", UI_CI_SUCCESS, UI_CI_FAILURE, 0, 0);
    CHECK(ui_github_failing(&g, NULL) == 0);
    g.repos[4].ci_main = g.repos[5].ci_main = UI_CI_FAILURE;
    snprintf(g.repos[4].name, sizeof(g.repos[4].name), "fifth");
    CHECK(ui_github_failing(&g, &name) == 2);
    CHECK_STR(name, "fifth");
}

static void test_firmware(void)
{
    CHECK(ui_github_firmware("0.4.12", "") == UI_GH_FW_UNKNOWN);
    CHECK(ui_github_firmware("v0.4.12", "0.4.11") == UI_GH_FW_UPDATE);
    CHECK(ui_github_firmware("0.4.12", "v0.4.12") == UI_GH_FW_CURRENT);
    CHECK(ui_github_firmware("0.4.9", "0.4.12") == UI_GH_FW_CURRENT);  // numbers, not text
    CHECK(ui_github_firmware("0.5", "0.4.12") == UI_GH_FW_UPDATE);
    CHECK(ui_github_firmware("1.0.0", "0.9.9") == UI_GH_FW_UPDATE);
    // A tag that is no version says nothing about the board's: never "Up to date".
    static const char *const NO_VERSION[] = {"nonsense", "", "v", "latest", "release-0.9", ".5", "-1.0", "vv1.0"};
    for (size_t i = 0; i < sizeof(NO_VERSION) / sizeof(NO_VERSION[0]); i++) {
        CHECK(ui_github_firmware(NO_VERSION[i], "0.4.12") == UI_GH_FW_UNKNOWN);
        CHECK(ui_github_firmware("0.4.12", NO_VERSION[i]) == UI_GH_FW_UNKNOWN);
    }
    CHECK(ui_github_firmware("99999999999999999999.0", "0.1") == UI_GH_FW_UPDATE);
}

// "All apps": the same totals as the strip, so one unreadable repository makes "2+".
static void test_line(void)
{
    char b[48];
    reset();
    CHECK(!ui_github_line(&g, b, sizeof(b)) && strcmp(b, "") == 0);
    g.prs = 3;  // an older companion: its open PRs
    CHECK(!ui_github_line(&g, b, sizeof(b)) && strcmp(b, "3 open PRs") == 0);
    g.prs = 1;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "1 open PR") == 0);
    reset();
    repo("a", UI_CI_UNKNOWN, UI_CI_UNKNOWN, -1, 0);
    CHECK(!ui_github_line(&g, b, sizeof(b)) && strcmp(b, "") == 0);
    g.repos[0].ci_main = UI_CI_SUCCESS;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "CI passing") == 0);
    g.repos[0].prs_need_you = 0;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "CI passing") == 0);
    g.repos[0].prs_need_you = 1;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "1 PR for you") == 0);
    repo("b", UI_CI_SUCCESS, UI_CI_UNKNOWN, 1, 0);
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "2 PRs for you") == 0);
    repo("c", UI_CI_RUNNING, UI_CI_UNKNOWN, -1, 0);  // its PRs couldn't be read: not a complete total
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "2+ PRs for you") == 0);
    CHECK(strcmp(sum(UI_GH_SUM_PRS).value, "2+") == 0);  // what the page's strip says
    g.repos[0].prs_need_you = 1234;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "1,235+ PRs for you") == 0);
    g.repos[0].prs_need_you = 100000;  // the largest form: its "+" already says "at least"
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "99,999+ PRs for you") == 0);
    g.repos[0].prs_need_you = 1;
    g.repos[0].prs_need_you = g.repos[1].prs_need_you = 0;
    ui_github_line(&g, b, sizeof(b));
    CHECK(strcmp(b, "") == 0);  // one still running: not "passing"
    g.repos[1].ci_main = UI_CI_FAILURE;
    CHECK(ui_github_line(&g, b, sizeof(b)) && strcmp(b, "CI failing") == 0);
}

int main(void)
{
    test_page();
    test_words();
    test_sums();
    test_tile();
    test_failing();
    test_firmware();
    test_line();
    printf("test_github_view: %d checks passed\n", checks);
    return 0;
}
