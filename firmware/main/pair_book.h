// The pairing book: which computers may sign in, and the code a new one needs.
//
// Rules: a code works only while it is on screen (someone is at the desk), for PAIR_VALID_MS,
// once. After PAIR_MAX_FAILS wrong codes the code is burned and no new one can be shown for
// PAIR_LOCK_MS. A computer pairing again under its name replaces its old entry; one more than
// PAIR_MAX_COMPANIONS pushes the oldest off. Forgetting a computer denies it at once, even when
// the save fails: it then stays listed, and the save is tried again by itself, for a restart
// would let that computer back in. A pairing counts only once saved.
//
// Pure: pair.c has the lock, the random numbers, the clock and the flash, and the host tests
// (test_security.c, test_session.c) run these same rules. Its one seam is the save callback.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "pending_save.h"

#define PAIR_CODE_LEN       6
#define PAIR_VALID_MS       120000  // a code is good for 2 minutes
#define PAIR_MAX_FAILS      5       // wrong codes before the code is burned
#define PAIR_LOCK_MS        60000   // then no new code for a minute
#define PAIR_TOKEN_BYTES    32
#define PAIR_TOKEN_HEX      (2 * PAIR_TOKEN_BYTES)
#define PAIR_MAX_COMPANIONS 4
#define PAIR_NAME_LEN       32      // bytes, including the final 0
#define PAIR_RETRY_MS       2000    // a removal the flash refused is first written again after this

// ---- the code on the screen ------------------------------------------------------------
typedef enum {
    PAIR_OK,       // right code: pair this computer
    PAIR_WRONG,    // wrong code (counted)
    PAIR_CLOSED,   // no code on screen, or it expired or was used
    PAIR_STORAGE,  // the credential could not be saved
    PAIR_LOCKED,   // too many wrong codes; wait
} pair_result_t;

typedef struct {
    bool active;                    // a code is on screen and still good
    char code[PAIR_CODE_LEN + 1];
    uint64_t opened_ms;
    int fails;
    bool locked;
    uint64_t locked_ms;
} pair_sm_t;

// False while locked out (no code is shown then).
bool pair_sm_can_open(const pair_sm_t *s, uint64_t now_ms);
// Shows `code` (6 digits). Returns false (and changes nothing) while locked out.
bool pair_sm_open(pair_sm_t *s, const char *code, uint64_t now_ms);
// The code left the screen: it stops working.
void pair_sm_close(pair_sm_t *s);
pair_result_t pair_sm_try(pair_sm_t *s, const char *code, uint64_t now_ms);
// Seconds the shown code stays good (0 when none), or the lockout lasts.
int pair_sm_code_left_s(pair_sm_t *s, uint64_t now_ms);
int pair_sm_lock_left_s(const pair_sm_t *s, uint64_t now_ms);
// 6 digits from a uniformly random 32-bit number. False when `r` must be drawn
// again (keeps every code equally likely: r >= 4,294,000,000).
bool pair_code_from_random(uint32_t r, char out[PAIR_CODE_LEN + 1]);

// ---- the book ------------------------------------------------------------------------------
typedef struct {
    char name[PAIR_NAME_LEN];
    char token[PAIR_TOKEN_HEX + 1];
} pair_companion_t;

// Saved in flash as it is: its layout must not change, or every computer has to pair again.
typedef struct {
    pair_companion_t c[PAIR_MAX_COMPANIONS];  // oldest first
    int n;
} pair_list_t;
_Static_assert(sizeof(pair_companion_t) == 97 && offsetof(pair_list_t, n) == 388 && sizeof(pair_list_t) == 392,
               "the saved list of paired computers changed its layout");

// Writes the whole list to flash. False: not saved, and the book goes on with the old one.
typedef bool (*pair_save_fn)(const pair_list_t *list);

typedef struct {
    pair_sm_t code;
    pair_list_t list;                   // as saved
    bool revoked[PAIR_MAX_COMPANIONS];  // forgotten, though the save without them failed
    uint32_t epoch;                     // moves whenever who may sign in changes
    bool just_paired;
    char paired_name[PAIR_NAME_LEN];
    pair_save_fn save;
    pending_save_t retry;               // when a revocation the flash refused is written again
} pair_book_t;

typedef struct {
    bool active;          // the code shown is still good
    int code_left_s;      // seconds it stays good
    bool locked;
    int lock_left_s;
    bool just_paired;     // a computer paired with the code shown (until the next one is shown)
    char paired_name[PAIR_NAME_LEN];
} pair_status_t;

// `saved`: the list read back from flash, or NULL; a corrupt one counts as empty.
void pair_book_init(pair_book_t *b, const pair_list_t *saved, pair_save_fn save);
// Checks a list read back from flash (lengths, terminators, hex tokens).
bool pair_list_valid(const pair_list_t *l);

// Shows a new code; false while locked out.
bool pair_book_open(pair_book_t *b, const char *code, uint64_t now_ms);
void pair_book_close(pair_book_t *b);
void pair_book_status(pair_book_t *b, uint64_t now_ms, pair_status_t *st);
// A computer typed `code`. On PAIR_OK its new token, made from `random`, is saved and in
// token_out; after anything else nobody's access has changed.
pair_result_t pair_book_attempt(pair_book_t *b, const char *code, const char *name,
                                const uint8_t random[PAIR_TOKEN_BYTES], uint64_t now_ms,
                                char token_out[PAIR_TOKEN_HEX + 1]);

// True if `token` belongs to a paired computer. Compares every entry in constant time, so the
// time taken says nothing about which.
bool pair_book_token_ok(const pair_book_t *b, const char *token);
// The one call that needs no lock.
uint32_t pair_book_epoch(const pair_book_t *b);

// The names, oldest first, with those whose removal still has to be saved. Returns how many.
int pair_book_names(const pair_book_t *b, char names[][PAIR_NAME_LEN], int max);
// False if absent or the save failed (denied all the same).
bool pair_book_forget(pair_book_t *b, const char *name);
bool pair_book_forget_all(pair_book_t *b);
// Call after any change and when the time it last gave is up: saves a removal the flash refused
// once that is due. ms until the next try, -1 when every removal is saved.
int32_t pair_book_retry(pair_book_t *b, uint32_t now_ms);
// Before a restart: saves such a removal now. False when it still can't be.
bool pair_book_flush(pair_book_t *b);
// No paired computer can sign in.
bool pair_book_empty(const pair_book_t *b);
