// The saver: the one driver behind every Pending save (pending_save.h).
//
// Each thing the board keeps in flash and edits while running (the settings, the shopping list,
// the saved Wi-Fi networks, the pairing book's removals) is added once with its delay and a
// function that writes it. Its owner says when it was edited; one task writes it when it is due
// (a run of edits is one write), tries a failed write again by itself, less and less often, and
// a flush writes it now (right after a change that must be on flash at once, before a restart).
//
// Locks, in this order only: the write lock (one NVS write at a time, from the task or a flush),
// then whatever lock the owner's `write` takes to copy its data, then the saver's own (its
// bookkeeping, held for a moment, never while calling out). So:
//   - `write` runs with the write lock held, in the saver task or the flushing caller's task;
//     it takes its owner's lock to copy, and never the display lock or LVGL (settings copy their
//     data on the UI side when edited);
//   - saver_edited() may be called with any lock held; saver_flush() and saver_flush_all() never
//     with a lock that some `write` takes.
// The task's stack is in internal RAM (SAVER_STACK): flash writes can't run on a PSRAM stack.
// Not in the simulator (sim.c stubs it); host-tested over tests/stub_rtos (test_saver.c).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define SAVER_MAX   4     // settings, shopping list, Wi-Fi networks, pairing book
#define SAVER_STACK 4096  // bytes; NVS writes need ~3 KB

// Writes the current data; false when the flash refused it (it is then tried again).
typedef bool (*saver_write_fn)(void *ctx);

// Adds one thing to keep, once, at start-up. `delay_ms`: how long after the first edit
// (`from_last`: after the last) it is written, and the first wait after a failure. `refuses`:
// a failure to write it before a restart refuses the restart (saver_flush_all names it); else it
// is only logged (the Wi-Fi list and the pairing book: they must not refuse the update that
// repairs the board). Returns its id, -1 when SAVER_MAX are already added.
int saver_add(const char *what, uint32_t delay_ms, bool from_last, bool refuses, saver_write_fn write, void *ctx);
// It was edited: written when due. False when nothing will write it by itself (no such id, or no
// memory for the task): an owner that may wait for the flash then calls saver_flush() itself.
bool saver_edited(int id);
// Writes it now if it has a write pending, due or not. True when there was nothing to write or
// the write worked; false: still pending (tried again by itself while the task runs), or no such id.
bool saver_flush(int id);
// Before a restart: writes every pending one, the last added first; NULL when all worked, else the
// `what` of the first `refuses` one, in that order, that did not.
const char *saver_flush_all(void);
