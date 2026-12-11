// Bureau design tokens: colours, type scale, spacing, radii, motion.
//
// Every screen reads its colours from TK (the active theme) and its fonts from
// FT. Switching theme swaps the tokens and rebuilds the screens (ui_rebuild),
// so no screen is ever duplicated per theme and nothing caches a colour across
// a rebuild.
//
// Colours are 0xRRGGBB (uint32_t); turn one into an lv_color_t with UI_HEX().
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "lvgl.h"

#define UI_HEX(c) lv_color_hex(c)

// ---- themes ---------------------------------------------------------------------------
enum {
    UI_THEME_MIDNIGHT,  // default: near-black, dark tiles, each widget tinted with its identity colour
    UI_THEME_AURORA,    // the same tiles filled with their identity colour
    UI_THEME_FROST,     // light
    UI_THEME_COUNT
};

// Identity colours: one per widget / app. Used sparingly in Midnight and Frost
// (an icon, a caption, a number) and as the whole tile in Aurora.
enum {
    UI_ID_HOME, UI_ID_CLOCK, UI_ID_WEATHER, UI_ID_MUSIC, UI_ID_SYSTEM, UI_ID_SHORTCUTS,
    UI_ID_LIGHTS, UI_ID_SHOPPING, UI_ID_TRANSIT, UI_ID_AGENDA, UI_ID_GITHUB, UI_ID_SETTINGS,
    UI_ID_CONNECT, UI_ID_CLAUDE, UI_ID_COUNT
};

typedef struct {
    const char *name;
    bool dark;        // light text on dark surfaces
    bool fill_tiles;  // Home tiles filled with their identity colour (Aurora)

    // Surfaces, from back to front.
    uint32_t bg;        // screen
    uint32_t surface;   // cards, tiles, dock, sheets
    uint32_t surface2;  // things on a card: resting buttons, tracks, chips
    uint32_t press;     // anything while a finger is on it
    uint32_t line;      // the rare divider

    // Text, from loud to quiet.
    uint32_t text;   // primary
    uint32_t text2;  // secondary: labels, units, dates
    uint32_t text3;  // tertiary: placeholders, stale or unavailable values ("—")

    // The one accent: live and interactive things (primary button, toggles, progress).
    uint32_t accent, accent_press, on_accent;

    // Semantic.
    uint32_t ok, warn, hot, info, stale;

    // Data series: CPU, RAM, GPU (or DISK in the GPU's place).
    uint32_t metric[3];

    // Weather glyphs.
    uint32_t sun, moon, cloud, rain;

    // Switches and sliders: a switch's track when off, a slider's empty track, the knob on
    // both, and the knob's edge (drawn on light themes only, where white meets white).
    uint32_t toggle_off, slider_off, knob, knob_line;

    uint32_t scrim;  // behind sheets and dialogs, drawn at scrim_opa
    uint8_t scrim_opa;

    uint32_t id[UI_ID_COUNT];
} ui_theme_t;

// The colours a Home tile (or an app's hero card) uses for its identity.
typedef struct {
    uint32_t bg, bg2;  // fill; bg2 != bg only for Aurora's weather sky (one static gradient)
    uint32_t fg;       // main text on the tile
    uint32_t fg2;      // secondary text on the tile
    uint32_t hi;       // identity highlight: icon, caption, key number (Midnight: the identity colour)
    uint32_t track;    // bar / ring tracks, idle chips
    uint32_t btn, btn_fg;  // resting round button on the tile
    uint32_t press;    // the tile while touched
} ui_pal_t;

typedef struct {
    const lv_font_t *display;  // 96 SemiBold: the Home clock
    const lv_font_t *hero;     // 48 SemiBold: the one big number of a tile
    const lv_font_t *metric;   // 32 SemiBold: secondary numbers, page heroes
    const lv_font_t *title;    // 24 SemiBold: page titles, tile headlines
    const lv_font_t *heading;  // 20 SemiBold: item titles, values in lists
    const lv_font_t *body;     // 20 Medium: body text
    const lv_font_t *label;    // 18 Medium: secondary text, list subtitles
    const lv_font_t *caption;  // 16 Medium: captions, units, small print (never smaller)
    const lv_font_t *icon_sm;  // 14 Montserrat symbols (LV_SYMBOL_*)
    const lv_font_t *icon;     // 24
    const lv_font_t *icon_lg;  // 32
} ui_fonts_t;

extern ui_theme_t TK;  // the active theme's tokens
extern ui_fonts_t FT;  // the type scale

// ---- spacing, radii, sizes (px) -------------------------------------------------------------
#define UI_SCREEN_W 800
#define UI_SCREEN_H 480

#define UI_SP_XS  4
#define UI_SP_S   8
#define UI_SP_M   12
#define UI_SP_L   16
#define UI_SP_XL  24
#define UI_SP_XXL 32

