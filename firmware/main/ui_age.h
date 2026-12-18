// How old something is, from two ticks of the 32-bit millisecond clock (lv_tick_get,
// ui_model_now). That clock comes round after 49.7 days: without care, data from a computer that
// has been away that long reads "just now". So an age stops at UI_AGE_MAX_MS.
//
// Two halves. ui_age_s() reads an age, wherever one is shown or compared. ui_age_hold() is called
// on the kept tick now and then (whoever owns it does so every second): it moves a tick older than
// the limit along with the clock, so the difference never gets to come round.
//
// No LVGL, nothing but arithmetic: firmware/tests/test_agents.c drives it.
#pragma once

#include <stdint.h>

#define UI_AGE_MAX_MS (30u * 24 * 3600 * 1000)  // 30 days: ui_age_hold() then has 19 more to be called in

// Some ticks are kept as `now | 1` (0 is their "none"), so they can be a moment ahead of the clock:
// that is an age of 0, not of 49.7 days.
#define UI_AGE_AHEAD_MS 1000u

// Milliseconds and whole seconds since tick `since`, at most UI_AGE_MAX_MS.
static inline uint32_t ui_age_ms(uint32_t now, uint32_t since)
{
    uint32_t ms = now - since;
    if (since - now <= UI_AGE_AHEAD_MS) return 0;
    return ms < UI_AGE_MAX_MS ? ms : UI_AGE_MAX_MS;
}
static inline int ui_age_s(uint32_t now, uint32_t since) { return (int)(ui_age_ms(now, since) / 1000); }

// Keeps `*since` from falling so far behind that the clock comes round to it. Never makes it 0,
// which several of them use for "none" (don't call it on one of those).
static inline void ui_age_hold(uint32_t now, uint32_t *since)
{
    if (ui_age_ms(now, *since) == UI_AGE_MAX_MS) *since = (now - UI_AGE_MAX_MS) | 1;
}
