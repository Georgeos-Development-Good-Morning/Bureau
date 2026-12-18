// The pairing book: see pair_book.h. No ESP-IDF, no lock, no clock of its own.
#include "pair_book.h"

#include <string.h>

#include "hub_proto.h"  // hub_token_equal()

// ---- the code state machine -----------------------------------------------------------------
static bool lock_over(const pair_sm_t *s, uint64_t now_ms)
{
    return !s->locked || (now_ms - s->locked_ms) >= PAIR_LOCK_MS;
}

bool pair_sm_can_open(const pair_sm_t *s, uint64_t now_ms)
{
    return lock_over(s, now_ms);
}

static bool six_digits(const char *code)
{
    if (!code) return false;
    for (int i = 0; i < PAIR_CODE_LEN; i++) {
        if (code[i] < '0' || code[i] > '9') return false;
    }
    return code[PAIR_CODE_LEN] == 0;
}

bool pair_sm_open(pair_sm_t *s, const char *code, uint64_t now_ms)
{
    if (!lock_over(s, now_ms) || !six_digits(code)) return false;
    memset(s, 0, sizeof(*s));
    memcpy(s->code, code, PAIR_CODE_LEN + 1);
    s->opened_ms = now_ms;
    s->active = true;
    return true;
}

void pair_sm_close(pair_sm_t *s)
{
    // Keep a lockout running: closing and reopening the screen must not reset it.
    s->active = false;
    hub_memzero(s->code, sizeof(s->code));
}

pair_result_t pair_sm_try(pair_sm_t *s, const char *code, uint64_t now_ms)
{
    if (!lock_over(s, now_ms)) return PAIR_LOCKED;
    if (!s->active) return PAIR_CLOSED;
    if ((now_ms - s->opened_ms) >= PAIR_VALID_MS) {
        pair_sm_close(s);
        return PAIR_CLOSED;
    }
    // Constant time; anything that isn't exactly six digits is simply wrong.
    bool ok = hub_token_equal(code, s->code);
    if (ok) {
        pair_sm_close(s);  // single use
        return PAIR_OK;
    }
    if (++s->fails >= PAIR_MAX_FAILS) {
        pair_sm_close(s);  // burned: guessing on needs a new code, after the lockout
        s->locked = true;
        s->locked_ms = now_ms;
        return PAIR_LOCKED;
    }
    return PAIR_WRONG;
}

int pair_sm_code_left_s(pair_sm_t *s, uint64_t now_ms)
{
    if (!s->active) return 0;
    uint64_t used = now_ms - s->opened_ms;
    if (used >= PAIR_VALID_MS) {
        pair_sm_close(s);
        return 0;
    }
    return (int)((PAIR_VALID_MS - used + 999) / 1000);
}

int pair_sm_lock_left_s(const pair_sm_t *s, uint64_t now_ms)
{
    if (lock_over(s, now_ms)) return 0;
    return (int)((PAIR_LOCK_MS - (now_ms - s->locked_ms) + 999) / 1000);
}

bool pair_code_from_random(uint32_t r, char out[PAIR_CODE_LEN + 1])
{
    if (r >= 4294000000u) return false;  // 4,294,000,000 = the largest multiple of 10^6 below 2^32
    r %= 1000000u;
    for (int i = PAIR_CODE_LEN - 1; i >= 0; i--) {
        out[i] = (char)('0' + r % 10);
        r /= 10;
    }
    out[PAIR_CODE_LEN] = 0;
    return true;
}

// ---- paired computers -----------------------------------------------------------------------
static void list_remove(pair_list_t *l, int i)
{
    memmove(&l->c[i], &l->c[i + 1], (size_t)(l->n - i - 1) * sizeof(l->c[0]));
    l->n--;
    hub_memzero(&l->c[l->n], sizeof(l->c[0]));
}

