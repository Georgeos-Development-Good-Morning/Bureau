// Standby: a full-screen clock for when nobody is using the board.
//
//   digital                                   analog
//   Wednesday, November 25                    ╭────────╮  Wednesday
//   10:41                                     │  ╲  │  │  November 25
//                                             │   ●   │  ☁ -3° Snow
//   ☁ -3° Snow │ 🔔 Dentist │ ▣ Midnight City ╰────────╯  🔔 Dentist, tomorrow
//                                                         ▣ Midnight City
//
// Opens after two idle minutes (SET_AMBIENT; ui.c decides) or from a long press
// on Home's clock. Any touch closes it, and that touch reaches nothing
// underneath: Standby is a clickable sheet on the top layer, closed on release.
// During the night hours (CONFIG_BUREAU_NIGHT_*) it turns dim red on black,
// without artwork, colourful weather icons or a second hand.
//
// A Claude Code session waiting for a permission decision adds one quiet line at the top
// ("bureau needs approval · Bash"), in amber (dim red at night), and nothing else changes.
// Under do not disturb that line stays away and a small moon sits in the top-right corner.
//
// Morning summary (SET_MORNING, SETN_MORNING_START..END, never at night): the bottom row
// becomes a set of cards, greeting and date on top:
//
//   Good morning · Wednesday, November 25
//   7:30
//   [ WEATHER   ][ TODAY        ][ BUS 105    ][ SHOPPING ]
//   [ -3°   ☁   ][ Invoice due  ][ 4 min   ▣  ][ 7     ▣  ]
//   [ Snow      ][ TOMORROW     ][ Du Parc N  ][ to buy   ]
//   [ High · Low][ Dentist      ][ then 9 min ][ Milk, ...]
//
// A card with nothing to say (no event today or tomorrow, no bus, an empty list, the
// computer away) is left out and the others close up; with none left, the usual row
// comes back. The analog face lists the same things beside the dial. The cards change
// at most once a minute, with the clock, whatever arrives in between.
//
// The words, tones and row positions are the ambient view's (ui_ambient_view.h); this file
// builds the objects, measures text and paints the answer.
//
// Cheap on purpose: built when opened and deleted when closed; it changes at
// most once a second (the analog second hand, whose object only covers the
// hand) and otherwise once a minute (the time label). Nothing animates.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "shopping.h"
#include "ui_ambient_view.h"
#include "ui_internal.h"
#include "ui_transit_view.h"

#define DIAL    368
#define DIAL_CX (48 + DIAL / 2)
#define DIAL_CY 240

enum { C_WEATHER = UI_AMB_C_WEATHER, C_AGENDA = UI_AMB_C_AGENDA, C_MUSIC = UI_AMB_C_MUSIC, C_COUNT = UI_AMB_C_COUNT };

typedef struct {
    lv_obj_t *box, *icon, *line1, *line2, *art;
} comp_t;

// Morning summary cards.
enum { M_WEATHER = UI_AMB_M_WEATHER, M_AGENDA = UI_AMB_M_AGENDA, M_BUS = UI_AMB_M_BUS, M_SHOP = UI_AMB_M_SHOP,
       M_COUNT = UI_AMB_M_COUNT };
#define M_ROWS UI_AMB_M_ROWS
typedef struct {
    lv_obj_t *box, *icon, *cap, *main, *unit, *sub, *sub2;
    lv_obj_t *row[M_ROWS], *when[M_ROWS];
} card_t;

static struct {
    lv_obj_t *root;
    bool night, analog;
    ui_ambient_pal_t pal;
    int last_min, last_sec, wx_drawn;
    // digital
    lv_obj_t *time, *ampm;
    // analog
    lv_obj_t *hour, *min, *sec, *cap;
    lv_obj_t *date, *date2;
    comp_t c[C_COUNT];
    lv_obj_t *div[2];
    lv_obj_t *alert, *alert_text, *moon;
    // morning summary
    bool morning, summary;  // the window is open / the cards are shown (something to say)
    card_t m[M_COUNT];
    int m_wx_drawn;  // the weather card's icon (kind * 2 + day), -1 none
} A;

