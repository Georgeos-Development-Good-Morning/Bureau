// Tests for the asked-and-not-yet-confirmed value (main/ui_pending.c). No LVGL. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>

#include "ui_pending.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

int main(void)
{
    ui_pending_t p = {.shown = -1, .reported = -1};
    // Asked: shown at once; the old word still arriving does not undo it.
    ui_pending_report(&p, 40, 40, true, 1, 3000, 0);
    CHECK(!p.pending && p.shown == 40 && p.reported == 40);
    ui_pending_ask(&p, 70, 1000);
    CHECK(p.pending && p.shown == 70 && p.asked == 70);
    CHECK(ui_pending_report(&p, 40, p.asked, true, 1, 3000, 1500) && p.shown == 70 && p.reported == 40 && p.pending);
    // Agreed within the tolerance: the word is shown.
    CHECK(!ui_pending_report(&p, 69, p.asked, true, 1, 3000, 1800) && !p.pending && p.shown == 69);
    CHECK(!ui_pending_report(&p, 68, p.asked, true, 1, 3000, 1900) && p.shown == 68);  // not pending: its word

    // Timed out: the word is shown (even one far from the ask).
    ui_pending_ask(&p, 10, 5000);
    CHECK(ui_pending_report(&p, 40, p.asked, true, 1, 3000, 8000) && p.pending);       // exactly on the limit: waits
    CHECK(!ui_pending_report(&p, 40, p.asked, true, 1, 3000, 8001) && p.shown == 40);
    // No longer offered: ends at once.
    ui_pending_ask(&p, 10, 9000);
    CHECK(!ui_pending_report(&p, 40, p.asked, false, 1, 3000, 9001) && !p.pending && p.shown == 40);
    // An unknown word keeps an ask waiting while the control is offered (volume), the clock runs.
    ui_pending_ask(&p, 10, 10000);
    CHECK(ui_pending_report(&p, -1, p.asked, true, 1, 3000, 10100) && p.pending && p.shown == 10);
    CHECK(!ui_pending_report(&p, -1, p.asked, true, 1, 3000, 13200) && p.shown == -1);

    // Expiry without a message at all.
    ui_pending_ask(&p, 55, 20000);
    CHECK(!ui_pending_expired(&p, 23000, 3000) && p.pending);
    CHECK(ui_pending_expired(&p, 23001, 3000) && !p.pending && p.shown == p.reported);
    CHECK(!ui_pending_expired(&p, 99999, 3000));  // nothing pending

    // A refusal ends the ask it answers, and only that one.
    p.reported = 40;
    ui_pending_ask(&p, 50, 30000);
    ui_pending_ask(&p, 60, 30100);  // a newer ask replaces it
    CHECK(!ui_pending_refused(&p, 50) && p.pending && p.shown == 60);  // the older one refused: the newer stays
    CHECK(ui_pending_refused(&p, 60) && !p.pending && p.shown == 40);
    CHECK(!ui_pending_refused(&p, 60));  // already over

    // A seek compares with where the player should be by now, not what was asked.
    ui_pending_ask(&p, 120, 40000);
    CHECK(ui_pending_report(&p, 11, 122, true, 3, 4000, 41000) && p.pending);
    CHECK(!ui_pending_report(&p, 124, 123, true, 3, 4000, 42000) && p.shown == 124);

    // Cleared: nothing asked, nothing shown.
    ui_pending_ask(&p, 1, 50000);
    ui_pending_clear(&p);
    CHECK(!p.pending && p.shown == -1 && p.reported == -1);
    // The clock wraps.
    ui_pending_ask(&p, 5, 0xFFFFFF00u);
    CHECK(ui_pending_report(&p, 0, p.asked, true, 0, 3000, 100) && p.pending);
    CHECK(!ui_pending_report(&p, 0, p.asked, true, 0, 3000, 5000) && !p.pending);
    printf("test_pending: %d checks passed\n", checks);
    return 0;
}
