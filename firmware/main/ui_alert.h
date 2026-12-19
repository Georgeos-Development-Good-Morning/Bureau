// What a session that just started waiting for the user does, and whether the full screen may
// stay (no LVGL: firmware/tests/test_alert.c). ui.c does what this decides.
//
// Four things can answer a fresh waiting agent, each with its own conditions: a chime, lighting a
// dark screen, a pop-up (the full-screen "Needs you", or a toast when the screen is taken) and
// nothing. Do not disturb allows no pop-up; Standby and the Agents page already say it.
#pragma once

#include <stdbool.h>

typedef struct {
    bool fresh;        // ui_agents_observe() found a session that began waiting
    bool built;        // the pages exist
    bool page;         // this board has the Agents page (the computer offers it)
    bool alerts;       // the "Alerts" setting
    bool full_screen;  // the "Full-screen alerts" setting
    bool standby;      // Standby is up: it shows its own line
    bool on_page;      // the Agents page is the one open
    bool dnd;          // do not disturb
} ui_alert_in_t;

typedef enum {
    UI_POPUP_NONE,
    UI_POPUP_TOAST,
    UI_POPUP_FULL,  // the full-screen question; a toast instead when something else has the screen
} ui_popup_t;

typedef struct {
    bool chime;  // rings wherever the board is (sounds stay quiet under do not disturb by themselves)
    bool wake;   // lights a dark screen (ui_screen_alert_wakes decides whether it may, at night)
    ui_popup_t popup;
} ui_alert_t;

ui_alert_t ui_alert_decide(const ui_alert_in_t *in);

// Whether the full-screen "Needs you" may stay up while the computer still says an agent waits:
// not once the computer has gone, the page is gone or do not disturb came on. (What else has the
// screen is ui_layers.h's.)
bool ui_alert_full_may_stay(bool online, bool page, bool dnd);
