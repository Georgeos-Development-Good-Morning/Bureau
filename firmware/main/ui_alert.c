// What a fresh waiting agent does. See ui_alert.h.
#include "ui_alert.h"

ui_alert_t ui_alert_decide(const ui_alert_in_t *in)
{
    ui_alert_t a = {0};
    if (!in->fresh || !in->built || !in->page) return a;
    a.chime = true;
    if (!in->alerts) return a;
    a.wake = true;
    if (in->standby || in->on_page || in->dnd) return a;
    a.popup = in->full_screen ? UI_POPUP_FULL : UI_POPUP_TOAST;
    return a;
}

bool ui_alert_full_may_stay(bool online, bool page, bool dnd)
{
    return online && page && !dnd;
}
