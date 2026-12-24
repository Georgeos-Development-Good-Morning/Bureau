// What a finger went down on, by its id (no LVGL: firmware/tests/test_held.c).
//
// A message can reorder or shorten a list between the press and the click, and the row under the
// finger then shows another item. So a press holds the item's id, and the click asks where that
// item is now: gone means nothing happens, never that whoever has its place is taken.
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "ui_types.h"

typedef struct {
    char id[UI_ACT_ID_LEN];  // "": nothing held
    uint32_t session;
} ui_held_t;

// A new connection can reuse any of the last computer's ids. Called under the display lock.
void ui_held_new_session(void);

// The finger went down on the item `id`; NULL or "" (an item without one, no item there): nothing.
void ui_hold(ui_held_t *h, const char *id);
// Where the held item is among `n` items of `size` bytes, whose id starts `id_at` bytes in; -1 when
// nothing is held or it is not there any more.
int ui_held_find(const ui_held_t *h, const void *items, size_t size, size_t id_at, int n);

// The same for an array whose elements have an `id` member.
// (An id longer than a held one could never be found again: it does not compile.)
#define UI_HOLD_AT(h, arr, n, i) \
    do { \
        _Static_assert(sizeof((arr)[0].id) <= UI_ACT_ID_LEN, "ids longer than ui_held_t keeps"); \
        ui_hold((h), (i) >= 0 && (i) < (n) ? (arr)[i].id : NULL); \
    } while (0)
#define UI_HELD_IN(h, arr, n) \
    ui_held_find((h), (arr), sizeof((arr)[0]), offsetof(__typeof__((arr)[0]), id), (n))
