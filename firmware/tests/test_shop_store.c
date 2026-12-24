// The shopping list in flash (main/shop_store.c), written by the saver (main/saver.c) over a flash,
// a clock and a task held here: what flash holds is not written again, nor taken for granted
// after a failed commit, an edit during a write is the list written next, and the flush before a
// restart. When writes are due and retried is the saver's (test_saver.c). Run by build.sh.
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "nvs.h"
#include "shopping.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- the flash ----------------------------------------------------------------------------------
static char s_flash[SHOP_STORE_MAX];
static size_t s_flash_len;
static int s_writes;
static enum { FLASH_OK, FLASH_CLOSED, FLASH_COMMIT_FAILS } s_mode;
static void (*s_during_write)(void);

esp_err_t nvs_open(const char *ns, int mode, nvs_handle_t *h)
{
    *h = 1;
    return s_mode == FLASH_CLOSED && mode == NVS_READWRITE ? ESP_FAIL : ESP_OK;
}
esp_err_t nvs_get_blob(nvs_handle_t h, const char *key, void *out, size_t *len)
{
    if (!s_flash_len || s_flash_len > *len) return ESP_FAIL;
    memcpy(out, s_flash, s_flash_len);
    *len = s_flash_len;
    return ESP_OK;
}
esp_err_t nvs_set_blob(nvs_handle_t h, const char *key, const void *data, size_t len)
{
    s_writes++;
    if (s_during_write) {
        void (*f)(void) = s_during_write;
        s_during_write = NULL;
        f();
    }
    memcpy(s_flash, data, len);  // written, whatever the commit says next
    s_flash_len = len;
    return ESP_OK;
}
esp_err_t nvs_commit(nvs_handle_t h) { return s_mode == FLASH_COMMIT_FAILS ? ESP_FAIL : ESP_OK; }
void nvs_close(nvs_handle_t h) { (void)h; }

static bool flash_is(const char *s) { return s_flash_len == strlen(s) && memcmp(s_flash, s, s_flash_len) == 0; }

// ---- the locks, the clock and the task ------------------------------------------------------------
#include "rtos_test.h"

static void save(const char *s) { shop_store_save(s, strlen(s)); }

// ---- tests ---------------------------------------------------------------------------------------
// What flash holds is not written again: ticked and unticked again is no write.
static void test_unchanged(void)
{
    s_writes = 0;
    save("0Item 4\n");
    run(10000);
    CHECK(s_writes == 1 && flash_is("0Item 4\n"));
    save("1Item 4\n");
    save("0Item 4\n");
    run(10000);
    CHECK(s_writes == 1);
}

static void test_flush(void)
{
    s_writes = 0;
    save("0Bread\n");
    CHECK(shop_store_flush() && s_writes == 1 && flash_is("0Bread\n"));
    run(10000);
    CHECK(s_writes == 1);
    save("0Bread\n0Rice\n");
    s_mode = FLASH_CLOSED;
    CHECK(!shop_store_flush());
    s_mode = FLASH_OK;
    CHECK(shop_store_flush() && flash_is("0Bread\n0Rice\n"));
}


// After a commit that failed, flash may hold either list: going back to the old one is a write.
static void test_failed_commit_is_not_trusted(void)
{
    save("0Old\n");
    run(120000);
    CHECK(flash_is("0Old\n"));
    s_mode = FLASH_COMMIT_FAILS;
    save("0New\n");
    CHECK(!shop_store_flush() && flash_is("0New\n"));
    s_mode = FLASH_OK;
    save("0Old\n");
    CHECK(shop_store_flush() && flash_is("0Old\n"));
}

static void edit_now(void) { save("0Newer\n"); }
static void test_edit_during_a_write(void)
{
    save("0First\n");
    s_during_write = edit_now;
    run(120000);
    CHECK(flash_is("0Newer\n"));
    // The same, with the write it came during failing: the newer list is the one tried again.
    save("0First\n");
    s_during_write = edit_now;
    s_mode = FLASH_COMMIT_FAILS;
    CHECK(!shop_store_flush());
    s_mode = FLASH_OK;
    run(120000);
    CHECK(flash_is("0Newer\n"));
}

int main(void)
{
    char buf[SHOP_STORE_MAX];
    CHECK(shop_store_load(buf, sizeof(buf)) == 0);
    test_unchanged();
    test_flush();
    test_failed_commit_is_not_trusted();
    test_edit_during_a_write();
    CHECK(shop_store_load(buf, sizeof(buf)) == 7 && memcmp(buf, "0Newer\n", 7) == 0);
    printf("test_shop_store: %d checks passed\n", checks);
    return 0;
}