// One with the same name is replaced; when full, the oldest goes.
static void list_add(pair_list_t *l, const char *name, const char *token)
{
    char cut[PAIR_NAME_LEN] = {0};  // as it will be kept: a long name must find its own entry again
    strncpy(cut, name && name[0] ? name : "computer", PAIR_NAME_LEN - 1);
    for (int i = 0; i < l->n; i++) {
        if (strcmp(l->c[i].name, cut) == 0) {
            list_remove(l, i);
            break;
        }
    }
    if (l->n >= PAIR_MAX_COMPANIONS) list_remove(l, 0);
    pair_companion_t *c = &l->c[l->n++];
    memcpy(c->name, cut, sizeof(cut));
    memcpy(c->token, token, PAIR_TOKEN_HEX + 1);
}

static void token_hex(const uint8_t raw[PAIR_TOKEN_BYTES], char out[PAIR_TOKEN_HEX + 1])
{
    static const char HEX[] = "0123456789abcdef";
    for (int i = 0; i < PAIR_TOKEN_BYTES; i++) {
        out[2 * i] = HEX[raw[i] >> 4];
        out[2 * i + 1] = HEX[raw[i] & 15];
    }
    out[PAIR_TOKEN_HEX] = 0;
}

bool pair_list_valid(const pair_list_t *l)
{
    if (!l || l->n < 0 || l->n > PAIR_MAX_COMPANIONS) return false;
    for (int i = 0; i < l->n; i++) {
        const pair_companion_t *c = &l->c[i];
        if (memchr(c->name, 0, sizeof(c->name)) == NULL) return false;
        if (c->token[PAIR_TOKEN_HEX] != 0) return false;
        for (int k = 0; k < PAIR_TOKEN_HEX; k++) {
            char h = c->token[k];
            if (!((h >= '0' && h <= '9') || (h >= 'a' && h <= 'f'))) return false;
        }
    }
    return true;
}

// ---- the book ---------------------------------------------------------------------------------
static const pending_save_t RETRY_IDLE = PENDING_SAVE_INIT(PAIR_RETRY_MS, false);

void pair_book_init(pair_book_t *b, const pair_list_t *saved, pair_save_fn save)
{
    memset(b, 0, sizeof(*b));
    if (pair_list_valid(saved)) b->list = *saved;
    b->save = save;
    b->retry = RETRY_IDLE;
}

// Read without the caller's lock (the hub session compares it on every frame), so atomic.
uint32_t pair_book_epoch(const pair_book_t *b)
{
    return __atomic_load_n(&b->epoch, __ATOMIC_ACQUIRE);
}

static void credentials_changed(pair_book_t *b)
{
    __atomic_add_fetch(&b->epoch, 1, __ATOMIC_RELEASE);
}

// The computers that still sign in: what the next save must hold.
static void active_list(const pair_book_t *b, pair_list_t *out)
{
    memset(out, 0, sizeof(*out));
    for (int i = 0; i < b->list.n; i++) {
        if (!b->revoked[i]) out->c[out->n++] = b->list.c[i];
    }
}

// Saves `next`; only then is it the list, with no revocation left to save.
static bool replace_list(pair_book_t *b, const pair_list_t *next)
{
    if (!b->save(next)) return false;
    b->list = *next;
    memset(b->revoked, 0, sizeof(b->revoked));
    return true;
}

bool pair_book_open(pair_book_t *b, const char *code, uint64_t now_ms)
{
    if (!pair_sm_open(&b->code, code, now_ms)) return false;
    b->just_paired = false;
    return true;
}

void pair_book_close(pair_book_t *b) { pair_sm_close(&b->code); }

void pair_book_status(pair_book_t *b, uint64_t now_ms, pair_status_t *st)
{
    st->code_left_s = pair_sm_code_left_s(&b->code, now_ms);
    st->active = b->code.active && st->code_left_s > 0;
    st->lock_left_s = pair_sm_lock_left_s(&b->code, now_ms);
    st->locked = st->lock_left_s > 0;
    st->just_paired = b->just_paired;
    memcpy(st->paired_name, b->paired_name, sizeof(st->paired_name));
}

