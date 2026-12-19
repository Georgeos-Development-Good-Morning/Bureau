#include "ui_pending.h"

void ui_pending_ask(ui_pending_t *p, int value, uint32_t now)
{
    p->shown = p->asked = value;
    p->pending = true;
    p->tick = now;
}

static void settle(ui_pending_t *p)
{
    p->pending = false;
    p->shown = p->reported;
}

bool ui_pending_report(ui_pending_t *p, int reported, int near, bool offered, int tolerance, uint32_t timeout_ms,
                       uint32_t now)
{
    p->reported = reported;
    int diff = reported - near;
    bool agreed = reported >= 0 && diff >= -tolerance && diff <= tolerance;
    if (p->pending && offered && !agreed && now - p->tick <= timeout_ms) return true;
    settle(p);
    return false;
}

bool ui_pending_refused(ui_pending_t *p, int value)
{
    if (!p->pending || p->asked != value) return false;
    settle(p);
    return true;
}

bool ui_pending_expired(ui_pending_t *p, uint32_t now, uint32_t timeout_ms)
{
    if (!p->pending || now - p->tick <= timeout_ms) return false;
    settle(p);
    return true;
}

void ui_pending_clear(ui_pending_t *p)
{
    p->pending = false;
    p->shown = p->reported = -1;
}
