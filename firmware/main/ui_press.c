// When a press on a button that appeared by itself counts. See ui_press.h.
#include "ui_press.h"

void ui_press_arm(ui_press_t *p, uint32_t now)
{
    p->armed_at = now;
    ui_press_cancel(p);
}

bool ui_press_counts(const ui_press_t *p, uint32_t now, uint32_t grace_ms, bool screen_asleep)
{
    return !screen_asleep && (uint32_t)(now - p->armed_at) >= grace_ms;
}

void ui_press_down(ui_press_t *p, uint32_t now, uint32_t grace_ms, bool screen_asleep)
{
    p->press_valid = ui_press_counts(p, now, grace_ms, screen_asleep);
    p->release_valid = false;
}

void ui_press_up(ui_press_t *p)
{
    p->release_valid = p->press_valid;
    p->press_valid = false;
}

void ui_press_cancel(ui_press_t *p)
{
    p->press_valid = false;
    p->release_valid = false;
}

bool ui_press_click(ui_press_t *p, bool screen_asleep)
{
    bool ok = p->release_valid && !screen_asleep;
    ui_press_cancel(p);
    return ok;
}
