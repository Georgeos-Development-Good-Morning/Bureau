// The saver (main/saver.c): the one driver of every Pending save, over a clock and a task held by
// the test (stub_rtos/rtos_test.h). A run of edits is one write, a failed write is tried again by
// itself, a flush writes now, and the flush before a restart names what refused. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

#include "rtos_test.h"
#include "saver.h"

// One thing kept: how often it was written, the time of the last write, whether the flash refuses.
typedef struct {
    int writes, fails;  // fails: how many writes from now are refused
    int64_t at;
    int edit_id;        // >= 0: the write itself is edited meanwhile (once)
} thing_t;

static bool write(void *ctx)
{
    thing_t *t = ctx;
    t->writes++;
    t->at = s_ms;
    if (t->edit_id >= 0) {
        int id = t->edit_id;
        t->edit_id = -1;
        saver_edited(id);  // an edit during the write: no lock of the saver's is held
    }
    if (t->fails > 0) {
        t->fails--;
        return false;
    }
    return true;
}

static thing_t a = {.edit_id = -1}, b = {.edit_id = -1}, c = {.edit_id = -1}, d = {.edit_id = -1};
static int A, B, C, D;

// No memory for the task at start-up: an edit says nothing will write it, so its owner flushes it
// (or it waits for the flush before a restart); a while later the task is asked for again.
static void test_without_a_task(void)
{
    CHECK(!saver_edited(0) && !saver_flush(0) && saver_flush_all() == NULL);  // none added yet
    s_no_task = true;
    A = saver_add("A", 3000, false, true, write, &a);
    CHECK(A == 0 && s_fn == NULL);
    CHECK(!saver_edited(A));
    run(10000);
    CHECK(a.writes == 0);  // nothing writes it by itself
    CHECK(saver_flush(A) && a.writes == 1);
    CHECK(!saver_edited(A));  // within 5 s of the last try: not asked for again
    CHECK(saver_flush(A) && a.writes == 2);
    run(5000);
    s_no_task = false;
    CHECK(saver_edited(A));  // more than 5 s since the last try: the task now
    CHECK(s_fn != NULL);
    run(10000);
    CHECK(a.writes == 3);
}

// A run of edits is one write: counted from the first edit, or (from_last) from the last.
static void test_coalesced(void)
{
    B = saver_add("B", 2000, true, true, write, &b);
    C = saver_add("C", 1000, false, false, write, &c);
    D = saver_add("D", 2000, false, true, write, &d);
    CHECK(B == 1 && C == 2 && D == 3);
    CHECK(saver_add("E", 1000, false, true, write, &a) == -1);  // SAVER_MAX

    int64_t t0 = s_ms;
    saver_edited(A);
    run(1000);
    saver_edited(A);
    run(1500);
    saver_edited(A);
    run(499);
    CHECK(a.writes == 3);
    run(2);
    CHECK(a.writes == 4 && a.at == t0 + 3000 + 1);  // 3 s after the first (+ 1: the task's tick)
    run(600000);
    CHECK(a.writes == 4);

    t0 = s_ms;
    saver_edited(B);
    run(1500);
    saver_edited(B);  // the wait starts again
    run(1500);
    CHECK(b.writes == 0);
    run(600);
    CHECK(b.writes == 1 && b.at == t0 + 3500 + 1);
    run(600000);
    CHECK(b.writes == 1 && a.writes == 4 && c.writes == 0 && d.writes == 0);
}

// A failed write is tried again by itself, less and less often (from its delay, at most a minute
// apart), with no new edit; then nothing more.
static void test_retry(void)
{
    int64_t t0 = s_ms;
    c.fails = 7;
    saver_edited(C);
    run(1001);
    CHECK(c.writes == 1 && c.at == t0 + 1000 + 1);
    static const int WAITS[] = {1000, 2000, 4000, 8000, 16000, 32000, 60000};
    for (int i = 0; i < 7; i++) {
        int64_t before = c.at;
        run(WAITS[i] - 1);
        CHECK(c.writes == 1 + i);
        run(2);
        CHECK(c.writes == 2 + i && c.at == before + WAITS[i] + 1);
    }
    run(600000);
    CHECK(c.writes == 8 && c.fails == 0);
}

// A flush writes now, due or not; with nothing pending it writes nothing. A failed flush is still
// pending and tried again by the task.
static void test_flush(void)
{
    CHECK(saver_flush(D) && d.writes == 0);
    saver_edited(D);
    CHECK(saver_flush(D) && d.writes == 1);
    run(10000);
    CHECK(d.writes == 1);
    saver_edited(D);
    d.fails = 1;
    CHECK(!saver_flush(D) && d.writes == 2);
    run(10000);
    CHECK(d.writes == 3);
    CHECK(!saver_flush(-1) && !saver_flush(SAVER_MAX));  // no such one: not written, so not true
    CHECK(!saver_edited(-1) && !saver_edited(SAVER_MAX));
}

// An edit during a write is still to come, whether the write worked or not.
static void test_edit_during_a_write(void)
{
    d.edit_id = D;
    saver_edited(D);
    CHECK(saver_flush(D) && d.writes == 4);
    run(10000);
    CHECK(d.writes == 5);
    d.edit_id = D;
    d.fails = 1;
    saver_edited(D);
    CHECK(!saver_flush(D) && d.writes == 6);
    run(10000);
    CHECK(d.writes == 7);
    run(600000);
    CHECK(d.writes == 7);
}

// Before a restart: every pending one is written once, the last added first; the first of those
// that refuses a restart and failed is named (the settings, added last, before the shopping list),
// one that only logs is not.
static void test_flush_all(void)
{
    CHECK(saver_flush_all() == NULL);  // nothing pending: nothing written
    CHECK(a.writes == 4 && b.writes == 1 && c.writes == 8 && d.writes == 7);
    saver_edited(A);
    saver_edited(B);
    saver_edited(C);
    saver_edited(D);
    a.fails = b.fails = c.fails = d.fails = 1;
    const char *what = saver_flush_all();
    CHECK(what && strcmp(what, "D") == 0);
    CHECK(a.writes == 5 && b.writes == 2 && c.writes == 9 && d.writes == 8);
    b.fails = c.fails = 1;
    what = saver_flush_all();
    CHECK(what && strcmp(what, "B") == 0);  // A and D worked this time; C only logs
    c.fails = 1;
    CHECK(saver_flush_all() == NULL && c.writes == 11);  // C failed again: not named
    CHECK(saver_flush_all() == NULL && c.writes == 12);
    CHECK(saver_flush_all() == NULL && c.writes == 12);
}

int main(void)
{
    test_without_a_task();
    test_coalesced();
    test_retry();
    test_flush();
    test_edit_during_a_write();
    test_flush_all();
    printf("test_saver: %d checks passed\n", checks);
    return 0;
}
