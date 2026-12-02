// Frame timing and touch counters for GET /debug/perf (see debug_web.c). Pure: no LVGL, no
// ESP-IDF, so the window arithmetic has host tests. display.c feeds it; the numbers are only
// read when the "Debug pages" setting is on, but they are always kept (a few adds per frame).
//
// A "frame" here is one LVGL refresh: everything lv_timer_handler() redraws and flushes in one
// go. LVGL draws only what changed, so a still screen has no frames at all: fps is how often
// the screen was redrawn, not a refresh rate (the panel itself scans at a fixed rate).
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define PERF_BUCKETS 10   // one second each: the window the numbers cover

typedef struct {
    uint32_t second;           // which second (now_ms / 1000) this bucket holds
    bool used;
    uint32_t frames;
    uint64_t refr_us_sum;      // refresh start to refresh ready: render + flush
    uint32_t refr_us_max;
    uint64_t flush_us_sum;     // time spent inside the flush callback (copy to the panel)
    uint32_t flush_us_max;
    uint32_t flushes;          // flush callbacks (areas drawn)
    uint64_t flush_bytes;
} perf_bucket_t;

typedef struct {
    perf_bucket_t b[PERF_BUCKETS];
    uint32_t touches;          // presses since boot
    int last_x, last_y;        // last press; -1 until the first
    bool down;
    uint32_t last_touch_ms;
    bool touched;
    uint32_t handler_us_max;   // slowest lv_timer_handler() call since boot
    uint32_t frames_total;
} perf_t;

typedef struct {
    int window_s;              // seconds covered (up to PERF_BUCKETS, fewer just after boot)
    uint32_t frames;
    float fps;                 // frames / window_s
    uint32_t refr_us_avg, refr_us_max;
    uint32_t flush_us_avg, flush_us_max;
    uint32_t flushes;
    uint32_t flush_kb;
    uint32_t touches;
    int last_x, last_y;        // -1: no touch yet
    int last_touch_age_s;      // -1: no touch yet
    uint32_t handler_us_max;
    uint32_t frames_total;
} perf_snapshot_t;

void perf_init(perf_t *p);
// One flush callback took `us` and drew `bytes`.
void perf_note_flush(perf_t *p, uint32_t now_ms, uint32_t us, uint32_t bytes);
// One refresh finished, `us` after it started.
void perf_note_frame(perf_t *p, uint32_t now_ms, uint32_t us);
void perf_note_handler(perf_t *p, uint32_t us);
// The touch panel was read: `down` with the point (x, y), or released.
void perf_clear_touch(perf_t *p);
void perf_note_touch(perf_t *p, uint32_t now_ms, bool down, int x, int y);
// What the last PERF_BUCKETS seconds (ending at now_ms) add up to.
void perf_snapshot(const perf_t *p, uint32_t now_ms, perf_snapshot_t *out);
