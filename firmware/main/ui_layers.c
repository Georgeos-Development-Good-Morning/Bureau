// What may stand on the top layer, and in which order. See ui_layers.h.
#include "ui_layers.h"

#define B UI_LAYER_BIT
#define S B(UI_LAYER_STANDBY)
#define D B(UI_LAYER_DIALOG)
#define U B(UI_LAYER_SETUP)
#define N B(UI_LAYER_NEEDS_YOU)
#define P B(UI_LAYER_UPDATE)
#define A B(UI_LAYER_ASK)
#define H B(UI_LAYER_PERF)

// What stops a layer coming up by itself: [layer][UI_OPEN_OFFER or UI_OPEN_URGENT - 1]. Only the
// first three layers ever come by themselves; the others are a question or progress that must be
// seen whatever is up, or a message.
static const ui_layers_t BLOCKED[UI_LAYER_COUNT][2] = {
    // Standby after idle: not over set-up, the performance mode, an update or the question.
    [UI_LAYER_STANDBY]   = {S | U | H | P | A, S | U | H | P | A},
    // "Needs you": over the pages only; it waits for anything that has the screen.
    [UI_LAYER_NEEDS_YOU] = {S | D | U | H | P | A, S | D | U | H | P | A},
    // Set-up by itself (pairing a board nobody can sign in to waits for Standby to end; the Wi-Fi
    // offer takes it from Standby): never over progress or the question, or another set-up screen.
    [UI_LAYER_SETUP]     = {S | U | P | A, U | P | A},
};

bool ui_layers_may_open(ui_layers_t open, int layer, ui_open_t how)
{
    if (how == UI_OPEN_ASKED || layer < 0 || layer >= UI_LAYER_COUNT) return true;
    return (open & BLOCKED[layer][how == UI_OPEN_URGENT]) == 0;
}

ui_layers_t ui_layers_closes(int layer)
{
    switch (layer) {
    case UI_LAYER_STANDBY: return N | D;  // whoever walked away from a dialog does not find it waiting
    case UI_LAYER_SETUP:
    case UI_LAYER_UPDATE:
    case UI_LAYER_ASK: return S | N;
    default: return 0;
    }
}

bool ui_layers_holds_standby(ui_layers_t open)
{
    return (open & (U | H)) != 0;
}

int ui_layers_rank(int layer)
{
    return layer;
}

bool ui_layers_takes_touches(int layer)
{
    return layer != UI_LAYER_TOAST;
}
