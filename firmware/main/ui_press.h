// When a press on a button that appeared by itself counts (no LVGL: firmware/tests/test_press.c).
//
// A question that comes up unasked ("Allow?", "Needs you") may appear under a finger that is on
// its way to something else, or be lit by the very touch that wakes the screen. So a press counts
// only when the whole of it came after a grace period that starts when the question appeared, its
// subject changed or the screen woke; never while the screen is dark; and it is cancelled when the
// finger slides off the button, is lost or scrolls. Time is the UI's millisecond clock.
#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint32_t armed_at;   // the grace runs from here
    bool press_valid;    // a press under way began after the grace
    bool release_valid;  // LVGL sends RELEASED before CLICKED
} ui_press_t;

// Starts the grace over (the question appeared, changed its subject, or the screen woke), and
// cancels a press under way.
void ui_press_arm(ui_press_t *p, uint32_t now);
// Whether a press that begins now counts.
bool ui_press_counts(const ui_press_t *p, uint32_t now, uint32_t grace_ms, bool screen_asleep);
// The finger went down on the button / came up on it / slid off it, was lost or scrolled.
void ui_press_down(ui_press_t *p, uint32_t now, uint32_t grace_ms, bool screen_asleep);
void ui_press_up(ui_press_t *p);
void ui_press_cancel(ui_press_t *p);
// The button's click: true when the press that made it counts (once). Not while the screen is dark.
bool ui_press_click(ui_press_t *p, bool screen_asleep);
