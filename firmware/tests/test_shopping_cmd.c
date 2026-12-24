// Tests for the shopping list (main/shopping.c): its items and their ids, text cleaning, and the
// web page's commands with what each is answered. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "shopping.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static char saved[SHOP_STORE_MAX + 64];
static size_t saved_len;
static int saves;
size_t shop_store_load(char *b, size_t cap) { size_t n = saved_len < cap ? saved_len : cap; memcpy(b, saved, n); return n; }
void shop_store_save(const char *b, size_t len) { CHECK(len <= SHOP_STORE_MAX); memcpy(saved, b, len); saved_len = len; saves++; }

static shop_result_t run(const char *s)
{
    char buf[256];
    snprintf(buf, sizeof(buf), "%s", s);
    return shopping_command(buf);
}
static bool cmd(const char *s) { return run(s) == SHOP_CHANGED; }

// The rest of the list's own calls, with no web page.
static void test_list(void)
{
    saved_len = 0;
    shopping_init(1);
    CHECK(shopping_count() == 0);
    CHECK(shopping_add("") == SHOP_EMPTY && shopping_add("   \t ") == SHOP_EMPTY && shopping_add(NULL) == SHOP_EMPTY);
    CHECK(shopping_add("  Milk \n") == SHOP_CHANGED && !strcmp(shopping_item(0)->text, "Milk"));
    CHECK(shopping_add("a\tb\x01" "c") == SHOP_CHANGED && !strcmp(shopping_item(1)->text, "a b c"));
    // One line: a newline would end the item in the saved list.
    CHECK(shopping_add("two\nlines") == SHOP_CHANGED && !strcmp(shopping_item(2)->text, "two lines"));
    CHECK(shopping_remove(shopping_item(2)->id));
    // 30 two-byte characters = 60 bytes: must be cut to 46 bytes (23 characters), not 47.
    char longtxt[128] = "";
    for (int i = 0; i < 30; i++) strcat(longtxt, "\xC3\xA9");
    CHECK(shopping_add(longtxt) == SHOP_CHANGED && strlen(shopping_item(2)->text) == 46);
    CHECK(shopping_toggle(shopping_item(1)->id) && shopping_item(1)->done);
    CHECK(!shopping_toggle(999) && !shopping_remove(999));
    // Reload from what was saved.
    shopping_init(1);
    CHECK(shopping_count() == 3 && shopping_item(1)->done && !shopping_item(0)->done);
    CHECK(!strcmp(shopping_item(0)->text, "Milk") && strlen(shopping_item(2)->text) == 46);
    CHECK(shopping_clear_done() && shopping_count() == 2 && !shopping_clear_done());
    CHECK(shopping_remove(shopping_item(0)->id) && shopping_count() == 1);
    while (shopping_add("x") == SHOP_CHANGED) {}
    CHECK(shopping_count() == SHOP_MAX_ITEMS);
    shopping_init(1);
    CHECK(shopping_count() == SHOP_MAX_ITEMS);
}

// A phone page left open over a restart still names the ids of before: with another start they
// name nothing, rather than whichever item took the number.
static void test_ids_after_a_restart(void)
{
    saved_len = 0;
    shopping_init(500);
    CHECK(cmd("add\tMilk") && cmd("add\tEggs") && cmd("add\tBread"));
    CHECK(shopping_item(0)->id == 500 && shopping_item(2)->id == 502);
    CHECK(cmd("remove\t500"));
    shopping_init(41234);
    CHECK(shopping_count() == 2 && shopping_item(0)->id == 41234 && shopping_item(1)->id == 41235);
    CHECK(run("remove\t501") == SHOP_SAME && run("toggle\t502") == SHOP_SAME && shopping_count() == 2);
    // Any start gives ids the commands can name: 1 to 65535, all different.
    static const uint16_t STARTS[] = {0, 1, 65534, 65535};
    for (int s = 0; s < 4; s++) {
        saved_len = 0;
        shopping_init(STARTS[s]);
        for (int i = 0; i < 5; i++) CHECK(cmd("add\tx"));
        for (int i = 0; i < 5; i++) {
            char c[32];
            snprintf(c, sizeof(c), "toggle\t%u", shopping_item(i)->id);
            CHECK(shopping_item(i)->id != 0 && cmd(c) && shopping_item(i)->done);
            for (int k = 0; k < i; k++) CHECK(shopping_item(k)->id != shopping_item(i)->id);
        }
    }
}

