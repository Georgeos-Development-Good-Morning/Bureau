// Shared state between the UI modules. Not part of the public API (ui.h).
//
// How the UI is put together:
//   ui_model.c/h  the model (g_ui): what the board was told, and the rules for what the
//                 computer sends (ui_set_* for its messages). No LVGL: host-tested.
//   ui.c          shows the model: tells the pages when it changes (ui_nav_broadcast), and the
//                 rest of the public API. Clock tick, screen sleep, update overlay, rebuild.
//   ui_screen.c/h the screen state: do not disturb, focus sessions, sleep, Standby opening,
//                 backlight level. No LVGL: host-tested; ui.c applies what it decides.
//   ui_theme.c/h  design tokens (TK colours, FT fonts, spacing, motion) and the three themes.
//   ui_comp.c/h   shared components: tiles, cards, buttons, toggles, rows, gauges, toasts...
//   ui_nav.c      page registry, page frame (header), dock, "All apps" sheet, transitions, swipes.
//   ui_<page>.c   one file per page. A page builds its objects from g_ui and updates them
//                 when it receives an event (UI_EV_*).
//   ui_layout.c/h layout maths with no LVGL (Home's board, the balanced grid): host-tested.
//
// Pages are built when first opened (ui_nav_ensure), not at boot: only Home is built at
// start-up. Until then a page gets no `event` calls, so its build must draw everything
// from g_ui. State a page keeps for itself that must stay current while it is not built
// (a request timing out, when data last came) lives behind its `model` hook, which sees
// every event and never touches LVGL objects.
//
// Rebuilds: a change of theme deletes every object and builds Home and the
// open page again from g_ui (ui_rebuild); other pages are built again when next opened.
// So a page never needs to re-translate or re-colour what it built; it must only keep no
// LVGL pointer, timer or animation alive across UI_EV_DESTROY.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "lvgl.h"
#include "sdkconfig.h"
#include "settings.h"
#include "ui.h"
#include "ui_comp.h"
#include "ui_alert.h"
#include "ui_computer_view.h"
#include "ui_layers.h"
#include "ui_agents.h"
#include "ui_model.h"
#include "ui_screen.h"
#include "ui_taps.h"
#include "ui_text.h"
#include "ui_theme.h"

// ---- the model (ui_model.h): everything the board was told, and the UI_EV_* events ---------
// Album art, scaled once when it arrives: UI_ART square (Music page) and UI_THUMB (Home). NULL
// data = none. These are LVGL images, so they sit beside the model, which has no LVGL in it.
#define UI_THUMB     72   // Home's copy of the album cover, pre-scaled once (never scaled at draw time)
#define UI_ART       352  // the Music page's copy: drawn 1:1 when the companion sends 352 (art_max), else scaled once
typedef struct {
    lv_image_dsc_t art, thumb;
} ui_art_t;
extern ui_art_t g_art;

#define ANIM (g_ui.set.on[SET_ANIMATIONS])

// ---- pages ---------------------------------------------------------------------------------
// Everything the rest of the UI needs to know about a page is in its descriptor: the dock,
// "All apps", Settings' list of apps and the simulator read it from here (ui_nav.c), so a new
// page is its ui_<page>.c, a UI_TAB_* and a line in PAGES[].
#define UI_PAGE_NO_SWITCH (-1)
typedef struct {
    const char *name;  // as shown: "Agents"
    const char *key;   // short and lower-case, for tools: the simulator's tab argument ("claude")
    int glyph;         // UI_GLYPH_* (ui_icon)
    int identity;      // UI_ID_*
    // The Settings switch (SET_TAB_*) that shows it in the dock and "All apps";
    // UI_PAGE_NO_SWITCH = always (Home, Settings).
    int setting;
    // Capabilities from the computer (CAP_*): shown once it announced any of them, hidden
    // without. 0 = the page lives on the board and works with the computer away.
    uint32_t caps;
    // Order for a place in the dock, lowest first; 0 = never (Home has its own button).
    int dock_rank;
    // Builds the page. `body` is the area under the header (UI_BODY_W x UI_BODY_H at
    // UI_BODY_X, UI_BODY_Y); Home gets the whole screen. Read g_ui to fill it in.
    void (*build)(lv_obj_t *body);
    void (*event)(int ev);   // optional; only while the page is built (UI_EV_DESTROY ends that)
    // Optional; every event, built or not, before `event`. For state the page keeps that
    // must stay current while it is not built. Must not touch LVGL objects.
    void (*model)(int ev);
    // Optional; one more condition on top of `setting` and `caps` (Transit: a section is on).
    bool (*available)(void);
    // Optional; the header's Back button asks the page first. True: the page went back one step
    // inside itself (GitHub: from a repository to the overview) and Home is not opened.
    bool (*back)(void);
} ui_page_t;