static void summary_refresh(void);

static void close_cb(lv_event_t *e);

bool ui_ambient_active(void) { return A.root != NULL; }

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

// What the ambient view needs besides the model, as things are now.
static ui_ambient_in_t inputs(void)
{
    ui_ambient_in_t in = {
        .m = &g_ui, .night = A.night, .morning = A.morning, .analog = A.analog,
        .agenda = ui_tab_available(UI_TAB_AGENDA), .transit = ui_tab_available(UI_TAB_TRANSIT),
        .shopping = ui_tab_available(UI_TAB_SHOPPING), .transit_age_s = ui_transit_age_s(&g_ui, ui_model_now()),
        .next = ui_countdown_next(), .art = g_art.thumb.data != NULL,
        .shop_count = shopping_count(), .shop_left = shopping_left(), .shop_item = shopping_item,
    };
    return in;
}

// A tone of the ambient view in this Standby's palette.
static uint32_t tone_color(uint8_t tone)
{
    switch (tone) {
    case UI_AMB_TONE_FG2: return A.pal.fg2;
    case UI_AMB_TONE_FG3: return A.pal.fg3;
    case UI_AMB_TONE_HOT: return A.pal.hot;
    case UI_AMB_TONE_ALERT: return A.pal.alert;
    default: return A.pal.fg;
    }
}

// ---- clock ----------------------------------------------------------------------------------
static void hand(lv_obj_t *h, int deg, int len, int tail)
{
    int32_t s = lv_trigo_sin((int16_t)deg), c = lv_trigo_cos((int16_t)deg);
    int x1 = DIAL_CX - (int)((tail * s) >> LV_TRIGO_SHIFT), y1 = DIAL_CY + (int)((tail * c) >> LV_TRIGO_SHIFT);
    int x2 = DIAL_CX + (int)((len * s) >> LV_TRIGO_SHIFT), y2 = DIAL_CY - (int)((len * c) >> LV_TRIGO_SHIFT);
    ui_line_set(h, x1, y1, x2, y2);
}

static void date_refresh(const struct tm *tm)
{
    char focus[40] = "", line1[96], line2[96];
    // A focus session counts down where the greeting goes (short beside the dial: a big font).
    if (ui_clock_of(tm).set) ui_focus_text(focus, sizeof(focus), A.analog);
    ui_ambient_in_t in = inputs();
    ui_ambient_date(&in, tm, focus, line1, sizeof(line1), line2, sizeof(line2));
    set_text(A.date, line1);
    if (A.date2) set_text(A.date2, line2);
}

static void clock_refresh(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    bool set = ui_clock_of(&tm).set;
    int minute = set ? tm.tm_hour * 60 + tm.tm_min : -1;
    if (A.analog) {
        int hour_deg, min_deg, sec_deg;
        ui_ambient_hands(&tm, &hour_deg, &min_deg, &sec_deg);
        // The second hand moves every second; the others only when the minute turns.
        if (A.sec && set && tm.tm_sec != A.last_sec) hand(A.sec, sec_deg, 164, 30);
        A.last_sec = tm.tm_sec;
        if (minute == A.last_min) return;
        A.last_min = minute;
        if (set) {
            hand(A.hour, hour_deg, 104, 18);
            hand(A.min, min_deg, 152, 22);
        }
        ui_show(A.hour, set);
        ui_show(A.min, set);
        date_refresh(&tm);
        if (A.morning) summary_refresh();
        return;
    }
    if (minute == A.last_min) return;
    A.last_min = minute;
    char buf[16];
    ui_clock_text(buf, sizeof(buf), NULL);
    set_text(A.time, buf);
    lv_obj_set_style_text_color(A.time, UI_HEX(set ? A.pal.fg : A.pal.fg3), 0);
    bool ampm = set && !g_ui.set.on[SET_CLOCK_24H];
    ui_show(A.ampm, ampm);
    if (ampm) set_text(A.ampm, tm.tm_hour < 12 ? "AM" : "PM");
    // Centred, AM / PM included.
    int tw = lv_text_get_width(buf, strlen(buf), ui_font_clock(), -4);
    int aw = ampm ? 12 + lv_text_get_width(lv_label_get_text(A.ampm), 2, FT.metric, 0) : 0;
    lv_obj_set_x(A.time, (UI_SCREEN_W - tw - aw) / 2);
    if (ampm) lv_obj_align_to(A.ampm, A.time, LV_ALIGN_OUT_RIGHT_BOTTOM, 12, -40);
    date_refresh(&tm);
    lv_obj_align(A.date, LV_ALIGN_TOP_MID, 0, 44);
    if (A.morning) summary_refresh();
}

