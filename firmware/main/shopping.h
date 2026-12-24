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

// Loads the saved list. Its items get new ids, counting from `first_id`: a random one at each
// start, so that a phone page left open from before a restart can't name another item.
void shopping_init(uint16_t first_id);
int shopping_count(void);
const shop_item_t *shopping_item(int index);
// The items not ticked off: what Home, "All apps", Standby and the Shopping page call "to buy".
int shopping_left(void);

// What a command did.
typedef enum {
    SHOP_SAME,     // nothing: no such item (any more), nothing ticked to clear, not a command
    SHOP_CHANGED,  // the list changed, and is being saved
    SHOP_FULL,     // not added: SHOP_MAX_ITEMS already
    SHOP_EMPTY,    // not added: no text
} shop_result_t;
shop_result_t shopping_add(const char *text);
// Each returns true if the list changed (and was saved).
bool shopping_toggle(uint16_t id);
bool shopping_remove(uint16_t id);
bool shopping_clear_done(void);
// One command from the web page, modified in place: "add\ttext", "toggle\tid",
// "remove\tid" or "clear" (see shopping_web.c). Anything else changes nothing.
shop_result_t shopping_command(char *cmd);
// The HTTP status to refuse a command with, and a sentence; NULL when it is answered with the list.
const char *shopping_refusal(shop_result_t r, const char **why);

// Storage, provided by the platform (flash on the board, memory in the simulator).
// The list is saved as text, one item per line: '1' or '0' (ticked or not), then the item.
size_t shop_store_load(char *buf, size_t cap);  // returns the number of bytes read
void shop_store_save(const char *buf, size_t len);  // may wait a moment to coalesce edits
// Writes a save still waiting, now (before a restart: ui_save_all()). False if it could not be
// written; it is then still waiting.
bool shop_store_flush(void);
// With the display lock held, retry a failed write made without a saver.
bool shop_store_retry_direct(void);
