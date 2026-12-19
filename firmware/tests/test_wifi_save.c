// Tests for the saved Wi-Fi list as a Pending save (main/wifi_store.c, wifi_save_*): written at
// once, and a failed write tried again by itself with the list as it is by then. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "wifi_store.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static int s_writes, s_fail;
static wifi_list_t s_flash;
static bool write_list(const wifi_list_t *l)
{
    s_writes++;
    if (s_fail > 0) {
        s_fail--;
        return false;
    }
    s_flash = *l;
    return true;
}

int main(void)
{
    wifi_save_t s = WIFI_SAVE_INIT;
    wifi_list_t l;
    memset(&l, 0, sizeof(l));
    // Nothing edited: nothing written, nothing due.
    CHECK(wifi_save_due_ms(&s, 0) == -1 && wifi_save_flush(&s, &l, 0, write_list) && s_writes == 0);

    // A change, flushed at once (the join that connected): one write, nothing left.
    CHECK(wifi_list_put(&l, "Home", "password1"));
    wifi_save_edited(&s, 1000);
    CHECK(wifi_save_flush(&s, &l, 1000, write_list) && s_writes == 1 && s_flash.n == 1);
    CHECK(wifi_save_due_ms(&s, 1000) == -1);

    // A write that fails: still pending, due again after a wait; the retry writes the list as it is
    // by then, not as it was.
    CHECK(wifi_list_put(&l, "Office", "password2"));
    wifi_save_edited(&s, 5000);
    s_fail = 2;
    CHECK(!wifi_save_flush(&s, &l, 5000, write_list) && s_writes == 2 && s_flash.n == 1);
    int32_t due = wifi_save_due_ms(&s, 5000);
    CHECK(due > 0 && due <= 1000);
    CHECK(wifi_list_forget(&l, "Home"));  // another change meanwhile
    wifi_save_edited(&s, 5100);
    CHECK(wifi_save_due_ms(&s, 5100) <= due);
    CHECK(!wifi_save_flush(&s, &l, 6100, write_list) && s_writes == 3);  // fails again: waits longer
    int32_t due2 = wifi_save_due_ms(&s, 6100);
    CHECK(due2 > due);
    CHECK(wifi_save_flush(&s, &l, 6100 + (uint32_t)due2, write_list) && s_writes == 4);
    CHECK(s_flash.n == 1 && strcmp(s_flash.net[0].ssid, "Office") == 0 && wifi_save_due_ms(&s, 99999) == -1);

    // A wait is cut at the next write that is due, never lengthened, and never when none is pending.
    CHECK(wifi_save_wait_ms(&s, 0, UINT32_MAX) == UINT32_MAX && wifi_save_wait_ms(&s, 0, 5000) == 5000);
    wifi_save_edited(&s, 200000);
    CHECK(wifi_save_wait_ms(&s, 200000, UINT32_MAX) == 1000 && wifi_save_wait_ms(&s, 200000, 5000) == 1000);
    CHECK(wifi_save_wait_ms(&s, 200000, 400) == 400 && wifi_save_wait_ms(&s, 202000, 5000) == 0);
    CHECK(wifi_save_flush(&s, &l, 200000, write_list));

    // A flash that keeps refusing is tried once a minute at most, and never given up.
    s_fail = 1000;
    wifi_save_edited(&s, 100000);
    uint32_t t = 100000;
    for (int i = 0; i < 12; i++) {
        CHECK(!wifi_save_flush(&s, &l, t, write_list));
        int32_t d = wifi_save_due_ms(&s, t);
        CHECK(d >= 0 && d <= PENDING_SAVE_RETRY_MAX_MS);
        t += (uint32_t)d;
    }
    s_fail = 0;
    CHECK(wifi_save_flush(&s, &l, t, write_list) && wifi_save_due_ms(&s, t) == -1);
    printf("test_wifi_save: %d checks passed\n", checks);
    return 0;
}