// ---- complications: weather, next event, what is playing ------------------------------------
static void comp_make(comp_t *c, int i)
{
    c->box = ui_box(A.root);
    c->icon = ui_box(c->box);
    c->art = NULL;
    if (i == C_MUSIC) {
        // The cover in a frame that rounds its corners.
        c->art = ui_box(c->box);
        lv_obj_set_size(c->art, UI_THUMB, UI_THUMB);
        lv_obj_set_style_radius(c->art, 14, 0);
        lv_obj_set_style_clip_corner(c->art, true, 0);
        lv_obj_align(c->art, LV_ALIGN_LEFT_MID, 0, 0);
        lv_obj_set_size(lv_image_create(c->art), UI_THUMB, UI_THUMB);
    }
    if (i == C_AGENDA) lv_obj_center(ui_icon(c->icon, UI_GLYPH_BELL, 32, A.pal.fg2));
    if (i == C_MUSIC) lv_obj_center(ui_icon(c->icon, UI_GLYPH_MUSIC, 32, A.pal.fg2));
    lv_obj_set_size(c->icon, i == C_MUSIC ? UI_THUMB : 56, i == C_MUSIC ? UI_THUMB : 56);
    lv_obj_align(c->icon, LV_ALIGN_LEFT_MID, 0, 0);
    if (i == C_MUSIC) {
        lv_obj_set_style_radius(c->icon, 14, 0);
        lv_obj_set_style_bg_opa(c->icon, LV_OPA_COVER, 0);
        lv_obj_set_style_bg_color(c->icon, UI_HEX(A.night ? A.pal.dial : 0x1A1D24), 0);
    }
    c->line1 = ui_label(c->box, i == C_WEATHER ? FT.metric : FT.heading, A.pal.fg, "");
    c->line2 = ui_label(c->box, FT.label, A.pal.fg2, "");
}

static void comp_refresh(int i, const ui_ambient_comp_t *v)
{
    comp_t *c = &A.c[i];
    if (i == C_WEATHER) {
        // At night the coloured icon stays out: dim red text only.
        if (!A.night && A.wx_drawn != v->wx_key) {
            A.wx_drawn = v->wx_key;
            if (v->wx_kind >= 0) ui_wx_icon(c->icon, 56, v->wx_kind, v->wx_day, A.pal.bg);
            else lv_obj_clean(c->icon);
        }
        set_text(c->line1, v->line1);
        set_text(c->line2, v->line2);
    } else if (i == C_AGENDA) {
        set_text(c->line1, v->line1);
        set_text(c->line2, v->line2);
        lv_obj_set_style_text_color(c->line2, UI_HEX(tone_color(v->line2_tone)), 0);
    } else {
        set_text(c->line1, v->line1);
        set_text(c->line2, v->line2);
        if (v->art) lv_image_set_src(lv_obj_get_child(c->art, 0), &g_art.thumb);
        ui_show(c->art, v->art);
        ui_show(c->icon, !v->art);
    }
}

static int comp_text_w(const comp_t *c)
{
    int w = 0;
    for (int k = 0; k < 2; k++) {
        lv_obj_t *l = k ? c->line2 : c->line1;
        const char *t = lv_label_get_text(l);
        int lw = lv_text_get_width(t, strlen(t), lv_obj_get_style_text_font(l, 0), 0);
        if (lw > w) w = lw;
    }
    return w;
}

