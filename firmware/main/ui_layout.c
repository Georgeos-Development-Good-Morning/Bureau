// Layout maths with no LVGL in it (see ui_layout.h). Tested in firmware/tests/test_layout.c.
#include "ui_layout.h"

#include <string.h>

// ---- balanced grid --------------------------------------------------------------------------
int ui_grid_rows(int n)
{
    if (n <= 0) return 0;
    return n <= 3 ? 1 : 2;
}

int ui_grid_first_row(int n)
{
    if (n <= 0) return 0;
    return n <= 3 ? n : (n + 1) / 2;  // 4: 2 + 2, 5: 3 + 2, 6: 3 + 3
}

ui_cell_t ui_grid_cell(int n, int k, int w, int h, int gap)
{
    ui_cell_t c = {0, 0, 0, 0};
    if (n <= 0 || k < 0 || k >= n) return c;
    int rows = ui_grid_rows(n), first = ui_grid_first_row(n);
    int row = k < first ? 0 : 1;
    int in_row = row == 0 ? first : n - first;
    int col = row == 0 ? k : k - first;
    c.h = rows == 1 ? h : (h - gap) / 2;
    c.w = (w - (in_row - 1) * gap) / in_row;
    c.x = col * (c.w + gap);
    c.y = row * (c.h + gap);
    return c;
}

// ---- Home's board ---------------------------------------------------------------------------
void ui_layout_row(const int *weights, int n, int screen_w, int margin, int gap, int *x, int *w)
{
    int total = 0, at = margin;
    for (int i = 0; i < n; i++) total += weights[i] > 0 ? weights[i] : 0;
    int room = screen_w - 2 * margin - (n - 1) * gap;
    for (int i = 0; i < n; i++) {
        // No usable weights: equal shares.
        int wt = total > 0 ? (weights[i] > 0 ? weights[i] : 0) : 1, sum = total > 0 ? total : n;
        w[i] = i == n - 1 ? screen_w - margin - at : room * wt / sum;
        x[i] = at;
        at += w[i] + gap;
    }
}

static void place(const ui_home_spec_t *s, const int *tiles, int n, int y, int h, ui_home_tile_t *out)
{
    int wt[UI_HOME_MAX_TILES] = {0}, x[UI_HOME_MAX_TILES], w[UI_HOME_MAX_TILES];
    for (int i = 0; i < n; i++) wt[i] = s->weight[tiles[i]];
    ui_layout_row(wt, n, s->screen_w, s->margin, s->gap, x, w);
    for (int i = 0; i < n; i++) out[tiles[i]].at = (ui_cell_t){x[i], y, w[i], h};
}

int ui_home_layout(const ui_home_spec_t *s, const bool *want, ui_home_tile_t *out)
{
    int n = s->n < UI_HOME_MAX_TILES ? s->n : UI_HOME_MAX_TILES;
    int r1 = s->row1_count < n ? s->row1_count : n;
    bool in2[UI_HOME_MAX_TILES] = {0};
    int count = 0;
    for (int i = 0; i < s->n_priority; i++) {
        int t = s->row2_priority[i];
        if (t >= r1 && t < n && want[t] && !in2[t] && count < s->row2_max) {
            in2[t] = true;
            count++;
        }
    }
    int row1[UI_HOME_MAX_TILES] = {0}, n1 = 0, row2[UI_HOME_MAX_TILES] = {0}, n2 = 0;
    memset(out, 0, sizeof(*out) * (size_t)n);
    for (int t = 0; t < r1; t++) {
        if (want[t]) row1[n1++] = t;
    }
    for (int t = r1; t < n; t++) {
        if (in2[t]) row2[n2++] = t;
    }
    place(s, row1, n1, s->row1_y, n2 ? s->row1_h : s->row1_h_alone, out);
    place(s, row2, n2, s->row2_y, s->row2_h, out);
    for (int i = 0; i < n1; i++) out[row1[i]].on = true;
    for (int i = 0; i < n2; i++) out[row2[i]].on = true;
    return n1 + n2;
}
