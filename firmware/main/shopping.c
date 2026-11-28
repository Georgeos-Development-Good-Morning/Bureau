#include "shopping.h"

#include <stdlib.h>
#include <string.h>

static shop_item_t s_items[SHOP_MAX_ITEMS];
static int s_count;
static uint16_t s_next_id = 1;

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

// Length of the valid UTF-8 character at s (at most `left` bytes), or 0.
static size_t utf8_len(const unsigned char *s, size_t left)
{
    unsigned char c = s[0];
    if (c < 0x80) return 1;
    size_t k;
    unsigned char lo = 0x80, hi = 0xBF;  // allowed second byte: no overlongs, surrogates or > U+10FFFF
    if (c >= 0xC2 && c <= 0xDF) k = 2;
    else if (c >= 0xE0 && c <= 0xEF) k = 3, lo = c == 0xE0 ? 0xA0 : 0x80, hi = c == 0xED ? 0x9F : 0xBF;
    else if (c >= 0xF0 && c <= 0xF4) k = 4, lo = c == 0xF0 ? 0x90 : 0x80, hi = c == 0xF4 ? 0x8F : 0xBF;
    else return 0;
    if (left < k || s[1] < lo || s[1] > hi) return 0;
    for (size_t i = 2; i < k; i++) {
        if ((s[i] & 0xC0) != 0x80) return 0;
    }
    return k;
}

// Copies `text` into an item: control characters become spaces, bytes that
// aren't valid UTF-8 become '?', spaces at both ends are dropped, and a text
// that is too long is cut between characters (never in the middle of one).
static bool set_text(shop_item_t *item, const char *text, size_t len)
{
    const unsigned char *s = (const unsigned char *)text;
    while (len && *s <= ' ') s++, len--;
    size_t n = 0, i = 0;
    while (i < len) {
        size_t k = utf8_len(s + i, len - i);
        if (n + (k ? k : 1) > SHOP_TEXT_LEN - 1) break;
        if (k == 0) {
            item->text[n++] = '?';
            i++;
        } else if (k == 1) {
            unsigned char c = s[i++];
            item->text[n++] = c < ' ' || c == 0x7F ? ' ' : (char)c;
        } else {
            memcpy(item->text + n, s + i, k);
            n += k;
            i += k;
        }
    }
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

static bool append(const char *text, size_t len, bool done)
{
    if (s_count >= SHOP_MAX_ITEMS) return false;
    shop_item_t *item = &s_items[s_count];
    if (!set_text(item, text, len)) return false;
    item->done = done;
    item->id = next_free_id();  // before s_count++: the new slot isn't searched
    s_count++;
    return true;
}

void shopping_init(void)
{
    static char buf[SHOP_STORE_MAX];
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

bool shopping_command(char *cmd)
{
    if (!cmd) return false;
    char *arg = strchr(cmd, '\t');
    if (arg) *arg++ = 0;
    uint16_t id;
    if (strcmp(cmd, "add") == 0) return arg && shopping_add(arg);
    if (strcmp(cmd, "clear") == 0) return shopping_clear_done();
    if (strcmp(cmd, "toggle") == 0) return parse_id(arg, &id) && shopping_toggle(id);
    if (strcmp(cmd, "remove") == 0) return parse_id(arg, &id) && shopping_remove(id);
    return false;
}