// Lays the shown complications out: a centred row under the digital clock, each as wide as
// its text (within reason), or a column beside the dial.
static void comp_layout(void)
{
    ui_ambient_in_t in = inputs();
    int shown[C_COUNT], n = 0, natural[C_COUNT], xs[C_COUNT], ws[C_COUNT];
    for (int i = 0; i < C_COUNT; i++) {
        ui_ambient_comp_t v;
        ui_ambient_comp(&in, i, A.summary, &v);
        ui_show(A.c[i].box, v.shown);
        if (!v.shown) continue;
        comp_refresh(i, &v);
        shown[n++] = i;
    }
    for (int k = 0; k < n; k++) {
        const comp_t *c = &A.c[shown[k]];
        bool icon = !(shown[k] == C_WEATHER && A.night);
        int iw = !icon ? 0 : shown[k] == C_MUSIC ? UI_THUMB + 16 : 56 + 14;
        natural[k] = iw + comp_text_w(c) + 4;
    }
    if (!A.analog) ui_ambient_comp_row(natural, n, UI_SCREEN_W, xs, ws);
    for (int k = 0; k < 2; k++) ui_show(A.div[k], false);
    for (int k = 0; k < n; k++) {
        comp_t *c = &A.c[shown[k]];
        bool icon = !(shown[k] == C_WEATHER && A.night);
        int iw = !icon ? 0 : shown[k] == C_MUSIC ? UI_THUMB + 16 : 56 + 14;
        int x, w, y, h = shown[k] == C_MUSIC ? UI_THUMB : 64;
        if (A.analog) {
            // A column beside the dial, centred with the date above it.
            int top = ui_ambient_column_top(n, UI_SCREEN_H);
            if (k == 0) {
                lv_obj_set_y(A.date, top);
                lv_obj_set_y(A.date2, top + 42);
                lv_obj_set_style_text_font(A.date2, FT.title, 0);  // the summary may have used a smaller one
            }
            x = 470;
            w = UI_SCREEN_W - x - 32;
            y = top + 118 + k * 92;
        } else {
            x = xs[k];
            w = ws[k];
            y = 352 + (UI_THUMB - h) / 2;
            if (k > 0) {
                lv_obj_t *d = A.div[k - 1];
                ui_show(d, true);
                lv_obj_set_pos(d, x - UI_AMB_COMP_GAP / 2 - 1, 352 + (UI_THUMB - 48) / 2);
            }
        }
        lv_obj_set_pos(c->box, x, y);
        lv_obj_set_size(c->box, w, h);
        int tw = w - iw;
        ui_one_line(c->line1, tw);
        ui_one_line(c->line2, tw);
        int h1 = lv_font_get_line_height(lv_obj_get_style_text_font(c->line1, 0)), h2 = lv_font_get_line_height(FT.label);
        int ty = (h - h1 - h2 - 2) / 2;
        lv_obj_set_pos(c->line1, iw, ty);
        lv_obj_set_pos(c->line2, iw, ty + h1 + 2);
    }
}

// ---- morning summary ------------------------------------------------------------------------
#define M_H      150  // a card (digital)
#define M_Y      (UI_SCREEN_H - 32 - M_H)
#define M_COL_X  470  // the column beside the dial (analog)

