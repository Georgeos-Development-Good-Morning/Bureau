// Pairing a computer with the board, instead of a hand-typed shared token.
//
// The board shows a 6-digit code (Settings > Computer > Pair a computer, or by
// itself while it has no token at all). `bureau pair` on the computer sends
// the code in a `pair` message; if it matches, the board makes a fresh random
// 32-byte token, keeps it in NVS and sends it back in `paired`. The companion
// then signs in with that token like with any other. See PROTOCOL.md.
//
// Rules: a code works only while it is on screen (someone is at the desk), for
// PAIR_VALID_MS, once. After PAIR_MAX_FAILS wrong codes the code is burned and
// no new one can be shown for PAIR_LOCK_MS. Tokens are compared in constant time.
//
// The first half (the state machine and the list of paired computers) is pure
// C, built on the host by firmware/tests with PAIR_HOST_TEST.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define PAIR_CODE_LEN       6
#define PAIR_VALID_MS       120000  // a code is good for 2 minutes
#define PAIR_MAX_FAILS      5       // wrong codes before the code is burned
#define PAIR_LOCK_MS        60000   // then no new code for a minute
#define PAIR_TOKEN_BYTES    32
#define PAIR_TOKEN_HEX      (2 * PAIR_TOKEN_BYTES)
#define PAIR_MAX_COMPANIONS 4
#define PAIR_NAME_LEN       32      // bytes, including the final 0

// ---- pure: the code state machine ------------------------------------------------------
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

// ---- pure: paired computers ---------------------------------------------------------------
typedef struct {
    char name[PAIR_NAME_LEN];
    char token[PAIR_TOKEN_HEX + 1];
} pair_companion_t;

typedef struct {
    pair_companion_t c[PAIR_MAX_COMPANIONS];  // oldest first
    int n;
} pair_list_t;

// True if `token` is one of the paired tokens. Always compares against every
// entry, each in constant time, so the time taken says nothing about which.
bool pair_list_match(const pair_list_t *l, const char *token);
// Adds a computer. One with the same name is replaced; when full, the oldest goes.
void pair_list_add(pair_list_t *l, const char *name, const char *token);
bool pair_list_remove(pair_list_t *l, int i);
// Lower-case hex of PAIR_TOKEN_BYTES random bytes.
void pair_token_hex(const uint8_t raw[PAIR_TOKEN_BYTES], char out[PAIR_TOKEN_HEX + 1]);
// Checks a list read back from flash (lengths, terminators, hex tokens). False: discard it.
bool pair_list_valid(const pair_list_t *l);

#ifndef PAIR_HOST_TEST
// ---- on the board ------------------------------------------------------------------------
// Call once at start-up, before hub_server_start(): loads the paired computers.
void pair_init(void);

// Called by the UI (with display_lock() held is fine: these never wait on it).
// Shows a new code; false while locked out.
bool pair_open(char code_out[PAIR_CODE_LEN + 1]);
void pair_close(void);

typedef struct {
    bool active;          // the code shown is still good
    int code_left_s;      // seconds it stays good
    bool locked;
    int lock_left_s;
    bool just_paired;     // a computer paired with the code shown (until the next pair_open)
    char paired_name[PAIR_NAME_LEN];
} pair_status_t;
void pair_status(pair_status_t *st);

// The paired computers' names (oldest first). Returns how many.
int pair_names(char names[][PAIR_NAME_LEN], int max);
// Removes by name under the storage lock. False if absent or the save failed.
bool pair_forget(const char *name);
bool pair_forget_all(void);

// True when nothing can sign in: no companion token in menuconfig (empty or
// "change-me") and no paired computer.
bool pair_no_credentials(void);
#endif

// ---- what the hub session uses (hub_session.c) -------------------------------------------
// On the board these are pair.c's; the session's host tests keep the list in memory.
// From the web server task: a `pair` message. On PAIR_OK the new token is in
// token_out (and saved).
pair_result_t pair_attempt(const char *code, const char *name, char token_out[PAIR_TOKEN_HEX + 1]);
// True if `token` belongs to a paired computer (constant time).
bool pair_token_ok(const char *token);
uint32_t pair_cred_epoch(void);
