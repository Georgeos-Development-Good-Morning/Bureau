// See perf.h.
#include "perf.h"

#include <string.h>

#include "ui_age.h"

void perf_init(perf_t *p)
{
    memset(p, 0, sizeof(*p));
    p->last_x = p->last_y = -1;
}

// The bucket for this second, emptied if it still held an older one.
static perf_bucket_t *bucket(perf_t *p, uint32_t now_ms)
{
    uint32_t sec = now_ms / 1000;
    perf_bucket_t *b = &p->b[sec % PERF_BUCKETS];
    if (!b->used || b->second != sec) {
        memset(b, 0, sizeof(*b));
        b->used = true;
        b->second = sec;
    }
    return b;
}

void perf_note_flush(perf_t *p, uint32_t now_ms, uint32_t us, uint32_t bytes)
{
    perf_bucket_t *b = bucket(p, now_ms);
    b->flushes++;
    b->flush_us_sum += us;
    if (us > b->flush_us_max) b->flush_us_max = us;
    b->flush_bytes += bytes;
}

void perf_note_frame(perf_t *p, uint32_t now_ms, uint32_t us)
{
    perf_bucket_t *b = bucket(p, now_ms);
    b->frames++;
    b->refr_us_sum += us;
    if (us > b->refr_us_max) b->refr_us_max = us;
    p->frames_total++;
}

void perf_note_handler(perf_t *p, uint32_t us)
{
    if (us > p->handler_us_max) p->handler_us_max = us;
}

void perf_clear_touch(perf_t *p)
{
    p->last_x = p->last_y = -1;
    p->last_touch_ms = 0;
    p->touched = false;
    p->down = false;
}

void perf_note_touch(perf_t *p, uint32_t now_ms, bool down, int x, int y)
{
    if (down && !p->down) p->touches++;
    ui_age_hold(now_ms, &p->last_touch_ms);
    if (down) {
        p->last_x = x;
        p->last_y = y;
        p->last_touch_ms = now_ms;
        p->touched = true;
    }
    p->down = down;
}

void perf_snapshot(const perf_t *p, uint32_t now_ms, perf_snapshot_t *o)
{
    memset(o, 0, sizeof(*o));
    uint32_t now_s = now_ms / 1000;
    o->window_s = now_s + 1 < PERF_BUCKETS ? (int)now_s + 1 : PERF_BUCKETS;
    uint64_t refr = 0, flush = 0, bytes = 0;
    for (int i = 0; i < PERF_BUCKETS; i++) {
        const perf_bucket_t *b = &p->b[i];
        if (!b->used || b->second > now_s || now_s - b->second >= PERF_BUCKETS) continue;
        o->frames += b->frames;
        o->flushes += b->flushes;
        refr += b->refr_us_sum;
        flush += b->flush_us_sum;
        bytes += b->flush_bytes;
        if (b->refr_us_max > o->refr_us_max) o->refr_us_max = b->refr_us_max;
        if (b->flush_us_max > o->flush_us_max) o->flush_us_max = b->flush_us_max;
    }
    o->fps = (float)o->frames / (float)o->window_s;
    o->refr_us_avg = o->frames ? (uint32_t)(refr / o->frames) : 0;
    o->flush_us_avg = o->flushes ? (uint32_t)(flush / o->flushes) : 0;
    o->flush_kb = (uint32_t)(bytes / 1024);
    o->touches = p->touches;
    o->last_x = p->touched ? p->last_x : -1;
    o->last_y = p->touched ? p->last_y : -1;
    o->last_touch_age_s = p->touched ? ui_age_s(now_ms, p->last_touch_ms) : -1;
    o->handler_us_max = p->handler_us_max;
    o->frames_total = p->frames_total;
}