// What the phone is told: a refusal only when an item was not added.
static void test_refusals(void)
{
    saved_len = 0;
    shopping_init(1);
    const char *why = NULL;
    CHECK(run("add\t  ") == SHOP_EMPTY && run("add") == SHOP_EMPTY);
    CHECK(!strcmp(shopping_refusal(SHOP_EMPTY, &why), "400 Bad Request") && why);
    for (int i = 0; i < SHOP_MAX_ITEMS; i++) CHECK(run("add\tx") == SHOP_CHANGED);
    int before = saves;
    CHECK(run("add\tone more") == SHOP_FULL && saves == before && shopping_count() == SHOP_MAX_ITEMS);
    CHECK(!strcmp(shopping_refusal(SHOP_FULL, &why), "409 Conflict") && !strcmp(why, "the list is full (40 items)"));
    CHECK(run("toggle\t9999") == SHOP_SAME && run("clear") == SHOP_SAME && run("bogus") == SHOP_SAME);
    CHECK(!shopping_refusal(SHOP_SAME, &why) && !shopping_refusal(SHOP_CHANGED, &why));
}

// What every place calls "to buy": the items not ticked off.
static void test_left(void)
{
    saved_len = 0;
    shopping_init(1);
    CHECK(shopping_left() == 0);
    char c1[] = "add\tMilk", c2[] = "add\tEggs", c3[] = "add\tTea";
    shopping_command(c1);
    shopping_command(c2);
    shopping_command(c3);
    CHECK(shopping_left() == 3);
    shopping_toggle(shopping_item(1)->id);
    CHECK(shopping_left() == 2 && shopping_count() == 3);
    shopping_clear_done();
    CHECK(shopping_left() == 2 && shopping_count() == 2);
}

int main(void)
{
    shopping_init(1);
    CHECK(shopping_count() == 0);
    CHECK(cmd("add\tMilk") && shopping_count() == 1 && !strcmp(shopping_item(0)->text, "Milk"));
    uint16_t id = shopping_item(0)->id;
    char c[32];
    snprintf(c, sizeof(c), "toggle\t%u", id);
    CHECK(cmd(c) && shopping_item(0)->done);
    snprintf(c, sizeof(c), "toggle\t%u\n", id);
    CHECK(cmd(c) && !shopping_item(0)->done);   // trailing newline accepted
    // Bad ids: missing, zero, wraps past 65535, junk, negative, unknown.
    CHECK(!cmd("toggle") && !cmd("toggle\t") && !cmd("toggle\t0") && !cmd("toggle\t65537"));
    CHECK(!cmd("toggle\t1x") && !cmd("toggle\t-1") && !cmd("toggle\t 1") && !cmd("remove\t999"));
    CHECK(!cmd("") && !cmd("add") && !cmd("add\t   ") && !cmd("bogus\t1") && !cmd("ADD\tx"));
    CHECK(shopping_command(NULL) == SHOP_SAME);
    CHECK(!cmd("clear"));  // nothing ticked
    snprintf(c, sizeof(c), "toggle\t%u", id);
    CHECK(cmd(c) && cmd("clear") && shopping_count() == 0);

    // Invalid UTF-8 becomes '?'; a tab inside the text becomes a space.
    CHECK(cmd("add\ta\xff" "b\xc3" "c\td"));
    CHECK(!strcmp(shopping_item(0)->text, "a?b?c d"));
    // Overlong and surrogate encodings are not let through.
    CHECK(cmd("add\t\xc0\xaf\xed\xa0\x80"));
    CHECK(!strcmp(shopping_item(1)->text, "?????"));
    // A 4-byte character that would cross the limit is dropped whole.
    char t[128] = "add\t";
    for (int i = 0; i < 46; i++) strcat(t, "x");
    strcat(t, "\xF0\x9F\x8D\x8E");
    CHECK(cmd(t) && strlen(shopping_item(2)->text) == 46);
    snprintf(c, sizeof(c), "remove\t%u", shopping_item(2)->id);
    CHECK(cmd(c) && shopping_count() == 2);

    // A saved list with broken bytes reloads cleanly.
    static const char broken[] = "0ok\n1\xff\n0\n\n1  \n0last";
    memcpy(saved, broken, sizeof(broken) - 1);
    saved_len = sizeof(broken) - 1;
    shopping_init(1);
    CHECK(shopping_count() == 2 && !strcmp(shopping_item(0)->text, "ok") && !strcmp(shopping_item(1)->text, "?"));
    CHECK(shopping_item(1)->done);

    // Full list: the save buffer is never overrun (checked in shop_store_save).
    shopping_init(1);
    char big[256] = "add\t";
    for (int i = 0; i < 60; i++) strcat(big, "\xE2\x82\xAC");  // € x 60, cut to 15 (45 bytes)
    while (cmd(big)) {}
    CHECK(shopping_count() == SHOP_MAX_ITEMS && strlen(shopping_item(SHOP_MAX_ITEMS - 1)->text) == 45);
    test_list();
    test_ids_after_a_restart();
    test_refusals();
    test_left();
    printf("shopping command tests passed (%d checks, %d saves)\n", checks, saves);
    return 0;
}
