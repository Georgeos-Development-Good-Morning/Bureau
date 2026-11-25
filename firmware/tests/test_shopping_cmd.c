// Tests for the shopping list's command parsing and text cleaning
// (main/shopping.c). Run by build.sh.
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

static bool cmd(const char *s)
{
    char buf[256];
    snprintf(buf, sizeof(buf), "%s", s);
    return shopping_command(buf);
}

int main(void)
{
    shopping_init();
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
    CHECK(!shopping_command(NULL));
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
    shopping_init();
    CHECK(shopping_count() == 2 && !strcmp(shopping_item(0)->text, "ok") && !strcmp(shopping_item(1)->text, "?"));
    CHECK(shopping_item(1)->done);

    // Full list: the save buffer is never overrun (checked in shop_store_save).
    shopping_init();
    char big[256] = "add\t";
    for (int i = 0; i < 60; i++) strcat(big, "\xE2\x82\xAC");  // € x 60, cut to 15 (45 bytes)
    while (cmd(big)) {}
    CHECK(shopping_count() == SHOP_MAX_ITEMS && strlen(shopping_item(SHOP_MAX_ITEMS - 1)->text) == 45);
    printf("shopping command tests passed (%d checks, %d saves)\n", checks, saves);
    return 0;
}
