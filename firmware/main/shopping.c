#include "shopping.h"

#include <string.h>

static shop_item_t s_items[SHOP_MAX_ITEMS];
static int s_count;
static uint16_t s_next_id = 1;

#define STORE_MAX (SHOP_MAX_ITEMS * (SHOP_TEXT_LEN + 1))

static void save(void)
{
    static char buf[STORE_MAX];
    size_t n = 0;
    for (int i = 0; i < s_count; i++) {
        buf[n++] = s_items[i].done ? '1' : '0';
        size_t len = strlen(s_items[i].text);
        memcpy(buf + n, s_items[i].text, len);
        n += len;
        buf[n++] = '\n';
    }
    shop_store_save(buf, n);
}

// Copies `text` into an item: control characters become spaces, spaces at both
// ends are dropped, and a text that is too long is cut between characters
// (never in the middle of a multi-byte UTF-8 character).
static bool set_text(shop_item_t *item, const char *text, size_t len)
{
    while (len && (unsigned char)*text <= ' ') text++, len--;
    size_t n = 0;
    for (size_t i = 0; i < len && n < SHOP_TEXT_LEN - 1; i++) {
        unsigned char c = (unsigned char)text[i];
        item->text[n++] = c < ' ' || c == 0x7F ? ' ' : (char)c;
    }
    if (n < len) {
        while (n && ((unsigned char)text[n] & 0xC0) == 0x80) n--;  // back up to a character start
    }
    while (n && item->text[n - 1] == ' ') n--;
    item->text[n] = 0;
    return n > 0;
}

static bool append(const char *text, size_t len, bool done)
{
    if (s_count >= SHOP_MAX_ITEMS) return false;
    shop_item_t *item = &s_items[s_count];
    if (!set_text(item, text, len)) return false;
    item->done = done;
    item->id = s_next_id++;
    if (s_next_id == 0) s_next_id = 1;
    s_count++;
    return true;
}

static int find(uint16_t id)
{
    for (int i = 0; i < s_count; i++) {
        if (s_items[i].id == id) return i;
    }
    return -1;
}

void shopping_init(void)
{
    static char buf[STORE_MAX];
    size_t len = shop_store_load(buf, sizeof(buf));
    s_count = 0;
    size_t start = 0;
    for (size_t i = 0; i < len; i++) {
        if (buf[i] != '\n') continue;
        if (i > start + 1) append(buf + start + 1, i - start - 1, buf[start] == '1');
        start = i + 1;
    }
}

int shopping_count(void)
{
    return s_count;
}

const shop_item_t *shopping_item(int index)
{
    return index >= 0 && index < s_count ? &s_items[index] : NULL;
}

bool shopping_add(const char *text)
{
    if (!text || !append(text, strlen(text), false)) return false;
    save();
    return true;
}

bool shopping_toggle(uint16_t id)
{
    int i = find(id);
    if (i < 0) return false;
    s_items[i].done = !s_items[i].done;
    save();
    return true;
}

bool shopping_remove(uint16_t id)
{
    int i = find(id);
    if (i < 0) return false;
    memmove(&s_items[i], &s_items[i + 1], (size_t)(s_count - i - 1) * sizeof(s_items[0]));
    s_count--;
    save();
    return true;
}

bool shopping_clear_done(void)
{
    int kept = 0;
    for (int i = 0; i < s_count; i++) {
        if (!s_items[i].done) s_items[kept++] = s_items[i];
    }
    if (kept == s_count) return false;
    s_count = kept;
    save();
    return true;
}
