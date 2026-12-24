#include "shopping.h"

#include <stdlib.h>
#include <string.h>

#include "hub_proto.h"  // hub_utf8_line()

static shop_item_t s_items[SHOP_MAX_ITEMS];
static int s_count;
static uint16_t s_next_id;

static void save(void)
{
    static char buf[SHOP_STORE_MAX];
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

// Copies `text` into an item as one line of valid UTF-8, without spaces at either end. A text
// that is too long is cut between characters. False: nothing left.
static bool set_text(shop_item_t *item, const char *text)
{
    while (*text > 0 && *text <= ' ') text++;  // > 0: a char may be signed
    size_t n = hub_utf8_line(item->text, sizeof(item->text), text);
    while (n && item->text[n - 1] == ' ') n--;
    item->text[n] = 0;
    return n > 0;
}

static int find(uint16_t id)
{
    for (int i = 0; i < s_count; i++) {
        if (s_items[i].id == id) return i;
    }
    return -1;
}

// The next id no item has (0 is never used). After 65,535 adds the counter wraps, and an
// old item may still hold the number it comes back to: a tap must never reach two items.
static uint16_t next_free_id(void)
{
    for (;;) {
        uint16_t id = s_next_id++;
        if (s_next_id == 0) s_next_id = 1;
        if (id != 0 && find(id) < 0) return id;
    }
}

static shop_result_t append(const char *text, bool done)
{
    if (s_count >= SHOP_MAX_ITEMS) return SHOP_FULL;
    shop_item_t *item = &s_items[s_count];
    if (!set_text(item, text)) return SHOP_EMPTY;
    item->done = done;
    item->id = next_free_id();  // before s_count++: the new slot isn't searched
    s_count++;
    return SHOP_CHANGED;
}

void shopping_init(uint16_t first_id)
{
    static char buf[SHOP_STORE_MAX];
    s_next_id = first_id ? first_id : 1;
    size_t len = shop_store_load(buf, sizeof(buf));
    s_count = 0;
    size_t start = 0;
    for (size_t i = 0; i < len; i++) {
        if (buf[i] != '\n') continue;
        buf[i] = 0;
        if (i > start) append(buf + start + 1, buf[start] == '1');
        start = i + 1;
    }
}

int shopping_count(void)
{
    return s_count;
}

int shopping_left(void)
{
    int left = 0;
    for (int i = 0; i < s_count; i++) left += !s_items[i].done;
    return left;
}

const shop_item_t *shopping_item(int index)
{
    return index >= 0 && index < s_count ? &s_items[index] : NULL;
}

shop_result_t shopping_add(const char *text)
{
    shop_result_t r = text ? append(text, false) : SHOP_EMPTY;
    if (r == SHOP_CHANGED) save();
    return r;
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

// An item id: 1 to 65535 in decimal, optionally followed by spaces or a newline.
static bool parse_id(const char *s, uint16_t *id)
{
    if (!s || *s < '0' || *s > '9') return false;
    char *end;
    unsigned long v = strtoul(s, &end, 10);
    while (*end == ' ' || *end == '\r' || *end == '\n') end++;
    if (*end || v == 0 || v > 0xFFFF) return false;
    *id = (uint16_t)v;
    return true;
}

static shop_result_t changed(bool yes) { return yes ? SHOP_CHANGED : SHOP_SAME; }

shop_result_t shopping_command(char *cmd)
{
    if (!cmd) return SHOP_SAME;
    char *arg = strchr(cmd, '\t');
    if (arg) *arg++ = 0;
    uint16_t id;
    if (strcmp(cmd, "add") == 0) return shopping_add(arg);
    if (strcmp(cmd, "clear") == 0) return changed(shopping_clear_done());
    if (strcmp(cmd, "toggle") == 0) return changed(parse_id(arg, &id) && shopping_toggle(id));
    if (strcmp(cmd, "remove") == 0) return changed(parse_id(arg, &id) && shopping_remove(id));
    return SHOP_SAME;
}

#define STR2(x) #x
#define STR(x) STR2(x)
const char *shopping_refusal(shop_result_t r, const char **why)
{
    switch (r) {
    case SHOP_FULL: *why = "the list is full (" STR(SHOP_MAX_ITEMS) " items)"; return "409 Conflict";
    case SHOP_EMPTY: *why = "nothing to add"; return "400 Bad Request";
    case SHOP_SAME:  // an item someone else removed meanwhile: the list says so
    case SHOP_CHANGED: break;
    }
    return NULL;
}
