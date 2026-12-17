// The screen state's rules (ui_screen.h). Pure: ui.c passes in the time and what it read.
#include "ui_screen.h"

#include "ui_age.h"

#define MIN_MS (60u * 1000u)

void ui_screen_init(ui_screen_t *s)
{
    *s = (ui_screen_t){.dnd_override = -1};
}

void ui_screen_start(ui_screen_t *s, uint32_t now) { s->offline_since = now; }

// ---- do not disturb -------------------------------------------------------------------------
bool ui_screen_dnd_compute(const ui_screen_t *s, int mode, bool night)
{
    if (s->focus_on) return true;  // a focus session is quiet whatever the setting
    switch (mode) {
    case UI_DND_ON: return true;
    case UI_DND_NIGHT: return s->dnd_override >= 0 ? s->dnd_override : night;
    default: return false;
    }
}

bool ui_screen_dnd_update(ui_screen_t *s, int mode, bool night)
{
    if (night != s->night_was) s->dnd_override = -1;  // the schedule takes over again
    s->night_was = night;
    bool on = ui_screen_dnd_compute(s, mode, night);
    if (on == s->dnd) return false;
    s->dnd = on;
    return true;
}

int ui_screen_dnd_toggle(ui_screen_t *s, int mode)
{
    if (mode == UI_DND_NIGHT) {
        // Keeps the schedule: just this night (or this day) the other way.
        s->dnd_override = !s->dnd;
        return UI_DND_NIGHT;
    }
    return s->dnd ? UI_DND_OFF : UI_DND_ON;
}

void ui_screen_dnd_mode_set(ui_screen_t *s) { s->dnd_override = -1; }

int64_t ui_screen_dnd_hold(const ui_screen_t *s, int64_t until)
{
    return s->dnd_override < 0 || until <= 0 ? 0 : until * 2 + s->dnd_override;
}

void ui_screen_dnd_restore(ui_screen_t *s, int64_t hold, int64_t now, bool night)
{
    int64_t until = hold / 2;
    // The night hours start or end within a day: a later end is no time this board saved.
    if (hold <= 0 || until <= now || until - now > 25 * 3600) return;
    s->dnd_override = (int8_t)(hold % 2);
    s->night_was = night;  // so the next update doesn't take this for the night starting
}

// ---- focus sessions -------------------------------------------------------------------------
void ui_screen_focus_start(ui_screen_t *s, uint32_t now, int minutes)
{
    if (minutes < 1) minutes = 1;
    if (minutes > UI_FOCUS_MAX_MIN) minutes = UI_FOCUS_MAX_MIN;
    s->focus_on = true;
    s->focus_end = now + (uint32_t)minutes * 60000u;
}

void ui_screen_focus_end(ui_screen_t *s) { s->focus_on = false; }

int ui_screen_focus_left_s(const ui_screen_t *s, uint32_t now)
{
    if (!s->focus_on) return -1;
    int32_t left = (int32_t)(s->focus_end - now);  // wraps safely
    return left > 0 ? (int)((left + 999) / 1000) : 0;
}

bool ui_screen_focus_due(const ui_screen_t *s, uint32_t now)
{
    return s->focus_on && ui_screen_focus_left_s(s, now) == 0;
}

bool ui_screen_focus_celebrates(bool standby_shown) { return !standby_shown; }

// ---- sleep and Standby ----------------------------------------------------------------------
// LVGL's idle time is an age in 32-bit milliseconds too: after 49.7 days without a touch it starts
// again at 0, which looks like a touch. The moment of the last touch (now - idle) tells them
// apart: the clock coming round leaves it where it was.
static uint32_t idle_held(ui_screen_t *s, uint32_t now, uint32_t idle_ms)
{
    uint32_t touched = now - idle_ms;
    // The caller reads its two clocks one after the other: a little off is the same touch.
    uint32_t off = touched - s->touched_at, slack = UI_SCREEN_TOUCH_SLACK_MS;
    if (off > slack && off < 0u - slack) {
        s->touched_at = touched;
        s->idle_long = false;
    }
    if (idle_ms >= UI_AGE_MAX_MS) s->idle_long = true;
    return s->idle_long ? UI_AGE_MAX_MS : idle_ms;
}

ui_screen_decision_t ui_screen_sleep(ui_screen_t *s, const ui_screen_in_t *in)
{
    if (in->online) s->offline_since = in->now;
    ui_age_hold(in->now, &s->offline_since);
    uint32_t idle = idle_held(s, in->now, in->idle_ms);
    uint32_t idle_off = in->idle_off_min * MIN_MS;  // 0: never
    ui_screen_decision_t d = {0};
    bool pc_dark = in->sleep_with_pc && in->pc_display_off;
    // Someone is back at the computer: as if the board was touched, but not in the hours it is off.
    d.wake = s->pc_dark && in->sleep_with_pc && !pc_dark && !(in->off_at_night && in->night);
    s->pc_dark = pc_dark;
    if (d.wake) idle = 0;
    bool sleep = pc_dark ||
                 (in->sleep_with_pc && ui_age_ms(in->now, s->offline_since) > (uint32_t)UI_SCREEN_SLEEP_AFTER_MS) ||
                 (in->off_at_night && in->night) ||
                 // Performance mode is watched without touching it: it keeps the screen on.
                 (idle_off && !in->held && idle > idle_off);
    if (idle < (uint32_t)UI_SCREEN_WAKE_HOLD_MS) sleep = false;  // someone just touched it (or ui_wake_screen)
    bool updating = in->updating;
    if (updating) sleep = false;  // show update progress
    if (in->asking) {             // someone must see the "Allow?" question
        sleep = false;
        updating = true;          // and Standby must not cover it
    }
    // Standby after a while without a touch, unless the screen is about to go dark anyway
    // (sleep wins) or something full-screen is up.
    d.open_standby = in->standby_on && !sleep && !s->asleep && !updating && !in->held && !in->standby_shown &&
                     idle > in->standby_min * MIN_MS;
    d.changed = sleep != s->asleep;
    d.asleep = sleep;
    s->asleep = sleep;
    return d;
}

// ---- backlight and alerts ---------------------------------------------------------------------
int ui_screen_backlight(const ui_screen_t *s, int preview, bool night, int day_pct, int night_pct)
{
    if (s->asleep) return 0;
    if (preview >= 0) return preview;
    return night ? night_pct : day_pct;
}

bool ui_screen_alert_wakes(const ui_screen_t *s, bool off_at_night, bool night)
{
    return !(s->dnd || (off_at_night && night));
}
