// Shared components, styled from the design tokens (ui_theme.h).
//
// Rules every component follows, so pages built from them stay cheap to draw
// on the ESP32-S3 and look like one product:
//   - flat fills, no borders or outlines on cards, no shadows, no blur;
//   - the only gradient is Aurora's weather sky;
//   - press feedback is a colour change (never a scale transform);
//   - touch targets are at least UI_TAP (48 px);
//   - an unknown value shows UI_DASH in TK.text3, never "0".
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "lvgl.h"
#include "ui_layout.h"  // ui_grid_cell(): the balanced 1-6 grid (pure, host-tested)
#include "ui_model.h"   // UI_CHART_POINTS
#include "ui_theme.h"

// ---- primitives -----------------------------------------------------------------------------
lv_obj_t *ui_box(lv_obj_t *parent);                 // transparent, no padding, no scrolling, not clickable
lv_obj_t *ui_hbox(lv_obj_t *parent, int gap);       // children left to right, centred vertically
lv_obj_t *ui_vbox(lv_obj_t *parent, int gap);       // children top to bottom
lv_obj_t *ui_rect(lv_obj_t *parent, int x, int y, int w, int h, uint32_t color, int radius);
lv_obj_t *ui_dot(lv_obj_t *parent, int size, uint32_t color);
lv_obj_t *ui_label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text);
// Width (px or LV_PCT) and one line ending in "..." when too long.
void ui_one_line(lv_obj_t *label, int32_t width);
// The largest of `fonts` (largest first) in which `text` fits `width` on one line.
const lv_font_t *ui_fit_font(const char *text, const lv_font_t *const *fonts, int n, int width);
// Greys a control out and stops it taking taps (or gives it back).
void ui_enable(lv_obj_t *obj, bool enabled);
void ui_text_color(lv_obj_t *obj, uint32_t color);
void ui_bg(lv_obj_t *obj, uint32_t color);
void ui_show(lv_obj_t *obj, bool visible);
// Colour change while pressed, fading back on release.
void ui_press_style(lv_obj_t *obj, uint32_t rest, uint32_t pressed);

// ---- surfaces -------------------------------------------------------------------------------
// A card on an app page: TK.surface, UI_R_CARD corners, UI_PAD_CARD inside.
lv_obj_t *ui_card(lv_obj_t *parent);
// A Home tile in its identity's palette (ui_pal). Tapping it opens `tab` (-1: not a door).
lv_obj_t *ui_tile(lv_obj_t *parent, int identity, int tab);
// A full-width row (at y, h tall) that lays cards out left to right with UI_GAP between;
// give each card lv_obj_set_flex_grow(). Hidden cards leave and the others take the room.
lv_obj_t *ui_card_row(lv_obj_t *parent, int y, int h);
// Small heading at the top of a card or tile, e.g. "NEXT BUSES" (caption font, letter-spaced).
lv_obj_t *ui_section(lv_obj_t *parent, const char *text, uint32_t color);

// ---- values ---------------------------------------------------------------------------------
// A number with its unit sitting on the same baseline ("23" "%").
typedef struct {
    lv_obj_t *value, *unit;
    uint32_t color;
} ui_metric_t;
void ui_metric_make(ui_metric_t *m, lv_obj_t *parent, const lv_font_t *font, const lv_font_t *unit_font,
                    uint32_t color);
// value NULL = unknown: shows UI_DASH in TK.text3 and hides the unit.
void ui_metric_set(ui_metric_t *m, const char *value, const char *unit);
void ui_metric_color(ui_metric_t *m, uint32_t color);
void ui_metric_pos(ui_metric_t *m, int x, int y);  // top-left of the number
// Shows UI_DASH (stale) or the text, in the matching colour.
void ui_value_text(lv_obj_t *label, const char *text_or_null, uint32_t color);

// A status pill: a coloured dot and a short text ("Connected").
lv_obj_t *ui_pill(lv_obj_t *parent, uint32_t dot_color, const char *text);
void ui_pill_set(lv_obj_t *pill, uint32_t dot_color, const char *text);

