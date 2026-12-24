// The Internet view (System > Internet): the words and numbers of the computer's connection.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_internet_view.c). Given the
// `internet` message, its age and what became of a tap on "Run test", it answers with texts and
// choices; ui_internet.c only paints them. Unknown is a dash, never 0.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_model.h"
#include "ui_types.h"

#define UI_NET_STALE_S 30  // the message comes every 5 s while the screen is lit: older than this is grey

enum { UI_NET_TONE_QUIET, UI_NET_TONE_PLAIN, UI_NET_TONE_TEXT, UI_NET_TONE_OK, UI_NET_TONE_WARN, UI_NET_TONE_HOT };

// A speed or an amount with its unit apart ("486", "Mb/s"); `value` is a dash and `unit` "" when unknown.
typedef struct {
    char value[16], unit[8];
} ui_net_amount_t;

typedef struct {
    bool stale;             // an old message: draw the numbers grey
    const char *status;     // "Online", "Offline", or a dash
    uint8_t status_tone;
    char since[40];         // "for 2 d 4 h", "" when unknown
    char drop[40];          // "2 d 4 h ago", "None seen", or a dash
    char drop_for[40];      // "lasted 1 min", or ""
    ui_net_amount_t latency;
    uint8_t latency_tone;
    char jitter[16], loss[16], peak[24];  // "1.8 ms", "1.7 %", "peak 41 ms" ("" without samples)
    uint8_t loss_tone;
    int scale;              // the chart's top, in ms
    ui_net_amount_t down, up, ping;
    char tested[32];        // "1 h ago", "" before the first test
    const char *button;     // "Run test", "Starting...", "Testing..."
    bool can_test;
    const char *note;       // beside the button: what a test costs, or that it failed
    uint8_t note_tone;
    char today[24], month[24];
} ui_internet_view_t;

// `since_msg`: seconds since the message. `act`: the ledger's ACT_* for the speed test (ui_actions.h).
void ui_internet_view(const ui_internet_t *d, int since_msg, int act, ui_internet_view_t *v);

// The computer said it is offline (an `internet` message came, announced by its capability): "All
// apps" says "No internet" on System. Nothing sent yet is not offline.
bool ui_internet_offline(const ui_model_t *m);
