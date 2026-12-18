// Pairing a computer with the board, instead of a hand-typed shared token.
//
// The board shows a 6-digit code (Settings > Computer > Pair a computer, or by
// itself while it has no token at all). `bureau pair` on the computer sends
// the code in a `pair` message; if it matches, the board makes a fresh random
// 32-byte token, keeps it in NVS and sends it back in `paired`. The companion
// then signs in with that token like with any other. See PROTOCOL.md.
//
// Who may sign in, and when a code works, is the pairing book's (pair_book.h). pair.c is the
// board around it: the lock, the random numbers, the clock and NVS.
#pragma once

#include "pair_book.h"

// Call once at start-up, before hub_server_start(): loads the paired computers.
void pair_init(void);

// Called by the UI (with display_lock() held is fine: these never wait on it).
// Shows a new code; false while locked out.
bool pair_open(char code_out[PAIR_CODE_LEN + 1]);
void pair_close(void);

void pair_status(pair_status_t *st);

// The paired computers' names (oldest first). Returns how many.
int pair_names(char names[][PAIR_NAME_LEN], int max);
// Removes by name under the storage lock. False if absent or the save failed: denied all the
// same, and saved again by itself until that works.
bool pair_forget(const char *name);
bool pair_forget_all(void);
// Before a restart (ui_save_all()): tries once more to save a removal still waiting. A failure is
// only logged: refusing the restart would not help, since a power cut undoes the removal too, and
// it could refuse the update that repairs the board.
void pair_flush(void);

// True when nothing can sign in: no companion token in menuconfig (empty or
// "change-me") and no paired computer.
bool pair_no_credentials(void);

// ---- what the hub session uses (hub_session.c) -------------------------------------------
// The session's host tests answer these from a pairing book of their own.
// From the web server task: a `pair` message. On PAIR_OK the new token is in
// token_out (and saved).
pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1]);
// True if `token` belongs to a paired computer (constant time).
bool pair_token_ok(const char *token);
// Moves whenever who may sign in changes. Needs no lock.
uint32_t pair_cred_epoch(void);
