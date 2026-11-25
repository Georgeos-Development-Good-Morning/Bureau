// Tests for the pure layout maths (main/ui_layout.c): the balanced 1-6 grid used by
// Lights and Shortcuts, and Home's bento board. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_layout.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static bool overlap(ui_cell_t a, ui_cell_t b)
{
    return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

static void grid_tests(void)
{
    CHECK(ui_grid_rows(0) == 0 && ui_grid_rows(-3) == 0 && ui_grid_first_row(0) == 0);
    CHECK(ui_grid_rows(1) == 1 && ui_grid_rows(3) == 1 && ui_grid_rows(4) == 2 && ui_grid_rows(6) == 2);
    CHECK(ui_grid_first_row(4) == 2 && ui_grid_first_row(5) == 3 && ui_grid_first_row(6) == 3);
    // Out of range asks get an empty cell.
    ui_cell_t z = ui_grid_cell(3, 3, 768, 400, 12);
    CHECK(z.w == 0 && z.h == 0);
    z = ui_grid_cell(3, -1, 768, 400, 12);
    CHECK(z.w == 0);
    // The Lights page with five lights: 3 + 2, the lower cards wider (the numbers it always had).
    ui_cell_t c = ui_grid_cell(5, 0, 768, 324, 12);
    CHECK(c.x == 0 && c.y == 0 && c.w == 248 && c.h == 156);
    c = ui_grid_cell(5, 3, 768, 324, 12);
    CHECK(c.x == 0 && c.y == 168 && c.w == 378 && c.h == 156);
    c = ui_grid_cell(5, 4, 768, 324, 12);
    CHECK(c.x == 390 && c.y == 168);
    // Every size from 1 to 6 over many areas: inside the area, no overlaps, each row
    // filled to within rounding, the second row never has more items than the first.
    for (int w = 100; w <= 900; w += 37) {
        for (int h = 60; h <= 500; h += 41) {
            for (int gap = 0; gap <= 16; gap += 4) {
                for (int n = 1; n <= 6; n++) {
                    ui_cell_t cell[6];
                    int first = ui_grid_first_row(n);
                    CHECK(n - first <= first);
                    for (int k = 0; k < n; k++) {
                        cell[k] = ui_grid_cell(n, k, w, h, gap);
                        CHECK(cell[k].x >= 0 && cell[k].y >= 0 && cell[k].w > 0 && cell[k].h > 0);
                        CHECK(cell[k].x + cell[k].w <= w && cell[k].y + cell[k].h <= h);
                        for (int j = 0; j < k; j++) CHECK(!overlap(cell[j], cell[k]));
                    }
                    int last1 = first - 1, last = n - 1;
                    int in_row = first;
                    CHECK(w - (cell[last1].x + cell[last1].w) < in_row);
                    if (n > first) CHECK(w - (cell[last].x + cell[last].w) < n - first);
                    if (n > first) CHECK(cell[last].w >= cell[0].w);
                }
            }
        }
    }
}

// Home's real configuration (ui_home.c).
enum { T_CLOCK, T_WEATHER, T_MUSIC, T_CONNECT, T_SYSTEM, T_CLAUDE, T_AGENDA, T_TRANSIT, T_LIGHTS, T_SHOPPING, T_COUNT };
static const int WEIGHT[T_COUNT] = {300, 176, 268, 380, 176, 168, 168, 152, 236, 220};
static const int PRIORITY[] = {T_CONNECT, T_CLAUDE, T_SYSTEM, T_LIGHTS, T_TRANSIT, T_AGENDA, T_SHOPPING};
static const ui_home_spec_t SPEC = {
    .n = T_COUNT, .row1_count = T_CONNECT, .weight = WEIGHT, .row2_priority = PRIORITY,
    .n_priority = sizeof(PRIORITY) / sizeof(PRIORITY[0]), .row2_max = 4, .screen_w = 800, .margin = 16,
    .gap = 12, .row1_y = 16, .row1_h = 196, .row1_h_alone = 400 - 16 - 12, .row2_y = 224, .row2_h = 164,
};

static int row_count(const ui_home_tile_t *t, int from, int to)
{
    int n = 0;
    for (int i = from; i < to; i++) n += t[i].on;
    return n;
}

// The tiles of one row, left to right, cover margin..screen_w-margin with exact gaps.
static void check_row(const ui_home_tile_t *t, int from, int to, int y, int h)
{
    int x = 16, n = 0;
    for (int i = from; i < to; i++) {
        if (!t[i].on) continue;
        CHECK(t[i].at.x == x && t[i].at.y == y && t[i].at.h == h && t[i].at.w > 0);
        x += t[i].at.w + 12;
        n++;
    }
    if (n) CHECK(x - 12 == 800 - 16);
}

static void home_tests(void)
{
    ui_home_tile_t t[T_COUNT];
    bool want[T_COUNT];
    // Everything online: clock, weather, music; row 2 keeps system, agenda, transit, lights
    // (shopping is last in priority and stays out).
    for (int i = 0; i < T_COUNT; i++) want[i] = true;
    want[T_CONNECT] = want[T_CLAUDE] = false;
    CHECK(ui_home_layout(&SPEC, want, t) == 7);
    CHECK(t[T_SYSTEM].on && t[T_AGENDA].on && t[T_TRANSIT].on && t[T_LIGHTS].on && !t[T_SHOPPING].on);
    check_row(t, 0, 3, 16, 196);
    check_row(t, 3, T_COUNT, 224, 164);
    CHECK(t[T_CLOCK].at.w == 300 && t[T_WEATHER].at.w == 176 && t[T_MUSIC].at.w == 268);
    // A Claude session waiting: it comes in, agenda (least important left) steps out.
    want[T_CLAUDE] = true;
    ui_home_layout(&SPEC, want, t);
    CHECK(t[T_CLAUDE].on && !t[T_AGENDA].on && t[T_TRANSIT].on && !t[T_SHOPPING].on);
    // Offline: connect takes the first place in row 2.
    memset(want, 0, sizeof(want));
    want[T_CLOCK] = want[T_WEATHER] = want[T_CONNECT] = want[T_SHOPPING] = true;
    CHECK(ui_home_layout(&SPEC, want, t) == 4);
    CHECK(t[T_CONNECT].on && t[T_SHOPPING].on && t[T_CONNECT].at.x == 16);
    check_row(t, 3, T_COUNT, 224, 164);
    // Only the clock: it takes row 1 and row 2's room.
    memset(want, 0, sizeof(want));
    want[T_CLOCK] = true;
    CHECK(ui_home_layout(&SPEC, want, t) == 1);
    CHECK(t[T_CLOCK].at.x == 16 && t[T_CLOCK].at.w == 768 && t[T_CLOCK].at.h == 372);
    // Nothing at all is fine too.
    memset(want, 0, sizeof(want));
    CHECK(ui_home_layout(&SPEC, want, t) == 0);
    // Every combination: row 2 holds at most four, always the most important wanted ones;
    // rows fill the width exactly; row 1 is tall when row 2 is empty.
    for (int mask = 0; mask < (1 << T_COUNT); mask++) {
        for (int i = 0; i < T_COUNT; i++) want[i] = (mask >> i) & 1;
        int n = ui_home_layout(&SPEC, want, t);
        int n2 = row_count(t, 3, T_COUNT);
        CHECK(n == row_count(t, 0, 3) + n2 && n2 <= 4);
        for (int i = 0; i < T_COUNT; i++) CHECK(!t[i].on || want[i]);
        for (int i = 0; i < 3; i++) CHECK(t[i].on == want[i]);
        int seen = 0;
        for (size_t p = 0; p < sizeof(PRIORITY) / sizeof(PRIORITY[0]); p++) {
            int k = PRIORITY[p];
            if (!want[k]) continue;
            CHECK(t[k].on == (seen < 4));
            seen++;
        }
        check_row(t, 0, 3, 16, n2 ? 196 : 372);
        check_row(t, 3, T_COUNT, 224, 164);
    }
    // A degenerate spec (zero weights, priorities out of range or repeated) stays in bounds.
    static const int ZERO[4] = {0, 0, 0, 0};
    static const int BAD[] = {9, -1, 2, 2, 3};
    ui_home_spec_t s = {.n = 4, .row1_count = 2, .weight = ZERO, .row2_priority = BAD, .n_priority = 5,
                        .row2_max = 4, .screen_w = 800, .margin = 16, .gap = 12, .row1_h = 100, .row1_h_alone = 200,
                        .row2_y = 120, .row2_h = 80};
    bool all[4] = {true, true, true, true};
    ui_home_tile_t o[4];
    CHECK(ui_home_layout(&s, all, o) == 4);
    CHECK(o[0].at.w == 378 && o[1].at.x + o[1].at.w == 784 && o[2].at.w == 378 && o[3].at.x + o[3].at.w == 784);
}

int main(void)
{
    grid_tests();
    home_tests();
    printf("layout: %d checks pass\n", checks);
    return 0;
}
