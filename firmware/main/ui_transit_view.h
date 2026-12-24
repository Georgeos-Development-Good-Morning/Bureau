// The transit view: how metro lines and bus times read on the board.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_transit_view.c). Given the
// model and how old its last `transit` message is, it answers which bus comes first, the words
// for its minutes and the ones after, whether those minutes are out of date, and each metro
// line's name, status and tone. The Transit page, Home's tile and Standby's bus card only paint
// the answer, so the same bus reads the same everywhere.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_model.h"

// Bus times are "minutes from when they were sent", about once a minute: older than this
// (seconds since the last `transit`) they go grey and say how old they are.
#define UI_TRANSIT_STALE_S 150

// How old the buses are: the reading's own age when it was sent (`age_s`) plus the seconds since the
// last `transit` message, `now` being the model's clock; -1 when none has come since the computer
// connected. Every judgement of age (the page, Home, Standby) asks this.
int ui_transit_age_s(const ui_model_t *m, uint32_t now);

// ---- buses -----------------------------------------------------------------------------------
// The bus that leaves first; NULL when none is coming or the buses are switched off in Settings.
const ui_transit_dep_t *ui_transit_next(const ui_model_t *m);

enum {
    UI_BUS_TONE_SOON,  // ordinary text
    UI_BUS_TONE_NOW,   // leaving within a minute
    UI_BUS_TONE_GREY,  // out of date, or none coming
};
typedef struct {
    char min[16];      // "7", "Now" (arriving: a word, not "<1"), or a dash when none is coming
    bool unit;         // `min` is a number: show "min" after it
    uint8_t tone;      // of `min`: UI_BUS_TONE_*
    char then[40];     // "then 12 min" / "then 12, 25 min", "" when there is no later one
    bool stale;        // out of date: `old` says how old
    char old[24];      // "3 min old", "" while fresh
} ui_transit_bus_t;
// `later`: how many of the departures after the first `then` names (1 or 2).
void ui_transit_bus(const ui_transit_dep_t *d, int age_s, int later, ui_transit_bus_t *b);
// The same freshness for a whole list: true when stale, and its text ("Live" while fresh).
bool ui_transit_fresh_text(char *buf, int n, int age_s);

// ---- metro -----------------------------------------------------------------------------------
// The lines in the order they are listed: "1" Green, "2" Orange, "4" Yellow, "5" Blue.
extern const char *const UI_METRO_ID[UI_TRANSIT_LINES];
extern const char *const UI_METRO_NAME[UI_TRANSIT_LINES];

typedef struct {
    const ui_transit_line_t *line;  // what the companion said of it, NULL: nothing
    int status;                     // UI_LINE_*
    const char *text;               // "Normal service", the disruption's text, "Status unavailable"
} ui_transit_metro_t;
// Line i of UI_METRO_ID.
void ui_transit_metro(const ui_transit_t *t, int i, ui_transit_metro_t *v);
// A disruption worth an alert: its index in t->lines, -1 when none (or the metro is switched off).
int ui_transit_alert(const ui_model_t *m);
// "Orange line disrupted" for that index.
void ui_transit_alert_text(const ui_model_t *m, int line, char *buf, int n);

// "All apps": "Disruption" (an alert), "Normal service" when every line of UI_METRO_ID says so
// (a line not reported is not normal), else "". True when it is a disruption.
bool ui_transit_line(const ui_model_t *m, char *buf, int n);
