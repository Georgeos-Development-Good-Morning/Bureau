// The Agenda view: how countdowns and watched websites read, on the Agenda page, Home's tile and
// "All apps".
//
// No LVGL in here (the host tests drive it, firmware/tests/test_agenda_view.c). Given an event,
// a site or the model with the time now, it answers with texts and tones; ui_agenda.c and
// ui_home.c only paint them (the tones become theme colours there). Unknown is a dash, never 0.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_model.h"
#include "ui_summary.h"

struct tm;

#define UI_AGENDA_SLOW_MS 1000  // a site that took this long to answer is up, but slow (amber)

enum {
    UI_AG_TONE_TEXT,
    UI_AG_TONE_TEXT2,
    UI_AG_TONE_TEXT3,  // unknown
    UI_AG_TONE_OK,
    UI_AG_TONE_WARN,
    UI_AG_TONE_HOT,
    UI_AG_TONE_AGENDA,  // the Agenda's identity colour
    UI_AG_TONE_FG,      // the tile's own text colour
};

// ---- an event (a row of "COMING UP") ---------------------------------------------------------
typedef struct {
    int days;           // left, < 0 unknown
    uint8_t hi;         // 0, or HOT (today) / WARN (tomorrow): the leaf filled, the row tinted
    const char *mon;    // "DEC"; "" without a month
    char day[8];        // "5", or a dash without a date
    bool day_known;
    char when[48];      // "Today", "Tomorrow", the weekday, "In 5 days" (no clock), or a dash
    uint8_t when_tone;  // `hi`, TEXT3 when nothing is known, else TEXT2
    bool when_big;      // today and tomorrow: the larger font
    bool num_shown;     // the days on the right (not today or tomorrow: the row says it)
    bool unit_shown;
    bool num_known;     // else a dash
    char num[12];
    uint8_t num_tone;   // TEXT within a week, else TEXT2
    const char *unit;   // "day" / "days"
} ui_agenda_event_t;
// `now`: the local time (the clock may not be set: no weekday is named then).
void ui_agenda_event(const ui_countdown_t *e, const struct tm *now, ui_agenda_event_t *v);

// ---- a website (a row of "WEBSITES") ---------------------------------------------------------
typedef struct {
    uint8_t dot;          // OK, WARN (slow, or the check failed), HOT (down)
    bool down;            // the row turns red, says it in a pill, and its dot pulses
    bool ms_shown;        // the time it took (not when down)
    char ms[16];          // "212 ms", or a dash
    uint8_t ms_tone;      // WARN slow, TEXT3 check failed, else TEXT2
    const char *detail;   // "Up", "Up · slow", "Not answering", "Check failed"
    uint8_t detail_tone;  // HOT down, WARN slow or failed, else TEXT2
} ui_agenda_site_t;
void ui_agenda_site(const ui_site_t *s, ui_agenda_site_t *v);
// The card's chip: "2 down", "1 not checked", "Up", "All 3 up"; its dot's tone and its text's.
void ui_agenda_sites_chip(const ui_sites_t *s, int n_sites, char *buf, int n, uint8_t *dot, uint8_t *text);

// ---- Home's tile and "All apps" --------------------------------------------------------------
typedef struct {
    const char *caption;  // "Up next" (an event) or "Websites"
    bool today;           // the word "Today" is the hero, in the largest size that fits
    bool known;           // else a dash and no unit
    char num[12];         // "3" (days), "2" (sites down or up)
    const char *unit;     // "day", "days", "down", "up"; NULL with no number
    uint8_t num_tone;     // HOT (today, or down), AGENDA (three days or fewer), FG
    char title[64];       // the event's title, or the first site down / "1 not checked" / "All answering"
} ui_agenda_tile_t;
// `next`: ui_countdown_next() (NULL: only websites); `sites`: ui_summary_sites().
void ui_agenda_tile(const ui_model_t *m, const ui_countdown_t *next, const struct tm *now, const ui_sites_t *sites,
                    ui_agenda_tile_t *v);
// "All apps": "2 down", else the next event's "Today" / "Tomorrow" / "In 5 days"; "" when neither.
void ui_agenda_line(const ui_countdown_t *next, const struct tm *now, const ui_sites_t *sites, char *buf, int n);