static void card_make(card_t *c, int i)
{
    const ui_ambient_pal_t *p = &A.pal;
    c->box = ui_box(A.root);
    if (!A.analog) {
        lv_obj_set_style_bg_color(c->box, UI_HEX(p->dial), 0);
        lv_obj_set_style_bg_opa(c->box, LV_OPA_COVER, 0);
        lv_obj_set_style_radius(c->box, UI_R_CARD, 0);
        lv_obj_set_style_pad_all(c->box, UI_PAD_CARD, 0);
    }
    c->icon = ui_box(c->box);
    int is = A.analog ? 44 : 36;
    lv_obj_set_size(c->icon, is, is);
    static const int GLYPH[M_COUNT] = {-1, UI_GLYPH_BELL, UI_GLYPH_BUS, UI_GLYPH_BASKET};
    if (GLYPH[i] >= 0) lv_obj_center(ui_icon(c->icon, GLYPH[i], A.analog ? 32 : 26, p->fg2));
    c->cap = A.analog ? NULL : ui_label(c->box, FT.caption, p->fg2, "");
    if (c->cap) lv_obj_set_style_text_letter_space(c->cap, 1, 0);
    if (i == M_AGENDA) {
        for (int k = 0; k < M_ROWS; k++) {
            c->row[k] = ui_label(c->box, FT.label, p->fg, "");
            c->when[k] = ui_label(c->box, FT.caption, p->fg2, "");
            if (!A.analog) lv_obj_set_style_text_letter_space(c->when[k], 1, 0);
        }
        return;
    }
    c->main = ui_label(c->box, A.analog ? FT.heading : FT.metric, p->fg, "");
    c->unit = ui_label(c->box, FT.label, p->fg2, "");
    c->sub = ui_label(c->box, FT.label, A.analog ? p->fg2 : p->fg, "");
    c->sub2 = A.analog ? NULL : ui_label(c->box, FT.caption, p->fg2, "");
}

// Fills card i from the ambient view; false when it has nothing to say.
static bool card_fill(int i)
{
    card_t *c = &A.m[i];
    const ui_ambient_pal_t *p = &A.pal;
    ui_ambient_in_t in = inputs();
    ui_ambient_card_t v;
    ui_ambient_card(&in, i, &v);
    if (!v.on) return false;
    if (i == M_WEATHER && A.m_wx_drawn != v.wx_key) {
        A.m_wx_drawn = v.wx_key;
        lv_obj_clean(c->icon);
        if (v.wx_kind >= 0) ui_wx_icon(c->icon, A.analog ? 44 : 36, v.wx_kind, v.wx_day, A.analog ? p->bg : p->dial);
    }
    if (c->cap) {
        set_text(c->cap, v.cap);
        ui_text_color(c->cap, tone_color(v.cap_tone));
    }
    if (i == M_AGENDA) {
        for (int k = 0; k < M_ROWS; k++) {
            bool on = k < v.n_rows;
            ui_show(c->row[k], on);
            if (!on) {
                ui_show(c->when[k], false);
                continue;
            }
            set_text(c->row[k], v.row[k].title);
            ui_show(c->when[k], v.row[k].when_shown);
            if (v.row[k].when) {
                set_text(c->when[k], v.row[k].when);
                ui_text_color(c->when[k], tone_color(v.row[k].when_tone));
            }
        }
        return true;
    }
    set_text(c->main, v.main);
    ui_text_color(c->main, tone_color(v.main_tone));
    set_text(c->unit, v.unit);
    set_text(c->sub, v.sub);
    ui_text_color(c->sub, tone_color(v.sub_tone));
    if (c->sub2) {
        set_text(c->sub2, v.sub2);
        ui_text_color(c->sub2, tone_color(v.sub2_tone));
    }
    return true;
}

static int text_h(const lv_font_t *f) { return lv_font_get_line_height(f); }

// Digital: a card's insides, w x M_H.
static void card_place_digital(card_t *c, int i, int w)
{
    int cw = w - 2 * UI_PAD_CARD;
    ui_one_line(c->cap, cw);
    lv_obj_set_pos(c->cap, 0, 0);
    // The icon beside the big value; the agenda's rows need the width instead.
    ui_show(c->icon, i != M_AGENDA);
    lv_obj_align(c->icon, LV_ALIGN_TOP_RIGHT, 2, 24);
    if (i == M_AGENDA) {
        int y = 26;
        for (int k = 0; k < M_ROWS; k++) {
            if (lv_obj_has_flag(c->row[k], LV_OBJ_FLAG_HIDDEN)) continue;
            bool heading = !lv_obj_has_flag(c->when[k], LV_OBJ_FLAG_HIDDEN);
            // What doesn't fit under the headings stays out (at most one, with three events).
            if (y + (heading ? 30 : 0) + text_h(FT.label) > M_H - 2 * UI_PAD_CARD + 2) {
                ui_show(c->row[k], false);
                ui_show(c->when[k], false);
                continue;
            }
            if (heading) {
                ui_one_line(c->when[k], cw);
                lv_obj_set_pos(c->when[k], 0, y + 6);
                y += 30;
            }
            ui_one_line(c->row[k], cw);
            lv_obj_set_pos(c->row[k], 0, y);
            y += 28;
        }
        return;
    }
    lv_obj_set_pos(c->main, -1, 22);
    const char *m = lv_label_get_text(c->main);
    int mw = lv_text_get_width(m, strlen(m), FT.metric, 0);
    lv_obj_set_pos(c->unit, mw + 6, 22 + text_h(FT.metric) - text_h(FT.label) - 4);
    ui_one_line(c->sub, cw);
    lv_obj_set_pos(c->sub, 0, 72);
    ui_one_line(c->sub2, cw);
    lv_obj_set_pos(c->sub2, 0, 96);
}