// A small status chip: an 8 px dot and a caption, 6 px apart ("Live", "Sent", "2 down").
// pad_ver >= 0: on a pill (10 px either side, pad_ver above and below, TK.bg until
// ui_chip_bg); < 0: bare, on whatever is behind it.
typedef struct {
    lv_obj_t *obj, *dot, *text;
} ui_chip_t;
void ui_chip_make(ui_chip_t *c, lv_obj_t *parent, int pad_ver);
void ui_chip_set(ui_chip_t *c, uint32_t dot_color, const char *text, uint32_t text_color);
void ui_chip_bg(ui_chip_t *c, uint32_t bg);

// A 0-100 bar on a track.
lv_obj_t *ui_bar(lv_obj_t *parent, uint32_t color, uint32_t track);
// A ring gauge (no knob, not clickable), 0-100, starting at `rotation` degrees, spanning `sweep`.
lv_obj_t *ui_arc(lv_obj_t *parent, int size, int width, int rotation, int sweep, uint32_t color, uint32_t track);
void ui_arc_set(lv_obj_t *arc, int pct);  // < 0: empty
// A small line chart without axes. Push values 0-100 (or LV_CHART_POINT_NONE).
lv_obj_t *ui_sparkline(lv_obj_t *parent, int w, int h, int points, uint32_t color);
// Copies UI_CHART_POINTS samples (0-100, 255 = none; oldest first) into a series.
// Call lv_chart_refresh() afterwards.
void ui_chart_history(lv_obj_t *chart, lv_chart_series_t *ser, const uint8_t *hist);

// ---- controls -------------------------------------------------------------------------------
enum {
    UI_BTN_PRIMARY,    // the one main action: accent fill
    UI_BTN_SECONDARY,  // TK.surface2 fill
    UI_BTN_GHOST,      // no fill until pressed
};
// A round icon button (size >= UI_TAP). Returns the button; its label is ui_btn_label().
lv_obj_t *ui_icon_btn(lv_obj_t *parent, const char *symbol, int size, int kind, lv_event_cb_t cb, void *user);
lv_obj_t *ui_btn_label(lv_obj_t *btn);
void ui_btn_colors(lv_obj_t *btn, uint32_t bg, uint32_t fg, uint32_t pressed);
// A pill-shaped text button, UI_TAP tall.
lv_obj_t *ui_button(lv_obj_t *parent, const char *text, int kind, lv_event_cb_t cb, void *user);
// A switch that only shows a state (the row around it takes the tap).
lv_obj_t *ui_toggle(lv_obj_t *parent, bool on);
void ui_toggle_set(lv_obj_t *sw, bool on);
// A slider with a big grab area; it never starts a page swipe.
lv_obj_t *ui_slider(lv_obj_t *parent, uint32_t color, int min, int max);
// A thick bar that fills from the left (a brightness level, 1-100): h tall, the level
// written inside the fill once it is wide enough (ui_fill_slider_text), a thin grip at the
// end of the fill. Colour it with LV_PART_MAIN (track), _INDICATOR (fill), _KNOB (grip).
// Dragging it never changes page.
lv_obj_t *ui_fill_slider(lv_obj_t *parent, int h);
// Writes "v %" in the fill (in `on_fill`) or just after its end (in `off_fill`); `w` is the
// bar's width.
void ui_fill_slider_text(lv_obj_t *slider, int v, int w, uint32_t on_fill, uint32_t off_fill);
// A row of mutually exclusive choices. `cb` gets the index as user data (intptr_t)
// and the row repaints itself; call ui_segmented_set to change it from outside.
lv_obj_t *ui_segmented(lv_obj_t *parent, const char *const *items, int n, int selected, lv_event_cb_t cb);
void ui_segmented_set(lv_obj_t *seg, int selected);