#define UI_MARGIN 16  // screen edge to content
#define UI_GAP    12  // between tiles and cards

#define UI_R_TILE 24  // Home tiles
#define UI_R_CARD 20  // cards on app pages
#define UI_R_CHIP 14  // chips, list rows, small buttons
#define UI_R_THUMB 16  // a small album cover (Home's music tile)
#define UI_R_ART   28  // the large album cover (Music)
#define UI_R_FULL LV_RADIUS_CIRCLE

#define UI_PAD_TILE 18  // inside a tile
#define UI_PAD_CARD 16  // inside a card

#define UI_TAP    48  // smallest touch target
#define UI_TAP_L  56  // comfortable round button
#define UI_TAP_XL 72  // hero button (play)

#define UI_RING_W   3  // a selection ring's width (the chosen colour swatch)
#define UI_RING_PAD 3  // and its gap to what it circles

#define UI_ICON_S 14
#define UI_ICON_M 24
#define UI_ICON_L 32

// App page frame: a header bar (back button + title + actions), then the body.
#define UI_HEADER_H 64
#define UI_BODY_X   UI_MARGIN
#define UI_BODY_Y   UI_HEADER_H
#define UI_BODY_W   (UI_SCREEN_W - 2 * UI_MARGIN)            // 768
#define UI_BODY_H   (UI_SCREEN_H - UI_HEADER_H - UI_MARGIN)  // 400

// ---- motion (ms) ----------------------------------------------------------------------------
#define UI_DUR_FAST  150  // press feedback
#define UI_DUR       240  // page and sheet transitions
#define UI_DUR_SLOW  450  // numbers counting, colour changes
#define UI_DUR_PULSE 900  // breathing dots (one way)
#define UI_DUR_PENDING 500  // a request waiting for its answer breathes faster (one way)
#define UI_DUR_TOGGLE 180  // a switch's knob sliding across
#define UI_DUR_REVEAL 700  // a chart drawing itself in (GitHub's contribution grid)
#define UI_DUR_DOTS   420  // "working" dots: each fades in, out, then rests this long
#define UI_DUR_DOTS_STEP 280  // and starts this long after the one before

// ---- charts ---------------------------------------------------------------------------------
#define UI_CHART_LINE_W 2  // (UI_CHART_POINTS, how many samples are kept, is the model's: ui_model.h)

// ---- load thresholds ------------------------------------------------------------------------
#define UI_LOAD_WARN 80
#define UI_LOAD_HOT  92
// Plan usage (Claude): a window nearly used up is a warning, not yet an emergency at 92.
#define UI_USAGE_WARN 80
#define UI_USAGE_HOT  95

// The em dash shown for a value that is unknown or unavailable (never "0").
#define UI_DASH "\xE2\x80\x94"

// ---- API ------------------------------------------------------------------------------------
// Creates the fonts (once) and loads the theme's tokens.
void ui_theme_init(int theme);
// Loads another theme's tokens into TK. The caller rebuilds the screens (ui_rebuild()).
void ui_theme_load(int theme);
int ui_theme_current(void);
const char *ui_theme_name(int theme);

ui_pal_t ui_pal(int identity);

// pct_a percent of a, the rest b.
uint32_t ui_mix(uint32_t a, uint32_t b, int pct_a);
// From `from` to `to` as t goes 0..256, around the colour wheel the short way, with
// saturation and lightness in step: orange to blue passes through violet, not grey.
// A grey end (no hue) takes the other end's hue. Integer maths only.
uint32_t ui_mix_hue(uint32_t from, uint32_t to, int t);
// Perceived brightness 0-255.
int ui_luma(uint32_t c);
// Readable text colour (dark ink or white) on the given fill.
uint32_t ui_ink_on(uint32_t fill);
// Normal colour while calm, TK.warn from UI_LOAD_WARN, TK.hot from UI_LOAD_HOT.
uint32_t ui_load_color(float pct, uint32_t normal);
// A colour (e.g. album artwork's) nudged until it reads on the theme's surfaces.
uint32_t ui_readable_accent(uint32_t c);
// A component temperature (deg C): TK.text2 while cool, TK.warn from 80, TK.hot from 90; < 0 (unknown): TK.text3.
uint32_t ui_temp_color(float celsius);

// Standby (ui_ambient.c) is always dark, whatever the theme; at night it turns a dim red.
typedef struct {
    uint32_t bg, fg, fg2, fg3;  // background, then text from loud to quiet
    uint32_t accent;            // the second hand, the playing dot
    uint32_t alert;             // something waits on the user (a Claude permission prompt)
    uint32_t hot;               // due today (an agenda event)
    uint32_t dial, tick;        // the analog face's ring and hour marks
} ui_ambient_pal_t;
ui_ambient_pal_t ui_ambient_pal(bool night);
// The Standby clock's figures (184 px), created on first use and kept.
const lv_font_t *ui_font_clock(void);
