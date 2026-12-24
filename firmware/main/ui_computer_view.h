// How the computer reads: which meters, their numbers, tones and texts, the mood and "Last seen"
// (no LVGL: firmware/tests/test_computer_view.c). Home's System tile, the System page and the
// Performance mode only paint what this says.
//
// Each number is rounded once, and its tone comes from the rounded number, so the figure on the
// screen and its colour never disagree. The disk has its own limits wherever it shows.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_model.h"

// Load limits, in percent: from WARN the tone turns amber, from HOT red. A full disk is no fault of the moment, so
// the disk waits longer.
#define UI_CV_WARN_PCT      80
#define UI_CV_HOT_PCT       92
#define UI_CV_DISK_WARN_PCT 85
#define UI_CV_DISK_HOT_PCT  95

enum { UI_CV_CPU, UI_CV_RAM, UI_CV_GPU, UI_CV_DISK, UI_CV_NONE = -1 };
enum { UI_CV_TONE_CALM, UI_CV_TONE_WARN, UI_CV_TONE_HOT };  // a meter's tone: normal, amber, red

typedef struct {
    int kind;     // UI_CV_*
    int pct;      // whole, 0-100; -1 when unknown
    int tone;     // UI_CV_TONE_CALM .. from pct and the kind's limits; calm when unknown
    char sub[40]; // under the figure: "avg 31 %", "14.2 / 32 GB", "541 / 1,863 GB"; "" when there is none
} ui_cv_meter_t;

enum { UI_CV_MOOD_CALM, UI_CV_MOOD_BUSY, UI_CV_MOOD_HIGH };  // the computer as a whole

enum { UI_CV_WAITING, UI_CV_STALE, UI_CV_LIVE };  // never had stats / the computer is gone / live

typedef struct {
    int state;
    ui_cv_meter_t m[3];  // CPU, RAM, then the GPU or (without one) the disk: the meters in the gauges
    int n;               // how many of them the computer offers
    bool disk_apart;     // the disk is offered and not among the three: it has a place of its own
    ui_cv_meter_t disk;  // the disk, when offered (also when it is among the three)
    char disk_used[40];  // "541 / 1,863 GB" ("— / 1,863 GB" with the used part unknown); "" without a total
    char disk_free[24];  // "541 GB free"; "" when it can't be told
    int mood;            // UI_CV_MOOD_*: the busiest meter's tone, or a part at 90 degrees
    const char *mood_name;  // "Calm", "Busy", "High load"
    char pill[40];       // "Waiting for the computer", "Last seen 4 min ago" or the mood
} ui_cv_t;

// `now` is the model's clock. `last_numbers`: after the computer went away keep the last numbers
// (System, Performance: greyed by the page) rather than none (Home's tile).
void ui_computer_view(const ui_model_t *m, uint32_t now, bool last_numbers, ui_cv_t *v);

// The tone a whole percentage has for a kind of meter.
int ui_cv_tone(int kind, int pct);
// A float percentage rounded once, clamped to 0-100; -1 when it is unknown (negative).
int ui_cv_round(float pct);
// How full the disk is, 0-100; -1 when its size or what is used is unknown.
float ui_disk_pct(const ui_stats_t *s);
// "Last seen just now" / "... 4 min ago" / "... 2 h ago" for `age_s` seconds.
void ui_cv_last_seen(int age_s, char *buf, int n);

// "All apps": "CPU 23 %", rounded like the meters; "" while the load is unknown.
void ui_cv_line(const ui_model_t *m, char *buf, int n);
