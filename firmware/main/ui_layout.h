// Layout maths with no LVGL in it, so it can be tested on the host (firmware/tests/test_layout.c):
// Home's bento board and the balanced grid that Lights and Shortcuts lay their cards out in.
#pragma once

#include <stdbool.h>

// A rectangle in the parent's coordinates.
typedef struct {
    int x, y, w, h;
} ui_cell_t;

// ---- balanced grid --------------------------------------------------------------------------
// 1-3 items sit in one row, 4-6 in two; the first row takes the odd one (5 = 3 + 2) and the
// second row's items are wider, so a row never has a hole. `w` x `h` is the whole area,
// `gap` the space between items. Returns the number of rows (0 when n <= 0).
int ui_grid_rows(int n);
// How many items go in the first row.
int ui_grid_first_row(int n);
// Item k (0-based) of n. Rows share the height equally.
ui_cell_t ui_grid_cell(int n, int k, int w, int h, int gap);

// ---- Home's board ---------------------------------------------------------------------------
#define UI_HOME_MAX_TILES 16

typedef struct {
    int n;                       // tiles, at most UI_HOME_MAX_TILES
    int row1_count;              // tiles [0, row1_count) are row 1; the rest compete for row 2
    const int *weight;           // share of its row each tile takes (scaled to fill the row)
    const int *row2_priority;    // row-2 tiles, most important first
    int n_priority;
    int row2_max;                // at most this many tiles in row 2
    int screen_w, margin, gap;
    int row1_y, row1_h;          // row 1 when row 2 has tiles
    int row1_h_alone;            // row 1 when row 2 is empty (it takes the room)
    int row2_y, row2_h;
} ui_home_spec_t;

typedef struct {
    bool on;       // on the board
    ui_cell_t at;  // where; only meaningful when on
} ui_home_tile_t;

// Picks the tiles that make it onto the board and places them. `want[t]`: tile t has
// something to show. Row 2 takes up to row2_max of the wanted tiles in priority order,
// then shows them in tile order so they don't jump around. Each row's tiles share
// screen_w - 2 * margin by weight; the last one takes what rounding left.
// Returns how many tiles are on the board.
int ui_home_layout(const ui_home_spec_t *spec, const bool *want, ui_home_tile_t *out);

// One row: n tiles with these weights from x = margin to screen_w - margin.
void ui_layout_row(const int *weights, int n, int screen_w, int margin, int gap, int *x, int *w);