extern const ui_page_t ui_page_home, ui_page_system, ui_page_music, ui_page_shortcuts, ui_page_lights,
    ui_page_shopping, ui_page_transit, ui_page_agenda, ui_page_github, ui_page_claude, ui_page_weather,
    ui_page_settings;

// Home's grid (ui_home.c) and the dock under it (ui_nav.c).
#define UI_HOME_ROW1_Y 16
#define UI_HOME_ROW1_H 196
#define UI_HOME_ROW2_Y (UI_HOME_ROW1_Y + UI_HOME_ROW1_H + UI_GAP)  // 224
#define UI_HOME_ROW2_H 164
#define UI_HOME_DOCK_Y 400
#define UI_HOME_DOCK_H 64

// ---- navigation (ui_nav.c) -----------------------------------------------------------------
#define UI_PAGE_KEEP_MS (10 * 60 * 1000)  // a page not opened for this long is freed
void ui_nav_evict(void);           // every second: frees one such page
void ui_nav_build(lv_obj_t *scr);  // Home, its dock, the sheet (other pages: ui_nav_ensure)
// Builds a page if it isn't yet (ui_nav_show does this). Safe from an event handler.
void ui_nav_ensure(int tab);
bool ui_nav_built(int tab);
lv_obj_t *ui_nav_root(int tab);    // the page's full-screen root; NULL while not built
void ui_nav_show(int tab);
int ui_nav_tab(void);
// Shown: its switch is on, the computer announced a capability it needs, and its own
// condition holds. A missing capability hides a page; it never shows it empty.
bool ui_tab_available(int tab);
const char *ui_tab_name(int tab);
// The name of the page a SET_TAB_* switch shows; NULL when it is not a page's switch.
const char *ui_tab_name_for_setting(int setting);
void ui_nav_broadcast(int ev);       // to every page
void ui_nav_layout(void);            // availability changed: dock, sheet, current page
void ui_nav_launcher(bool open);
// The right-hand side of a page's header, for page actions (a button, a status).
lv_obj_t *ui_nav_header_actions(int tab);
// The header's title label, e.g. to put a subtitle after it.
lv_obj_t *ui_nav_header_title(int tab);
// Something needs attention in an app (e.g. a site is down): a dot on its launcher icon.
void ui_nav_badges(void);

// Lights (ui_lights.c): a light the companion is still looking for or can't reach gets no
// request, only a toast saying why. Returns true when it did that (the caller sends nothing).
bool ui_lights_explain(const ui_light_t *l);
// Asks the tap ledger (ui_taps.h) for `verb` on light `l`, one of g_ui.lights (TAP_TOGGLE / TAP_SET with `on`), sends
// it, starts the timer and tells the pages. Nothing happens when a second tap is ignored.
void ui_lights_ask(const ui_light_t *l, int verb, int on);

// System's Internet view (ui_internet.c), inside that page's body: built with it, shown or not by it.
void ui_internet_build(lv_obj_t *body);
void ui_internet_show(bool on);
void ui_internet_event(int ev);  // what System passes on

