// Based on Desk Hub's display.h (MIT). See THIRD_PARTY_NOTICES.md.
#pragma once

#include <stdbool.h>

#include "esp_err.h"
#include "perf.h"

// Starts LVGL, the display driver, touch input and the LVGL task.
esp_err_t display_start(void);

// Every LVGL call from outside the LVGL task must hold this lock.
void display_lock(void);
void display_unlock(void);

// Debug reads stay blocked until the panel has redrawn after leaving the screen.
void display_set_sensitive(bool on);
bool display_is_sensitive(void);

// For the debug pages (debug_web.c). Any task.
// Frame timing and touch counters (perf.h).
void display_perf_snapshot(perf_snapshot_t *out);
// Bytes never used on the LVGL task's stack, or -1.
int display_lvgl_stack_free(void);
// Copies `rows` rows of the panel's frame buffer, from row y0 (RGB565, BOARD_WIDTH * 2 bytes
// each), into dst. Takes the display lock for the copy only, not for sending it.
bool display_read_rows(int y0, int rows, uint8_t *dst);
