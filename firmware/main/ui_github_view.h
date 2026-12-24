// The GitHub view: how the GitHub page reads, and which repositories are failing.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_github_view.c). Given the
// `github` message in the model and the time since it came, it answers what the page shows at all
// (the repositories, the older chart, or why it is empty), the strip of totals, each
// repository's tile, the words and tones of CI and of a count, and whether the board's firmware
// is behind its release. ui_github.c only paints the answer (the tones become theme colours
// there). "Failing" is one rule, shared with Home's alert line (ui_agents.c).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_types.h"

enum {
    UI_GH_TONE_QUIET,  // unknown
    UI_GH_TONE_PLAIN,  // secondary text: nothing to do here
    UI_GH_TONE_TEXT,
    UI_GH_TONE_OK,
    UI_GH_TONE_WARN,
    UI_GH_TONE_HOT,
};

// ---- the page --------------------------------------------------------------------------------
#define UI_GH_WAIT_MS (20 * 1000)  // after this long online with nothing, suspect the token
enum {
    UI_GH_PAGE_OFFLINE,
    UI_GH_PAGE_WAITING,  // nothing has come yet
    UI_GH_PAGE_NOTHING,  // nor for UI_GH_WAIT_MS: the token may have expired
    UI_GH_PAGE_CHART,    // from a companion that sends no repositories: contributions, counts, CI
    UI_GH_PAGE_REPOS,
};
// `waited_ms`: how long the computer has been there.
int ui_github_page(const ui_github_t *g, bool online, uint32_t waited_ms);

// ---- words -----------------------------------------------------------------------------------
// A UI_CI_* as a word ("Passing") and its tone; anything else counts as unknown.
const char *ui_github_ci_text(int ci);
uint8_t ui_github_ci_tone(int ci);
// A count the way a tile has room for it: "1,284", "99,999+" from there on, a dash when negative.
void ui_github_count_text(char *buf, int n, int64_t count);
// An age as of the message, `since_s` ago: "4 min"; a dash when unknown (-1).
void ui_github_age_text(char *buf, int n, int age_s, int since_s);

// ---- the repositories ------------------------------------------------------------------------
// The CI state a repository stands for: a failing default branch wins, then a run in progress.
int ui_github_repo_ci(const ui_gh_repo_t *r);
// How many are failing, by that rule (from an older companion: by its `ci` list, all it sends);
// `name` (may be NULL) gets the first one's, else NULL.
int ui_github_failing(const ui_github_t *g, const char **name);

enum { UI_GH_SUM_PRS, UI_GH_SUM_CI, UI_GH_SUM_ISSUES, UI_GH_SUM_MINUTES, UI_GH_SUM_COUNT };
typedef struct {
    bool known;      // else a dash
    char value[24];  // "3"; "3+" when a repository's part of it could not be read
    char of[32];     // beside the value, smaller: "/ 3,000", "of 4 known" (CI); "" for none
    uint8_t tone;
} ui_github_sum_t;
// One of the totals over all the repositories (UI_GH_SUM_*).
void ui_github_sum(const ui_github_t *g, int which, ui_github_sum_t *s);

typedef struct {
    uint8_t dot_tone;
    char ci[64];      // "CI failing · 1 d"
    uint8_t ci_tone;
    char prs[40];     // "2 PRs need you"
    uint8_t prs_tone;
    char issues[40];  // "1 issue for you"
    uint8_t issues_tone;
} ui_github_tile_t;
void ui_github_tile(const ui_gh_repo_t *r, int since_s, ui_github_tile_t *t);

// ---- the board's firmware -----------------------------------------------------------------------
enum { UI_GH_FW_UNKNOWN, UI_GH_FW_CURRENT, UI_GH_FW_UPDATE };
// The board's version (`board`, "" unknown) against the newest release ("v0.4.12" or "0.4.12").
int ui_github_firmware(const char *latest, const char *board);

// "All apps": "CI failing", "2 PRs for you" ("2+" as the strip says when a repository could not
// be read), "CI passing" (every repository), or from an older companion "3 open PRs"; "" when
// there is nothing to say. True when it is "CI failing".
bool ui_github_line(const ui_github_t *g, char *buf, int n);
