// What may stand on the top layer, and in which order (no LVGL: firmware/tests/test_layers.c).
//
// Everything that covers the pages (Standby, dialogs and sheets, set-up screens, "Needs you", the
// update's progress, "Allow?", a toast, the catcher of a waking touch) is one of the layers below,
// lowest first. This is the one place that says which comes above which, which one closes which
// when it comes up, and which may come up by itself (nobody asked for it) given what is up now.
// ui_overlays.c does what it says to the objects; the pages never test each other's state.
#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef enum {
    UI_LAYER_STANDBY,    // the clock screen
    UI_LAYER_DIALOG,     // a dialog, a choice or a sheet
    UI_LAYER_SETUP,      // a set-up screen (Wi-Fi, pairing, typing an item) or the hardware test
    UI_LAYER_NEEDS_YOU,  // an agent waits for an answer
    UI_LAYER_UPDATE,     // the firmware update's progress
    UI_LAYER_ASK,        // "Allow?" before a firmware update
    UI_LAYER_TOAST,      // a short message
    UI_LAYER_WAKE,       // while the screen is dark: takes the touch that wakes it
    UI_LAYER_COUNT,
    // Not on the top layer: System's performance mode fills the page and holds Standby off like a
    // set-up screen does.
    UI_LAYER_PERF = UI_LAYER_COUNT,
} ui_layer_t;

// A set of layers, one bit each.
typedef uint16_t ui_layers_t;
#define UI_LAYER_BIT(l) ((ui_layers_t)(1u << (l)))

typedef enum {
    UI_OPEN_ASKED,   // someone pressed something for it
    UI_OPEN_OFFER,   // by itself, and it can wait: it never covers what has the screen
    UI_OPEN_URGENT,  // by itself, and must be seen: it takes the screen from Standby
} ui_open_t;

// May `layer` come up now, with `open` up? Asked ones always may.
bool ui_layers_may_open(ui_layers_t open, int layer, ui_open_t how);
// What coming up closes.
ui_layers_t ui_layers_closes(int layer);
// Whether something that is up keeps Standby and screen-off away on idle.
bool ui_layers_holds_standby(ui_layers_t open);
// Place from the bottom (0) in the stack: what is higher covers what is lower.
int ui_layers_rank(int layer);
// Whether a layer takes every touch on the screen, so that nothing under it can be pressed.
bool ui_layers_takes_touches(int layer);