// Analog: a row beside the dial, icon then text; returns its height.
static int card_place_analog(card_t *c, int i, int y)
{
    int w = UI_SCREEN_W - M_COL_X - 32, tx = 44 + UI_SP_M, tw = w - tx;
    lv_obj_set_pos(c->box, M_COL_X, y);
    lv_obj_set_width(c->box, w);
    int h;
    if (i == M_AGENDA) {
        int n = 0;
        for (int k = 0; k < M_ROWS; k++) {
            if (lv_obj_has_flag(c->row[k], LV_OBJ_FLAG_HIDDEN)) continue;
            const char *t = lv_label_get_text(c->when[k]);
            int ww = lv_text_get_width(t, strlen(t), FT.caption, 0) + UI_SP_S;
            lv_obj_align(c->when[k], LV_ALIGN_TOP_RIGHT, 0, n * 28 + 2);
            ui_one_line(c->row[k], tw - ww);
            lv_obj_set_pos(c->row[k], tx, n * 28);
            n++;
        }
        h = n * 28 - 6;
    } else {
        ui_one_line(c->main, tw);
        lv_obj_set_pos(c->main, tx, 0);
        bool sub = lv_label_get_text(c->sub)[0] != 0;
        ui_show(c->sub, sub);
        ui_one_line(c->sub, tw);
        lv_obj_set_pos(c->sub, tx, text_h(FT.heading) + 2);
        h = sub ? text_h(FT.heading) + 2 + text_h(FT.label) : text_h(FT.heading);
    }
    if (h < 44) h = 44;
    lv_obj_set_height(c->box, h);
    lv_obj_set_pos(c->icon, 0, (h > 52 ? 0 : (h - 44) / 2));
    return h;
}

// Fills the cards and lays out the ones with something to say. With none, the usual row.
static void summary_refresh(void)
{
    int shown[M_COUNT], n = 0;
    for (int i = 0; i < M_COUNT; i++) {
        bool on = card_fill(i);
        ui_show(A.m[i].box, on);
        if (on) shown[n++] = i;
    }
    bool was = A.summary;
    A.summary = n > 0;
    if (was != A.summary) comp_layout();
    if (!n) return;
    if (A.analog) {
        // The greeting and date, then the rows, centred as a block beside the dial.
        int hs[M_COUNT], total = 84;
        for (int k = 0; k < n; k++) {
            hs[k] = card_place_analog(&A.m[shown[k]], shown[k], 0);
            total += 22 + hs[k];
        }
        int y = (UI_SCREEN_H - total) / 2;
        lv_obj_set_pos(A.date, M_COL_X, y);
        lv_obj_set_pos(A.date2, M_COL_X, y + 44);
        lv_obj_set_style_text_font(A.date2, FT.heading, 0);  // the whole date, weekday included
        ui_one_line(A.date2, UI_SCREEN_W - M_COL_X - 24);
        y += 84;
        for (int k = 0; k < n; k++) {
            y += 22;
            lv_obj_set_y(A.m[shown[k]].box, y);
            y += hs[k];
        }
        return;
    }
    // Digital: a row of cards under the clock, by weight, at most 300 wide, centred.
    int xs[M_COUNT], ws[M_COUNT];
    ui_ambient_card_row(shown, n, UI_SCREEN_W, xs, ws);
    for (int k = 0; k < n; k++) {
        card_t *c = &A.m[shown[k]];
        lv_obj_set_pos(c->box, xs[k], M_Y);
        lv_obj_set_size(c->box, ws[k], M_H);
        card_place_digital(c, shown[k], ws[k]);
    }
}

