// Pending save: when something edited on the board is due to be written to flash.
//
// NVS is small and wears, so an edit is not written at once: a run of them is one write, some
// time after the first or the last, and a write that fails is tried again by itself, less and
// less often. This keeps only that: what is dirty, when the next write is due, what a write's
// result means. The settings (ui.c) and the shopping list (shop_store.c) each have one, with their
// own copy of the data, timer and locks; the pairing book (pair_book.c) has one for a removal the
// flash refused. Pure: the clock is the caller's (firmware/tests/test_pending_save.c).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define PENDING_SAVE_RETRY_MAX_MS 60000  // a flash that keeps refusing is tried once a minute

typedef struct {
    uint32_t delay_ms;
    bool from_last;   // the delay counts from the last edit, not the first
    bool dirty;       // edited since the last write that worked began
    uint32_t due_at;  // while dirty
    uint8_t fails;    // in a row
} pending_save_t;

#define PENDING_SAVE_INIT(delay, last) {.delay_ms = (delay), .from_last = (last)}

// Something changed.
void pending_save_edited(pending_save_t *p, uint32_t now_ms);
// ms until a write is due: 0 now, -1 nothing to write.
int32_t pending_save_due_ms(const pending_save_t *p, uint32_t now_ms);
// A write of the current data starts now, due or not. False: nothing to write.
bool pending_save_begin(pending_save_t *p);
// It ended. An edit made meanwhile is still to be written, whatever the result; after a
// failure so is this one.
void pending_save_done(pending_save_t *p, uint32_t now_ms, bool ok);
