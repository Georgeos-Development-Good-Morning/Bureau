// Tests for the frame timing window and touch counters (main/perf.c). Run by build.sh.
#include <stdio.h>
#include <stdlib.h>

#include "perf.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

int main(void)
{
    perf_t p;
    perf_snapshot_t s;
    perf_init(&p);

    // Nothing yet: zeros, and no touch is -1, never 0.
    perf_snapshot(&p, 0, &s);
    CHECK(s.frames == 0 && s.fps == 0 && s.refr_us_avg == 0 && s.flush_us_avg == 0);
    CHECK(s.last_x == -1 && s.last_y == -1 && s.last_touch_age_s == -1 && s.touches == 0);
    CHECK(s.window_s == 1);  // just after boot: one second of window, so fps isn't diluted

    // Two frames in second 1: 10 ms and 30 ms, one flush each (2 ms, 6 ms).
    perf_note_flush(&p, 1100, 2000, 2000);
    perf_note_frame(&p, 1110, 10000);
    perf_note_flush(&p, 1500, 6000, 4000);
    perf_note_frame(&p, 1530, 30000);
    perf_snapshot(&p, 1900, &s);
    CHECK(s.window_s == 2 && s.frames == 2 && s.fps == 1.0f);
    CHECK(s.refr_us_avg == 20000 && s.refr_us_max == 30000);
    CHECK(s.flush_us_avg == 4000 && s.flush_us_max == 6000 && s.flushes == 2);
    CHECK(s.flush_kb == 5 && s.frames_total == 2);  // 6000 bytes

    // A full window later (second 11) the old second has aged out.
    perf_snapshot(&p, 11000, &s);
    CHECK(s.window_s == PERF_BUCKETS && s.frames == 0 && s.refr_us_max == 0);
    perf_note_frame(&p, 11100, 5000);
    perf_snapshot(&p, 11200, &s);
    CHECK(s.frames == 1 && s.refr_us_avg == 5000 && s.frames_total == 3);
    // Second 11 reuses second 1's bucket: the stale numbers must not leak in.
    CHECK(s.refr_us_max == 5000);

    // The window's edge: second 2 is the oldest of the last ten at second 11.
    perf_init(&p);
    perf_note_frame(&p, 1500, 1000);
    perf_snapshot(&p, 10900, &s);  // second 10: seconds 1..10 are in
    CHECK(s.frames == 1);
    perf_snapshot(&p, 11000, &s);  // second 11: second 1 is out
    CHECK(s.frames == 0);

    // Touch: counts presses, not reads; remembers the last point and when.
    perf_init(&p);
    perf_note_touch(&p, 2000, false, 0, 0);
    perf_note_touch(&p, 3000, true, 100, 200);
    perf_note_touch(&p, 3016, true, 110, 205);   // still the same press
    perf_note_touch(&p, 3032, false, 0, 0);      // lifted: the point is kept
    perf_note_touch(&p, 5000, true, 700, 40);
    perf_snapshot(&p, 8000, &s);
    CHECK(s.touches == 2 && s.last_x == 700 && s.last_y == 40 && s.last_touch_age_s == 3);
    // The last touch's age stops at 30 days; it doesn't start again when the clock comes round.
    uint32_t now = 5000;
    for (int d = 1; d <= 110; d++) perf_note_touch(&p, now += 86400u * 1000, false, 0, 0);
    perf_snapshot(&p, now, &s);
    CHECK(s.last_touch_age_s >= 30 * 86400 - 1);

    perf_clear_touch(&p);
    perf_snapshot(&p, 8000, &s);
    CHECK(s.touches == 2 && s.last_x == -1 && s.last_y == -1 && s.last_touch_age_s == -1);
    perf_note_touch(&p, 8100, true, 5, 10);
    perf_snapshot(&p, 8100, &s);
    CHECK(s.touches == 3 && s.last_x == 5 && s.last_y == 10);

    // The slowest LVGL pass is kept for good.
    perf_note_handler(&p, 4000);
    perf_note_handler(&p, 90000);
    perf_note_handler(&p, 100);
    perf_snapshot(&p, 8000, &s);
    CHECK(s.handler_us_max == 90000);

    printf("perf tests passed (%d checks)\n", checks);
    return 0;
}
