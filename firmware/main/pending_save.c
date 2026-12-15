// When an edit is due in flash: see pending_save.h.
#include "pending_save.h"

// Brings the write forward to `at`, or sets it when none is due.
static void due_by(pending_save_t *p, uint32_t at)
{
    if (!p->dirty || (int32_t)(at - p->due_at) < 0) p->due_at = at;
    p->dirty = true;
}

void pending_save_edited(pending_save_t *p, uint32_t now_ms)
{
    if (p->from_last) p->dirty = false;  // the wait starts again
    due_by(p, now_ms + p->delay_ms);
}

int32_t pending_save_due_ms(const pending_save_t *p, uint32_t now_ms)
{
    if (!p->dirty) return -1;
    int32_t left = (int32_t)(p->due_at - now_ms);  // the clock wraps
    return left < 0 ? 0 : left;
}

bool pending_save_begin(pending_save_t *p)
{
    bool dirty = p->dirty;
    p->dirty = false;
    return dirty;
}

void pending_save_done(pending_save_t *p, uint32_t now_ms, bool ok)
{
    if (ok) {
        p->fails = 0;
        return;
    }
    uint32_t wait = p->delay_ms;
    for (int i = 0; i < p->fails && wait < PENDING_SAVE_RETRY_MAX_MS; i++) wait *= 2;
    if (wait > PENDING_SAVE_RETRY_MAX_MS) wait = PENDING_SAVE_RETRY_MAX_MS;
    if (p->fails < UINT8_MAX) p->fails++;
    due_by(p, now_ms + wait);
}