pair_result_t pair_book_attempt(pair_book_t *b, const char *code, const char *name,
                                const uint8_t random[PAIR_TOKEN_BYTES], uint64_t now_ms,
                                char token_out[PAIR_TOKEN_HEX + 1])
{
    pair_result_t r = pair_sm_try(&b->code, code, now_ms);
    if (r != PAIR_OK) return r;
    token_hex(random, token_out);
    pair_list_t next;
    active_list(b, &next);
    list_add(&next, name, token_out);
    if (replace_list(b, &next)) {
        credentials_changed(b);
        b->just_paired = true;
        memcpy(b->paired_name, next.c[next.n - 1].name, sizeof(b->paired_name));
    } else {
        hub_memzero(token_out, PAIR_TOKEN_HEX + 1);
        r = PAIR_STORAGE;
    }
    hub_memzero(&next, sizeof(next));
    return r;
}

bool pair_book_token_ok(const pair_book_t *b, const char *token)
{
    bool ok = false;
    for (int i = 0; i < PAIR_MAX_COMPANIONS; i++) {
        // Every slot is compared, used or not (an unused or revoked one as "", never equal).
        ok |= hub_token_equal(token, i < b->list.n && !b->revoked[i] ? b->list.c[i].token : "");
    }
    return ok;
}

int pair_book_names(const pair_book_t *b, char names[][PAIR_NAME_LEN], int max)
{
    int n = b->list.n < max ? b->list.n : max;
    for (int i = 0; i < n; i++) memcpy(names[i], b->list.c[i].name, PAIR_NAME_LEN);
    return n;
}

bool pair_book_forget(pair_book_t *b, const char *name)
{
    int i = 0;
    while (i < b->list.n && strcmp(b->list.c[i].name, name) != 0) i++;
    if (i >= b->list.n) return false;
    if (!b->revoked[i]) {
        b->revoked[i] = true;  // denied from now on, saved or not
        credentials_changed(b);
    }
    pair_list_t next;
    active_list(b, &next);
    bool ok = replace_list(b, &next);
    hub_memzero(&next, sizeof(next));
    return ok;
}

bool pair_book_forget_all(pair_book_t *b)
{
    pair_sm_close(&b->code);
    b->just_paired = false;
    if (!pair_book_empty(b)) credentials_changed(b);
    for (int i = 0; i < b->list.n; i++) b->revoked[i] = true;
    static const pair_list_t EMPTY;
    return replace_list(b, &EMPTY);
}

static bool removal_unsaved(const pair_book_t *b)
{
    for (int i = 0; i < b->list.n; i++) {
        if (b->revoked[i]) return true;
    }
    return false;
}

bool pair_book_flush(pair_book_t *b)
{
    if (removal_unsaved(b)) {
        pair_list_t next;
        active_list(b, &next);
        bool ok = replace_list(b, &next);
        hub_memzero(&next, sizeof(next));
        if (!ok) return false;
    }
    b->retry = RETRY_IDLE;
    return true;
}

int32_t pair_book_retry(pair_book_t *b, uint32_t now_ms)
{
    if (!removal_unsaved(b)) {  // none, or a later save took it along
        b->retry = RETRY_IDLE;
        return -1;
    }
    if (!b->retry.dirty) {  // its first save has just failed
        pending_save_edited(&b->retry, now_ms);
        pending_save_done(&b->retry, now_ms, false);
    } else if (pending_save_due_ms(&b->retry, now_ms) == 0) {
        pending_save_begin(&b->retry);
        if (pair_book_flush(b)) return -1;
        pending_save_done(&b->retry, now_ms, false);
    }
    return pending_save_due_ms(&b->retry, now_ms);
}

bool pair_book_empty(const pair_book_t *b)
{
    for (int i = 0; i < b->list.n; i++) {
        if (!b->revoked[i]) return false;
    }
    return true;
}
