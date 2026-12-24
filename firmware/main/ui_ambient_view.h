// The ambient view: what Standby says, worked out from the model and the time.
//
// No LVGL in here (the host tests drive it, firmware/tests/test_ambient_view.c). Given the model,
// the clock and a few facts the page knows (night, morning, analog, which apps are shown), it
// answers with words, tones and numbers: the date lines, the hands' angles, each complication's
// lines (weather, next event, what is playing), each morning card's texts, whether the alert line
// or the moon shows, and where the complications and the cards go in their row. ui_ambient.c only
// paints the answer (the tones become the Standby palette's colours there) and measures text.
#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <time.h>

#include "shopping.h"
#include "ui_model.h"

// A tone of the Standby palette (ui_ambient_pal_t).
enum {
    UI_AMB_TONE_FG,
    UI_AMB_TONE_FG2,
    UI_AMB_TONE_FG3,
    UI_AMB_TONE_HOT,    // today (dim red text at night instead: FG2)
    UI_AMB_TONE_ALERT,  // old bus times
};

// What the page knows besides the model.
typedef struct {
    const ui_model_t *m;
    bool night, morning, analog;
    bool agenda, transit, shopping;  // those apps are shown (ui_tab_available)
    int transit_age_s;               // ui_transit_age_s()
    const ui_countdown_t *next;      // ui_countdown_next(): the soonest event
    bool art;                        // a cover thumbnail is loaded
    int shop_count, shop_left;       // the shopping list (shopping_count, shopping_left, shopping_item)
    const shop_item_t *(*shop_item)(int index);
} ui_ambient_in_t;

// ---- the clock -------------------------------------------------------------------------------
// The two lines of the date: beside the dial, the weekday (or the focus session, or the morning's
// greeting) and then the date; under the digital clock one line. "Setting the clock..." until it
// is set. `focus`: ui_focus_text (short beside the dial), "" when no session runs.
void ui_ambient_date(const ui_ambient_in_t *in, const struct tm *tm, const char *focus, char *line1, int n1,
                     char *line2, int n2);
// The hands' angles in degrees, clockwise from 12.
void ui_ambient_hands(const struct tm *tm, int *hour, int *minute, int *second);

// ---- complications: under the digital clock, or beside the dial -------------------------------
enum { UI_AMB_C_WEATHER, UI_AMB_C_AGENDA, UI_AMB_C_MUSIC, UI_AMB_C_COUNT };
typedef struct {
    bool shown;
    int wx_kind;          // weather: UI_WX_*, -1 when the forecast left the conditions out
    bool wx_day;
    int wx_key;           // weather: which icon (kind * 2 + day), 99 none: drawn again only when it changes
    char line1[96], line2[96];
    uint8_t line2_tone;   // the event's day: HOT today (not at night), else FG2
    bool art;             // music: the cover (not at night), else the note icon
} ui_ambient_comp_t;
// Complication i (UI_AMB_C_*); `summary`: the morning cards are shown, which take their place.
void ui_ambient_comp(const ui_ambient_in_t *in, int i, bool summary, ui_ambient_comp_t *c);
// The row of `n` complications under the digital clock on a screen `screen_w` wide: each as wide
// as its text (`natural`, icon included; at most 320) or all shrunk alike to fit between 48 px
// margins, centred, 56 apart. x[] and w[] out.
#define UI_AMB_COMP_GAP 56
void ui_ambient_comp_row(const int natural[], int n, int screen_w, int x[], int w[]);
// Beside the dial: the top of the date, with `n` complications under it, centred on a screen
// `screen_h` high (the date takes 118 px, each complication 92).
int ui_ambient_column_top(int n, int screen_h);

// ---- the morning summary -----------------------------------------------------------------------
enum { UI_AMB_M_WEATHER, UI_AMB_M_AGENDA, UI_AMB_M_BUS, UI_AMB_M_SHOP, UI_AMB_M_COUNT };
#define UI_AMB_M_ROWS 3
typedef struct {
    bool on;              // has something to say (else left out, the others close up)
    char cap[96];         // digital: "WEATHER", "TODAY", "BUS 105", "SHOPPING"
    uint8_t cap_tone;
    char main[96];
    uint8_t main_tone;
    char unit[8];         // "min" beside the big number
    char sub[144];
    uint8_t sub_tone;
    char sub2[144];       // digital only
    uint8_t sub2_tone;
    int wx_kind, wx_key;  // weather, as for the complication
    bool wx_day;
    int n_rows;           // agenda: today's and tomorrow's events, soonest first
    struct {
        char title[64];
        bool when_shown;   // analog: the day right of each title; digital: "TOMORROW" over the first of tomorrow's
        const char *when;
        uint8_t when_tone;
    } row[UI_AMB_M_ROWS];
} ui_ambient_card_t;
void ui_ambient_card(const ui_ambient_in_t *in, int i, ui_ambient_card_t *c);
// Digital: the row of the shown cards (`which`, n of them) under the clock on a screen `screen_w`
// wide, by weight, at most 300 wide each, 12 apart, centred. x[] and w[] out.
void ui_ambient_card_row(const int which[], int n, int screen_w, int x[], int w[]);

// ---- the alert line ----------------------------------------------------------------------------
// The session the top line names (ui_claude_waiting(false) is `waiting`), or -1: none while
// offline, without the Agents app, or under do not disturb (the moon shows instead).
int ui_ambient_alert(bool online, bool agents, bool dnd, int waiting);