// Asks the computer to bring agent session i's terminal to the front; false, and nothing sent,
// when it can't (ui_claude.c, which also toasts the answer).
bool ui_claude_show(int i);

// The full-screen "needs you" (ui_needs_you.c): an agent session waits for an answer. True when it
// is up for session i; false when something else has the screen (the caller toasts instead).
bool ui_needs_you_open(int i);
void ui_needs_you_close(void);
void ui_needs_you_event(int ev);  // forwarded by ui_nav_broadcast
void ui_needs_you_woke(void);     // the screen just lit up: the touch that did it answers nothing

// Opens a page from a tile or button: lv_obj_add_event_cb(obj, ui_open_tab_cb, LV_EVENT_CLICKED, (void *)(intptr_t)tab).
void ui_open_tab_cb(lv_event_t *e);

// ---- core (ui.c) ---------------------------------------------------------------------------
// Deletes everything and builds it again from g_ui (after a theme change).
// Safe to call from an event handler: the work is done right after it returns.
void ui_rebuild(void);
// Saves g_ui.set and applies it (visibility, animations).
void ui_settings_changed(void);
// ---- the top layer (ui_overlays.c; the rules are ui_layers.h) ---------------------------------
// A new root on lv_layer_top() in its place among the others, or a root already made (a toast, the
// catcher, the update sheet) handed over. Whatever comes or is shown later, the roots stay in the
// order of their layers; ui_layer_restack() after hiding or showing one.
lv_obj_t *ui_layer_box(int layer);
void ui_layer_adopt(lv_obj_t *obj, int layer);
void ui_layer_restack(void);
// What is up now (a root that is not hidden, and System's performance mode).
ui_layers_t ui_layers_now(void);
bool ui_layer_is_open(int layer);
bool ui_layer_may_open(int layer, ui_open_t how);
// A layer is about to come up: closes what it closes (ui_layers_closes).
void ui_layer_going_up(int layer);
void ui_layer_perf(bool on);
// Saves SETTINGS_SAVE_DELAY_MS after the last change, as the switches do (NVS is small: a run of
// slider releases or choices is one write). A restart calls ui_save_all() first.
void ui_settings_save_soon(void);
// The middle of a Settings section's row on the rail, in screen pixels (y), as the page lays
// it out on this board ("look", "home", "apps", "display", "sound", "wifi", "pc", "about");
// -1 for another word or a section this board doesn't show. The simulator taps it.
int ui_settings_rail_y(const char *key);
// The name of a switch the open section should list (its SETS_* in settings.h) and doesn't, or
// NULL. For the simulator, which fails on it: a switch added without its row in section_build.
const char *ui_settings_unplaced(void);
// Theme from the saved settings.
int ui_settings_theme(void);
void ui_settings_set_theme(int theme);
// The colour of the music widgets: the artwork's accent when the companion sent one,
// faded in over UI_DUR_SLOW (instantly without animations); else the theme's music colour.
uint32_t ui_music_accent(void);
// Where that fade ends (the colour itself when it isn't fading): for large areas, which take
// the new colour at once rather than being redrawn on every frame of the fade.
uint32_t ui_music_accent_target(void);
// Music: ask the companion to seek / set the volume (only call when can_seek / can_volume).
// The board shows the new value at once, marked pending (g_ui.media.*_pending; ui_model.h).
void ui_media_seek(int seconds);
void ui_media_volume(int pct);
// Shuffle on / off, and repeat off / all / one, the same way; nothing when the player doesn't offer it.
void ui_media_shuffle(void);
void ui_media_repeat(void);
// Pages that only have something to show while the computer is connected: those that
// need a capability from it (ui_nav.c).
bool ui_tab_needs_pc(int tab);
// Do not disturb: no pop-ups (a new Claude permission request, a failed media action), the
// attention dots muted, Home's status line and Standby's alert line replaced by a quiet
// "Do not disturb". Nothing is hidden: pages and dots still say what needs attention.
// Settings picks Off / On / During the night hours (SET_DND, SET_DND_NIGHT); Home's moon
// button toggles it. Under the night schedule that toggle lasts until the night starts or
// ends, over a restart too (settings_t.dnd_hold); otherwise it switches between Off and On
// (saved). The rules are in ui_screen.c (UI_DND_OFF / UI_DND_ON / UI_DND_NIGHT are there).
int ui_dnd_mode(void);
void ui_dnd_set_mode(int mode);
void ui_dnd_toggle(void);
// Focus sessions: do not disturb for `minutes`, then a toast, confetti and the "done" chime.
// Not kept over a restart. The minutes are clamped to 1-180.
void ui_focus_start(int minutes);
void ui_focus_stop(void);
bool ui_focus_active(void);  // a session is running (it holds do not disturb on)
int ui_focus_left_s(void);  // seconds left, -1 when no session
// "Focus · 18 min left" (short: "Focus · 18 min"), "" when no session.
void ui_focus_text(char *buf, int n, bool short_form);
bool ui_dnd_active(void);  // do not disturb is in effect now (UI_EV_DND when it flips)
// ---- board hardware (board_caps.h) ---------------------------------------------------------
// The board's optional hardware (BOARD_CAP_*): controls for what it lacks are not shown.
bool ui_board_has(uint32_t cap);
// Backlight (ui.c). On boards that dim (BOARD_CAP_BACKLIGHT_LEVEL) the screen is lit at
// SETN_BRIGHTNESS, at SETN_NIGHT_BRIGHTNESS during the night hours (when "Off at night" is not
// set, or after a touch woke it), and fades over UI_BL_FADE_MS between levels (instantly
// without animations). Other boards only switch it on and off, as before.
#define UI_BL_FADE_MS 250
// Shows `pct` (0-100) now, e.g. while a brightness slider is dragged; -1 goes back to the
// level the settings ask for (with a fade). On boards that don't dim, 0 is off and anything
// else is on.
void ui_backlight_preview(int pct);
// The screen is off (sleep with the computer, off at night): the next touch only wakes it.
bool ui_screen_asleep(void);

