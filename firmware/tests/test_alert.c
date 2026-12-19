// What a fresh waiting agent does (main/ui_alert.c).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_alert.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static ui_alert_in_t base(void)
{
    return (ui_alert_in_t){.fresh = true, .built = true, .page = true, .alerts = true, .full_screen = false};
}

int main(void)
{
    // The usual case: chime, light the screen, a toast.
    ui_alert_in_t in = base();
    ui_alert_t a = ui_alert_decide(&in);
    CHECK(a.chime && a.wake && a.popup == UI_POPUP_TOAST);
    // The full-screen setting makes the pop-up the full screen.
    in.full_screen = true;
    CHECK(ui_alert_decide(&in).popup == UI_POPUP_FULL);

    // Nothing at all unless a session began waiting now, the pages exist and the page is offered.
    in = base();
    in.fresh = false;
    a = ui_alert_decide(&in);
    CHECK(!a.chime && !a.wake && a.popup == UI_POPUP_NONE);
    in = base();
    in.built = false;
    a = ui_alert_decide(&in);
    CHECK(!a.chime && !a.wake && a.popup == UI_POPUP_NONE);
    in = base();
    in.page = false;
    a = ui_alert_decide(&in);
    CHECK(!a.chime && !a.wake && a.popup == UI_POPUP_NONE);

    // "Alerts" off: only the chime.
    in = base();
    in.alerts = false;
    in.full_screen = true;
    a = ui_alert_decide(&in);
    CHECK(a.chime && !a.wake && a.popup == UI_POPUP_NONE);

    // Standby and the Agents page say it themselves; do not disturb allows no pop-up, whatever the
    // settings. The chime and the wake-up stay (a sound is quiet under do not disturb by itself).
    for (int k = 0; k < 3; k++) {
        in = base();
        in.full_screen = true;
        if (k == 0) in.standby = true;
        if (k == 1) in.on_page = true;
        if (k == 2) in.dnd = true;
        a = ui_alert_decide(&in);
        CHECK(a.chime && a.wake && a.popup == UI_POPUP_NONE);
        in.full_screen = false;
        CHECK(ui_alert_decide(&in).popup == UI_POPUP_NONE);
    }

    // The full screen may stay while the computer is there, the page exists and it is not "do not disturb".
    CHECK(ui_alert_full_may_stay(true, true, false));
    CHECK(!ui_alert_full_may_stay(false, true, false));
    CHECK(!ui_alert_full_may_stay(true, false, false));
    CHECK(!ui_alert_full_may_stay(true, true, true));

    printf("test_alert: %d checks passed\n", checks);
    return 0;
}
