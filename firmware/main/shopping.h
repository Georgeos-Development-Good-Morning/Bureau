// The shopping list: a short list of items that can be ticked off. It lives on
// the board (saved in flash), is shown on the Shopping tab, and is edited from
// a phone through the page in web/shopping.html.
//
// Not thread-safe: every call must be made with display_lock() held, like the
// ui_* functions.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define SHOP_MAX_ITEMS 40
#define SHOP_TEXT_LEN  48  // bytes, including the final 0
#define SHOP_STORE_MAX (SHOP_MAX_ITEMS * (SHOP_TEXT_LEN + 1))  // largest saved list, in bytes

typedef struct {
    uint16_t id;  // stays the same for the item's life, unlike its position
    bool done;
    char text[SHOP_TEXT_LEN];
} shop_item_t;

void shopping_init(void);  // loads the saved list
int shopping_count(void);
const shop_item_t *shopping_item(int index);

// Each returns true if the list changed (and was saved).
bool shopping_add(const char *text);  // false if empty or the list is full
bool shopping_toggle(uint16_t id);
bool shopping_remove(uint16_t id);
bool shopping_clear_done(void);
// One command from the web page, modified in place: "add\ttext", "toggle\tid",
// "remove\tid" or "clear" (see shopping_web.c). Anything else changes nothing.
bool shopping_command(char *cmd);

// Storage, provided by the platform (flash on the board, memory in the simulator).
// The list is saved as text, one item per line: '1' or '0' (ticked or not), then the item.
size_t shop_store_load(char *buf, size_t cap);  // returns the number of bytes read
void shop_store_save(const char *buf, size_t len);  // may wait a moment to coalesce edits
// Writes a save still waiting, now. Every restart the firmware makes itself calls it first (with
// ui_settings_flush()). Returns false if it could not be written.
bool shop_store_flush(void);