// ---- sound (ui_sound.c) ------------------------------------------------------------------------
// Short chimes synthesised once at start-up (boards with BOARD_CAP_SPEAKER only).
enum { UI_SOUND_ATTENTION, UI_SOUND_TAP, UI_SOUND_ALARM, UI_SOUND_DONE, UI_SOUND_TEST, UI_SOUND_COUNT };
void ui_sound_init(void);
bool ui_sound_available(void);  // a speaker and the sounds were made
// Plays it when the settings allow: Sounds on (SET_SOUND), its own switch on (attention:
// SET_SOUND_CLAUDE, tap: SET_SOUND_TOUCH), and do not disturb off. Never queues: a tap click
// is dropped while something else plays; anything else cuts in.
void ui_sound_event(int id);
// Plays it whatever the settings say (Settings' "Test sound", the hardware test). volume 0-100.
void ui_sound_play(int id, int volume);

// ---- hardware self-test (ui_selftest.c) -------------------------------------------------------
// Full-screen, on the top layer, opened from Settings > About; back returns to Settings.
void ui_selftest_open(void);
void ui_selftest_close(void);
bool ui_selftest_is_open(void);
void ui_selftest_event(int ev);  // forwarded by ui_nav_broadcast
void ui_selftest_rebuilt(void);  // end of ui_nav_build: open again after a rebuild

// ---- Standby (ui_ambient.c) ------------------------------------------------------------------
// A full-screen clock with the weather, what is playing and what is next, on the top
// layer. Opens after a few idle minutes (SET_AMBIENT) or from a long press on Home's
// clock; any touch closes it without reaching what is underneath.
void ui_ambient_show(bool on);
bool ui_ambient_active(void);
void ui_ambient_event(int ev);  // forwarded by ui_nav_broadcast
