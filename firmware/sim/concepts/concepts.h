// Shared bits for the three home-screen prototypes (concept_a/b/c.c).
// The harness (concepts_main.c) fills one cx_data_t with mock data and hands it
// to a concept's build function; each concept owns its own design tokens and
// components and only shares the low-level primitives below.
#pragma once
#include <stdbool.h>
#include <stdint.h>
#include "lvgl.h"

#define CX_W 800
#define CX_H 480
#define CX_HIST 40  // samples in the load history

enum { CX_WX_CLEAR, CX_WX_PARTLY, CX_WX_CLOUDY, CX_WX_RAIN, CX_WX_SNOW, CX_WX_STORM };

typedef struct { const char *name; bool on; int level; /* -1 = on/off only */ } cx_light_t;
typedef struct { const char *label; const char *sym; uint32_t color; } cx_shortcut_t;

// Every user-facing string a concept needs, so EN/FR can be swapped wholesale.
typedef struct {
    const char *now_playing, *nothing_playing, *nothing_sub, *next_event, *in_min_fmt, *at_fmt;
    const char *next_bus, *then, *min, *lights, *shortcuts, *system, *weather;
    const char *cpu, *ram, *gpu, *disk, *net, *no_gpu, *hi_lo_fmt, *connected, *all_apps, *more, *on, *off;
    const char *apps[10];  // home, music, system, lights, transit, agenda, shopping, github, shortcuts, settings
    const char *lights_on_fmt;  // "%d on"
    const char *overview, *media, *house;  // command-centre mode names
    const char *nominal, *high_load;
} cx_str_t;

typedef struct {
    bool fr;
    const cx_str_t *s;
    int hour, minute, second;
    const char *greeting, *date, *weekday_short, *day_month;
    // weather
    int temp, hi, lo, wx, hourly[8];
    bool day;
    const char *wx_text;
    // PC
    bool has_gpu, online;
    float cpu, ram, gpu, disk, net_mbps;
    int cpu_temp, gpu_temp;
    float ram_used_gb, ram_total_gb;
    float cpu_hist[CX_HIST], gpu_hist[CX_HIST], ram_hist[CX_HIST];
    // media
    bool playing;
    const char *title, *artist;
    int pos_s, dur_s;
    // calendar
    const char *ev_title, *ev_time;
    int ev_in_min;
    // transit
    const char *bus_route, *bus_dest;
    int bus_min[3];
    // lights + shortcuts
    int n_lights;
    cx_light_t lights[4];
    int n_sc;
    cx_shortcut_t sc[4];
} cx_data_t;

// Album art at the size the layout wants (the companion would send it pre-scaled,
// so the panel never scales an image at draw time). NULL when nothing is playing.
const lv_image_dsc_t *cx_art(int size);

// Fonts: Inter via lv_tiny_ttf, exactly like ui.c's ttf().
const lv_font_t *cx_font(bool semibold, int px);

// ---- primitives (no styling opinions) ----
lv_obj_t *cx_box(lv_obj_t *parent);                                       // transparent, no padding
lv_obj_t *cx_rect(lv_obj_t *parent, int x, int y, int w, int h, uint32_t color, int radius);
lv_obj_t *cx_label(lv_obj_t *parent, const lv_font_t *f, uint32_t color, const char *text);
lv_obj_t *cx_arc(lv_obj_t *parent, int size, int width, uint32_t track, uint32_t fg, int start, int end, int value);
uint32_t cx_mix(uint32_t a, uint32_t b, int pct_a);                        // pct_a % of a, rest b
// A weather glyph from circles and pills, inside a box of `size` px (design size 72).
void cx_weather_icon(lv_obj_t *box, int size, int kind, bool day, uint32_t bg, uint32_t cloud, uint32_t accent);
void cx_fmt_time(char *buf, int n, int s);  // 73 -> "1:13"
int cx_count_objects(lv_obj_t *o);
extern const char *const CX_APP_SYM[10];  // same order as cx_str_t.apps

void concept_a_build(lv_obj_t *scr, const cx_data_t *d);
void concept_b_build(lv_obj_t *scr, const cx_data_t *d);
void concept_c_build(lv_obj_t *scr, const cx_data_t *d);
