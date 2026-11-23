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

// The tabs in the rail, top to bottom. Settings is pinned to the bottom.
enum { UI_TAB_HOME, UI_TAB_SYSTEM, UI_TAB_MUSIC, UI_TAB_SHORTCUTS, UI_TAB_SHOPPING, UI_TAB_SETTINGS, UI_TAB_COUNT };

typedef struct {
    float cpu_load;        // 0-100, <0 = unknown
    float cpu_temp;        // deg C, <0 = unknown
    float ram_pct;         // 0-100, <0 = unknown
    int ram_used_mb, ram_total_mb;
    float gpu_load;        // 0-100, <0 = unknown
    float gpu_temp;        // deg C, <0 = unknown
    int vram_used_mb, vram_total_mb;
    float net_down_kbps, net_up_kbps;
    float disk_used_gb, disk_total_gb;  // total <= 0 = unknown
} ui_stats_t;

typedef struct {
    bool playing;
    const char *title, *artist;  // NULL or "" = nothing playing
    int position_s, duration_s;  // <=0 duration = unknown, progress bar hidden
} ui_media_t;

typedef struct {
    bool valid;
    float temp, high, low;  // deg C: now, today's maximum and minimum
    int code;               // WMO weather code, as Open-Meteo reports it
    bool is_day;
} ui_weather_t;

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
// NULL (or valid = false) hides the weather.
void ui_set_weather(const ui_weather_t *w);
void ui_set_lang_fr(bool fr);
// Call after the shopping list (shopping.h) was changed from outside the UI.
void ui_shopping_changed(void);
// Switch to a tab (UI_TAB_*). Falls back to Home if that tab has nothing to show.
void ui_show_tab(int tab);