static void summary_build(void)
{
    for (int i = 0; i < M_COUNT; i++) card_make(&A.m[i], i);
    A.m_wx_drawn = -1;
    summary_refresh();
}

// ---- alert: a Claude session waits for an answer -------------------------------------------
static void alert_refresh(void)
{
    // Do not disturb: no alert line, a moon in the corner instead (the Claude page still says it).
    ui_show(A.moon, ui_dnd_active());
    int i = ui_ambient_alert(g_ui.online, ui_tab_available(UI_TAB_CLAUDE), ui_dnd_active(), ui_claude_waiting(false));
    ui_show(A.alert, i >= 0);
    if (i < 0) return;
    char buf[96];
    ui_claude_alert_text(buf, sizeof(buf), i, true);
    set_text(A.alert_text, buf);
    // A very long project name ends in "..." on its one line rather than running off the
    // screen or wrapping onto the date.
    int room = UI_SCREEN_W - 2 * 48 - 18;
    if (lv_text_get_width(buf, strlen(buf), FT.label, 0) <= room) {
        lv_label_set_long_mode(A.alert_text, LV_LABEL_LONG_WRAP);
        lv_obj_set_size(A.alert_text, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    } else {
        ui_one_line(A.alert_text, room);
    }
}

// ---- building -------------------------------------------------------------------------------
static void build_digital(void)
{
    A.date = ui_label(A.root, FT.title, A.pal.fg2, "");
    A.time = ui_label(A.root, ui_font_clock(), A.pal.fg, "");
    lv_obj_set_style_text_letter_space(A.time, -4, 0);
    lv_obj_set_y(A.time, 76);
    A.ampm = ui_label(A.root, FT.metric, A.pal.fg2, "");
}

static void build_analog(void)
{
    lv_obj_t *dial = ui_dot(A.root, DIAL, A.pal.dial);
    lv_obj_set_pos(dial, DIAL_CX - DIAL / 2, DIAL_CY - DIAL / 2);
    // Twelve marks; the quarters longer and brighter.
    for (int h = 0; h < 12; h++) {
        bool q = h % 3 == 0;
        lv_obj_t *t = ui_line(A.root, q ? 6 : 4, q ? A.pal.fg2 : A.pal.tick);
        int32_t s = lv_trigo_sin((int16_t)(h * 30)), c = lv_trigo_cos((int16_t)(h * 30));
        int r1 = q ? 146 : 156, r2 = 170;
        ui_line_set(t, DIAL_CX + (int)((r1 * s) >> LV_TRIGO_SHIFT), DIAL_CY - (int)((r1 * c) >> LV_TRIGO_SHIFT),
                    DIAL_CX + (int)((r2 * s) >> LV_TRIGO_SHIFT), DIAL_CY - (int)((r2 * c) >> LV_TRIGO_SHIFT));
    }
    A.hour = ui_line(A.root, 12, A.pal.fg);
    A.min = ui_line(A.root, 8, A.pal.fg);
    A.sec = A.night ? NULL : ui_line(A.root, 3, A.pal.accent);
    A.cap = ui_dot(A.root, 18, A.night ? A.pal.fg : A.pal.accent);
    lv_obj_set_pos(A.cap, DIAL_CX - 9, DIAL_CY - 9);
    lv_obj_t *pin = ui_dot(A.cap, 6, A.pal.bg);
    lv_obj_center(pin);

    A.date = ui_label(A.root, FT.metric, A.pal.fg, "");
    lv_obj_set_pos(A.date, 470, 72);
    A.date2 = ui_label(A.root, FT.title, A.pal.fg2, "");
    lv_obj_set_pos(A.date2, 470, 114);
}

static void build(void)
{
    A.night = ui_night_now();
    A.morning = ui_morning_now();
    A.summary = false;
    A.analog = g_ui.set.on[SET_AMBIENT_ANALOG];
    A.pal = ui_ambient_pal(A.night);
    A.last_min = A.last_sec = -2;
    A.wx_drawn = -1;
    A.date2 = A.sec = NULL;

    A.root = ui_layer_box(UI_LAYER_STANDBY);
    lv_obj_set_size(A.root, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(A.root, UI_HEX(A.pal.bg), 0);
    lv_obj_set_style_bg_opa(A.root, LV_OPA_COVER, 0);
    // Takes every touch, so the one that closes Standby presses nothing underneath.
    lv_obj_add_flag(A.root, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_remove_flag(A.root, LV_OBJ_FLAG_GESTURE_BUBBLE);
    lv_obj_add_event_cb(A.root, close_cb, LV_EVENT_RELEASED, NULL);

    if (A.analog) build_analog();
    else build_digital();
    for (int k = 0; k < 2; k++) {
        A.div[k] = ui_rect(A.root, 0, 0, 2, 48, A.pal.fg3, 1);
        lv_obj_set_style_bg_opa(A.div[k], LV_OPA_50, 0);
    }
    for (int i = 0; i < C_COUNT; i++) comp_make(&A.c[i], i);
    if (A.night) ui_show(A.c[C_WEATHER].icon, false);
    A.alert = ui_hbox(A.root, UI_SP_S);
    lv_obj_align(A.alert, LV_ALIGN_TOP_MID, 0, 10);
    ui_dot(A.alert, 10, A.pal.alert);
    A.alert_text = ui_label(A.alert, FT.label, A.pal.alert, "");
    A.moon = ui_icon(A.root, UI_GLYPH_MOON, 24, A.pal.fg3);
    lv_obj_align(A.moon, LV_ALIGN_TOP_RIGHT, -20, 16);
    if (A.morning) summary_build();
    clock_refresh();
    comp_layout();
    alert_refresh();
}

static void destroy(void)
{
    if (!A.root) return;
    lv_obj_delete(A.root);
    memset(&A, 0, sizeof(A));
}

static void close_async(void *unused)
{
    (void)unused;
    destroy();
}

static void close_cb(lv_event_t *e)
{
    (void)e;
    // Not from inside the object's own event: right after it.
    lv_obj_remove_flag(A.root, LV_OBJ_FLAG_CLICKABLE);
    lv_async_call(close_async, NULL);
}

void ui_ambient_show(bool on)
{
    if (on == (A.root != NULL)) return;
    if (on) {
        ui_layer_going_up(UI_LAYER_STANDBY);
        build();
    } else {
        destroy();
    }
}

void ui_ambient_event(int ev)
{
    if (!A.root) return;
    switch (ev) {
    case UI_EV_TICK:
        // Night or the morning started or ended: build again in the other colours or layout.
        if (ui_night_now() != A.night || ui_morning_now() != A.morning) {
            destroy();
            build();
            return;
        }
        clock_refresh();
        break;
    case UI_EV_WEATHER:
    case UI_EV_AGENDA:
    case UI_EV_TRANSIT:
    case UI_EV_SHOPPING:
        // The cards wait for the minute to turn (they are filled again then).
        if (ev == UI_EV_TRANSIT || ev == UI_EV_SHOPPING) break;
        comp_layout();
        alert_refresh();
        break;
    case UI_EV_LAYOUT:
    case UI_EV_ONLINE:
        // Rare, and they can take a card away (a setting, the computer leaving): at once.
        if (A.morning) summary_refresh();
        comp_layout();
        alert_refresh();
        break;
    case UI_EV_MEDIA:
    case UI_EV_ART:
        comp_layout();
        alert_refresh();
        break;
    case UI_EV_CLAUDE:
    case UI_EV_DND: alert_refresh(); break;
    case UI_EV_FOCUS:
        A.last_min = -1;  // redraw the date line now (it shows the session)
        clock_refresh();
        break;
    case UI_EV_DESTROY: destroy(); break;
    default: break;
    }
}