// A full-width tappable row (UI_TAP_L tall): title on the left, optional
// detail on the right (ui_row_detail). cb may be NULL.
lv_obj_t *ui_list_row(lv_obj_t *parent, const char *title, lv_event_cb_t cb, void *user);
lv_obj_t *ui_row_title(lv_obj_t *row);
lv_obj_t *ui_row_detail(lv_obj_t *row);  // created on first use, right-aligned

// A straight stroke with round ends (clock hands, dial marks). The object only covers the
// stroke's bounding box, so moving it redraws just that box. Coordinates are the parent's.
lv_obj_t *ui_line(lv_obj_t *parent, int width, uint32_t color);
void ui_line_set(lv_obj_t *line, int x1, int y1, int x2, int y2);

// A vertical scroll area with the thin scrollbar every list uses; dragging in it scrolls and
// never changes page. ui_scroll_pile() also stacks its children top to bottom, `gap` apart.
lv_obj_t *ui_scroller(lv_obj_t *parent);
lv_obj_t *ui_scroll_pile(lv_obj_t *parent, int gap);

// ---- requests -------------------------------------------------------------------------------
// The life of something asked of the computer (a light toggle, a shortcut): pending until
// the companion confirms it, then a short-lived outcome, then nothing. Each state turns into
// rules[state].next after rules[state].ms (0: stays until set). The board never says "done"
// for what it can't verify: such requests end as UI_REQ_SENT.
enum { UI_REQ_NONE, UI_REQ_PENDING, UI_REQ_SENT, UI_REQ_CONFIRMED, UI_REQ_FAILED, UI_REQ_OFFLINE, UI_REQ_STATES };
typedef struct {
    uint16_t ms;
    uint8_t next;
} ui_req_rule_t;
typedef struct {
    uint8_t state;  // UI_REQ_*
    uint32_t at;    // lv_tick when it entered that state
} ui_req_t;
void ui_req_set(ui_req_t *r, int state, uint32_t now);
// Moves r on if its state has run out; true when it changed. Call it from a timer.
bool ui_req_step(ui_req_t *r, const ui_req_rule_t rules[UI_REQ_STATES], uint32_t now);
static inline bool ui_req_busy(const ui_req_t *r) { return r->state != UI_REQ_NONE; }

// ---- states ---------------------------------------------------------------------------------
// Centred icon, title and hint for "nothing here" or "waiting for...". Returns the column.
lv_obj_t *ui_empty(lv_obj_t *parent, const char *symbol, const char *title, const char *hint);
// A QR code for a phone to scan: black on a white tile with a quiet zone (scannable on
// every theme), `size` px across in all. NULL when the firmware is built without LVGL's
// QR code support (CONFIG_LV_USE_QRCODE); callers then just show the address.
lv_obj_t *ui_qr(lv_obj_t *parent, const char *text, int size);

// ---- overlays (on the top layer) -----------------------------------------------------------
// A short message at the top of the screen that goes away by itself.
void ui_toast(const char *text, uint32_t dot_color);
// A modal question. on_ok(user) runs when the main button is tapped; the dialog
// closes either way. cancel may be NULL. Returns the dialog's root (deleted on close).
typedef void (*ui_dialog_cb_t)(void *user);
lv_obj_t *ui_dialog(const char *title, const char *text, const char *ok, const char *cancel,
                    ui_dialog_cb_t on_ok, void *user);
// Like ui_dialog, with a row of up to 4 choices (labels[primary] stands out) and an optional
// footnote; tapping outside cancels. `cb` gets the index of the choice.
typedef void (*ui_choice_cb_t)(int index);
lv_obj_t *ui_choice(const char *title, const char *text, const char *const *labels, int n, int primary,
                    const char *footnote, ui_choice_cb_t cb);
// A sheet for a page's own controls: a card `width` px wide (as tall as its content) centred
// over the scrim, its title and a close button at the top. Tapping outside, the close button
// or ui_sheet_close() closes it. Add the controls to *body (a column, UI_SP_M apart). Returns
// the root, deleted on close (LV_EVENT_DELETE on it says when) and by ui_overlays_clear().
lv_obj_t *ui_sheet(const char *title, int width, lv_obj_t **body);
void ui_sheet_close(lv_obj_t *root);
// Deletes toasts and dialogs (before a rebuild).
void ui_overlays_clear(void);

