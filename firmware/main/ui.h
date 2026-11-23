#pragma once

#include <stdbool.h>
#include <stdint.h>

// Capability bits, matching the strings in PROTOCOL.md. The board hides any
// widget whose capability the companion didn't announce in `hello`.
enum {
    CAP_STATS_CPU  = 1 << 0,
    CAP_STATS_RAM  = 1 << 1,
    CAP_STATS_GPU  = 1 << 2,
    CAP_STATS_DISK = 1 << 3,
    CAP_STATS_NET  = 1 << 4,
    CAP_MEDIA      = 1 << 5,
    CAP_SHORTCUTS  = 1 << 6,
    CAP_CLAUDE     = 1 << 7,
};

typedef struct {
    float cpu_load;        // 0-100, <0 = unknown
    float cpu_temp;        // deg C, <0 = unknown
    float ram_pct;         // 0-100, <0 = unknown
    int ram_used_mb, ram_total_mb;
    float gpu_load;        // 0-100, <0 = unknown
    float gpu_temp;        // deg C, <0 = unknown
    int vram_used_mb, vram_total_mb;
    float net_down_kbps, net_up_kbps;
} ui_stats_t;

typedef struct {
    bool playing;
    const char *title, *artist;  // NULL or "" = nothing playing
    int position_s, duration_s;  // <=0 duration = unknown, progress bar hidden
} ui_media_t;

#define UI_MAX_SHORTCUTS 6
#define UI_ID_LEN 24
#define UI_LABEL_LEN 24

typedef struct {
    char id[UI_ID_LEN];
    char label[UI_LABEL_LEN];
} ui_shortcut_t;

// All of these must be called with display_lock() held.
void ui_init(void);
void ui_set_capabilities(uint32_t caps);
void ui_set_stats(const ui_stats_t *s);
void ui_set_media(const ui_media_t *m);
void ui_set_shortcuts(const ui_shortcut_t *items, int n);
void ui_set_lang_fr(bool fr);
