// When a press on a button that came up by itself counts (main/ui_press.c).
#include <stdio.h>
#include <stdlib.h>

#include "ui_press.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

#define GRACE 600

// A tap: down at `t`, up, click.
static bool tap(ui_press_t *p, uint32_t t, bool asleep)
{
    ui_press_down(p, t, GRACE, asleep);
    ui_press_up(p);
    return ui_press_click(p, asleep);
}

int main(void)
{
    ui_press_t p = {0};
    ui_press_arm(&p, 1000);
    CHECK(!tap(&p, 1000, false));              // the touch that raised it
    CHECK(!tap(&p, 1000 + GRACE - 1, false));
    CHECK(tap(&p, 1000 + GRACE, false));       // from the grace on
    CHECK(!ui_press_click(&p, false));         // once

    // Held across the end of the grace: the press began too early.
    ui_press_down(&p, 1000 + GRACE - 1, GRACE, false);
    CHECK(!ui_press_counts(&p, 0, GRACE, true));
    ui_press_up(&p);
    CHECK(!ui_press_click(&p, false));

    // Never while the screen is dark: not a press, not a click.
    CHECK(!tap(&p, 5000, true));
    ui_press_down(&p, 5000, GRACE, false);
    ui_press_up(&p);
    CHECK(!ui_press_click(&p, true));          // it went dark between the release and the click

    // Sliding off, losing the finger or scrolling cancels it.
    ui_press_down(&p, 5000, GRACE, false);
    ui_press_cancel(&p);
    ui_press_up(&p);
    CHECK(!ui_press_click(&p, false));

    // The screen woke or the subject changed: the grace starts over, and a press under way is dropped.
    ui_press_down(&p, 7000, GRACE, false);
    ui_press_arm(&p, 7100);
    ui_press_up(&p);
    CHECK(!ui_press_click(&p, false));
    CHECK(!tap(&p, 7100 + GRACE - 1, false) && tap(&p, 7100 + GRACE, false));

    // The clock coming round.
    ui_press_arm(&p, 0xFFFFFFFFu - 100);
    CHECK(!tap(&p, 100, false));               // 201 ms later
    CHECK(tap(&p, 600, false));                // 701 ms later

    printf("test_press: %d checks passed\n", checks);
    return 0;
}