// ---- motion ---------------------------------------------------------------------------------
// Background opacity breathing (status dots). Stops and restores full opacity when off.
void ui_pulse(lv_obj_t *obj, bool on, int period_ms);
// A request waiting for its answer: breathes (UI_DUR_PENDING), or with Animations off stays
// half-transparent, so pending never looks the same as done.
void ui_pending(lv_obj_t *obj, bool on);
// A short burst of confetti falling over the screen area x, y, w, h (screen coordinates), for
// a moment worth celebrating. Small pieces on the top layer that ignore touches and delete
// themselves after ~1.5 s; only position and opacity move. Nothing without Animations.
void ui_confetti(int x, int y, int w, int h);
void ui_anim_x_cb(void *obj, int32_t v);
void ui_anim_y_cb(void *obj, int32_t v);
void ui_anim_height_cb(void *obj, int32_t v);
void ui_anim_translate_x_cb(void *obj, int32_t v);
void ui_anim_translate_y_cb(void *obj, int32_t v);
void ui_anim_bg_opa_cb(void *obj, int32_t v);

// ---- equaliser (bouncing bars while music plays) --------------------------------------------
#define UI_EQ_MAX 7
typedef struct {
    lv_obj_t *bars[UI_EQ_MAX];
    int n, min_h, max_h;
    bool on;
} ui_eq_t;
void ui_eq_make(ui_eq_t *eq, lv_obj_t *box, int n, int bar_w, int gap, int min_h, int max_h, uint32_t color);
void ui_eq_color(ui_eq_t *eq, uint32_t color);
void ui_eq_run(ui_eq_t *eq, bool on);  // respects the animations setting

// ---- icons ----------------------------------------------------------------------------------
// One icon set for the dock, the "All apps" sheet, page content and shortcuts.
// Built-in Montserrat symbols where they exist, drawn from primitives (filled
// shapes plus lv_line strokes of one weight) where they don't.
enum {
    UI_GLYPH_HOME, UI_GLYPH_MUSIC, UI_GLYPH_BOLT, UI_GLYPH_KEYBOARD, UI_GLYPH_BULB, UI_GLYPH_BASKET,
    UI_GLYPH_BUS, UI_GLYPH_BELL, UI_GLYPH_BRANCH, UI_GLYPH_GEAR, UI_GLYPH_SPARKLE, UI_GLYPH_CODE,
    UI_GLYPH_LOCK, UI_GLYPH_MIC, UI_GLYPH_TERMINAL, UI_GLYPH_GLOBE, UI_GLYPH_WIFI, UI_GLYPH_DOWN,
    UI_GLYPH_UP, UI_GLYPH_AGENT, UI_GLYPH_MOON, UI_GLYPH_SUN, UI_GLYPH_COUNT
};
// An icon centred in a size x size box (size 24 or 32 look best; any size works).
lv_obj_t *ui_icon(lv_obj_t *parent, int glyph, int size, uint32_t color);
void ui_icon_color(lv_obj_t *icon, uint32_t color);

// ---- weather glyphs -------------------------------------------------------------------------
enum { UI_WX_CLEAR, UI_WX_PARTLY, UI_WX_CLOUDY, UI_WX_FOG, UI_WX_DRIZZLE, UI_WX_RAIN, UI_WX_SNOW, UI_WX_STORM, UI_WX_UNKNOWN };
int ui_wx_kind(int wmo_code);
void ui_wx_temperature(char *buf, size_t n, float celsius);
const char *ui_wx_text(int kind);
// Draws the icon into `box` (size x size, design size 72) from circles and pills.
// `bg` is the colour behind it (the moon's shadow is a disc of that colour).
void ui_wx_icon(lv_obj_t *box, int size, int kind, bool day, uint32_t bg);
