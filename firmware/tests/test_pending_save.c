// When an edit is due in flash (main/pending_save.c): a run of edits, a failed write, an edit made
// during a write, the clock wrapping. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>

#include "pending_save.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static void test_delay(uint32_t t)
{
    // From the first edit: a long run of them is still written every `delay`.
    pending_save_t p = PENDING_SAVE_INIT(3000, false);
    CHECK(pending_save_due_ms(&p, t) == -1 && !pending_save_begin(&p));
    pending_save_edited(&p, t);
    pending_save_edited(&p, t + 2000);
    CHECK(pending_save_due_ms(&p, t + 2000) == 1000 && pending_save_due_ms(&p, t + 3000) == 0);
    CHECK(pending_save_due_ms(&p, t + 9000) == 0);
    CHECK(pending_save_begin(&p));
    pending_save_done(&p, t + 3010, true);
    CHECK(pending_save_due_ms(&p, t + 3010) == -1 && !pending_save_begin(&p));
    // From the last: the wait starts again with each.
    pending_save_t q = PENDING_SAVE_INIT(2000, true);
    pending_save_edited(&q, t);
    pending_save_edited(&q, t + 1500);
    CHECK(pending_save_due_ms(&q, t + 2000) == 1500);
    // A flush writes before it is due.
    CHECK(pending_save_begin(&q));
    pending_save_done(&q, t + 2000, true);
    CHECK(pending_save_due_ms(&q, t + 2000) == -1);
}

static void test_failed(uint32_t t)
{
    pending_save_t p = PENDING_SAVE_INIT(3000, false);
    pending_save_edited(&p, t);
    // Tried again by itself, less and less often, for as long as it takes.
    static const int32_t WAIT[] = {3000, 6000, 12000, 24000, 48000, 60000, 60000};
    for (int i = 0; i < 300; i++) {
        CHECK(pending_save_begin(&p));
        pending_save_done(&p, t, false);
        int32_t want = i < 7 ? WAIT[i] : 60000;
        CHECK(pending_save_due_ms(&p, t) == want);
        t += (uint32_t)want;
    }
    // A new edit doesn't wait for that minute.
    pending_save_begin(&p);
    pending_save_done(&p, t, false);
    pending_save_edited(&p, t + 10);
    CHECK(pending_save_due_ms(&p, t + 10) == 3000);
    // Nor do edits on and on put a due retry off.
    pending_save_edited(&p, t + 2000);
    CHECK(pending_save_due_ms(&p, t + 2000) == 1010);
    // Once one works, the next failure starts from the beginning.
    CHECK(pending_save_begin(&p));
    pending_save_done(&p, t, true);
    CHECK(pending_save_due_ms(&p, t) == -1);
    pending_save_edited(&p, t);
    pending_save_begin(&p);
    pending_save_done(&p, t, false);
    CHECK(pending_save_due_ms(&p, t) == 3000);
}

static void test_edit_while_writing(uint32_t t)
{
    for (int ok = 0; ok < 2; ok++) {
        pending_save_t p = PENDING_SAVE_INIT(3000, false);
        pending_save_edited(&p, t);
        CHECK(pending_save_begin(&p));
        pending_save_edited(&p, t + 3100);  // not in what is being written
        pending_save_done(&p, t + 3200, ok);
        CHECK(pending_save_due_ms(&p, t + 3200) == 2900);
        CHECK(pending_save_begin(&p));
    }
}

int main(void)
{
    static const uint32_t T[] = {0, 1000, 0xFFFFFF00u};  // the last: the clock wraps on the way
    for (int i = 0; i < 3; i++) {
        test_delay(T[i]);
        test_failed(T[i]);
        test_edit_while_writing(T[i]);
    }
    printf("test_pending_save: %d checks passed\n", checks);
    return 0;
}
