// Shared state between the UI modules. Not part of the public API (ui.h).
//
// How the UI is put together:
//   ui.c          public API: stores what the board is told in g_ui, then tells the pages
//                 (ui_nav_broadcast). Clock tick, screen sleep, update overlay, rebuild.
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
// Rebuilds: a change of language or theme deletes every object and builds Home and the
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
#include "ui_theme.h"

// ---- the model: everything the board was told --------------------------------------------
#define UI_TITLE_LEN 96
#define UI_THUMB     72   // Home's copy of the album cover, pre-scaled once (never scaled at draw time)
#define UI_ART       352  // the Music page's copy: drawn 1:1 when the companion sends 352 (art_max), else scaled once

typedef struct {
    settings_t set;
    bool fr;
    uint32_t caps;
    bool online;       // the companion is connected (refreshed every second)
    bool ever_online;  // since boot: decides between "start the app" and "reconnecting"

    ui_stats_t stats;
    bool have_stats;  // false until the first stats message, and again once the PC goes away
    // The last UI_CHART_POINTS samples of CPU, RAM, GPU load (0-100, 255 = none), oldest first.
    uint8_t hist[3][UI_CHART_POINTS];
    // Network down / up (kb/s) for the same samples, oldest first; < 0 = none.
    float net_hist[2][UI_CHART_POINTS];
    bool stats_ever;      // at least one stats message since boot (g_ui.stats keeps the last one)
    uint32_t stats_tick;  // lv_tick of the last stats message: "last seen 4 min ago"

    struct {
        bool has_track, playing;
        char title[UI_TITLE_LEN], artist[UI_TITLE_LEN];
        int pos_s, dur_s;
        bool has_accent;
        uint32_t accent;
        bool can_seek, can_volume;
        int volume;           // 0-100, -1 = unknown
        // A seek / volume change asked for here and not yet seen in a `media` message: the
        // board shows what was asked for (marked pending) until the companion agrees or
        // UI_SEEK_PENDING_MS / UI_VOL_PENDING_MS pass, then takes the companion's word.
        bool seek_pending, vol_pending;
        int vol_target;
        uint32_t seek_tick, vol_tick;
        // What the companion last said, to fall back on if a request never shows up.
        int reported_pos, reported_vol;
        uint32_t reported_tick;
    } media;
    ui_action_result_t result;  // the last `action_result` (UI_EV_RESULT)

    // Album art, scaled once when it arrives: UI_ART square (Music page) and UI_THUMB (Home). NULL data = none.
    lv_image_dsc_t art, thumb;

    ui_weather_t weather;
    ui_shortcut_t shortcuts[UI_MAX_SHORTCUTS];
    int n_shortcuts;
    ui_countdown_t countdowns[UI_MAX_COUNTDOWNS];
    int n_countdowns;
    ui_site_t sites[UI_MAX_SITES];
    int n_sites;
    ui_github_t github;
    ui_light_t lights[UI_MAX_LIGHTS];
    int n_lights;
    uint8_t lights_pending;  // bit per light: tapped here, not yet confirmed by the companion
    uint8_t lights_want;     // bit per light: the on/off state a pending Home toggle asked for
    ui_transit_t transit;
    ui_claude_t claude;
    uint32_t claude_tick;  // lv_tick when g_ui.claude arrived: ages advance from there
    struct {
        bool present;   // the board has a battery (board_power_get); false on the 4.3B
        int pct;        // 0-100
        bool charging;
    } power;
    bool hold_ambient;  // something full-screen is up (System's performance mode): no Standby on idle
    bool dnd;           // do not disturb is in effect now (ui_dnd_active(); UI_EV_DND when it flips)
    int8_t dnd_override;  // night schedule only: -1 none, 0 / 1 forced off / on until the night starts or ends
    bool focus_on;        // a focus session is running (ui_focus_*): do not disturb until it ends
    uint32_t focus_end;   // lv_tick when it ends
} ui_model_t;

extern ui_model_t g_ui;

#define ANIM (g_ui.set.on[SET_ANIMATIONS])
// A string in the current language: TR("Lights", "Lumières").
#define TR(en_, fr_) (g_ui.fr ? (fr_) : (en_))

// ---- events sent to every page ------------------------------------------------------------
enum {
    UI_EV_STATS,      // g_ui.stats / hist changed
    UI_EV_MEDIA,      // g_ui.media changed (track, play state, position)
    UI_EV_ART,        // g_ui.art / thumb changed
    UI_EV_ACCENT,     // the music accent colour moved (ui_music_accent()); may come every frame of a fade
    UI_EV_WEATHER,
    UI_EV_SHORTCUTS,
    UI_EV_AGENDA,     // countdowns or sites
    UI_EV_GITHUB,
    UI_EV_LIGHTS,
    UI_EV_TRANSIT,
    UI_EV_CLAUDE,     // g_ui.claude changed
    UI_EV_RESULT,     // g_ui.result: the companion answered an action
    UI_EV_SHOPPING,
    UI_EV_LAYOUT,     // capabilities or settings changed: show / hide parts
    UI_EV_TICK,       // once a second (clock, media position)
    UI_EV_ONLINE,     // g_ui.online flipped
    UI_EV_POWER,      // g_ui.power changed (only on boards with a battery)
    UI_EV_SHOW,       // this page was just opened (only sent to that page)
    UI_EV_HIDE,       // this page was just left (only sent to that page)
    UI_EV_DESTROY,    // about to delete every object: stop timers, forget pointers
    UI_EV_DND,        // do not disturb started or ended (g_ui.dnd)
    UI_EV_FOCUS,      // a focus session started, ended or was stopped (g_ui.focus_on)
};

// ---- pages ---------------------------------------------------------------------------------
typedef struct {
    const char *name_en, *name_fr;
    int glyph;         // UI_GLYPH_* (ui_icon)
    int identity;      // UI_ID_*
    // Builds the page. `body` is the area under the header (UI_BODY_W x UI_BODY_H at
    // UI_BODY_X, UI_BODY_Y); Home gets the whole screen. Read g_ui to fill it in.
    void (*build)(lv_obj_t *body);
    void (*event)(int ev);   // optional; only while the page is built (UI_EV_DESTROY ends that)
    // Optional; every event, built or not, before `event`. For state the page keeps that
    // must stay current while it is not built. Must not touch LVGL objects.
    void (*model)(int ev);
    bool (*available)(void); // optional; NULL = always. Settings switches and capabilities.
} ui_page_t;

extern const ui_page_t ui_page_home, ui_page_system, ui_page_music, ui_page_shortcuts, ui_page_lights,
    ui_page_shopping, ui_page_transit, ui_page_agenda, ui_page_github, ui_page_claude, ui_page_settings;

// Home's grid (ui_home.c) and the dock under it (ui_nav.c).
#define UI_HOME_ROW1_Y 16
#define UI_HOME_ROW1_H 196
#define UI_HOME_ROW2_Y (UI_HOME_ROW1_Y + UI_HOME_ROW1_H + UI_GAP)  // 224
#define UI_HOME_ROW2_H 164
#define UI_HOME_DOCK_Y 400
#define UI_HOME_DOCK_H 64

// ---- navigation (ui_nav.c) -----------------------------------------------------------------
void ui_nav_build(lv_obj_t *scr);  // Home, its dock, the sheet (other pages: ui_nav_ensure)
// Builds a page if it isn't yet (ui_nav_show does this). Safe from an event handler.
void ui_nav_ensure(int tab);
bool ui_nav_built(int tab);
lv_obj_t *ui_nav_root(int tab);    // the page's full-screen root; NULL while not built
void ui_nav_show(int tab, bool animate);
int ui_nav_tab(void);
bool ui_tab_available(int tab);
const char *ui_tab_name(int tab);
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

// Opens a page from a tile or button: lv_obj_add_event_cb(obj, ui_open_tab_cb, LV_EVENT_CLICKED, (void *)(intptr_t)tab).
void ui_open_tab_cb(lv_event_t *e);

// ---- core (ui.c) ---------------------------------------------------------------------------
// Deletes everything and builds it again from g_ui (after a theme or language change).
// Safe to call from an event handler: the work is done right after it returns.
void ui_rebuild(void);
// Saves g_ui.set and applies it (visibility, animations).
void ui_settings_changed(void);
// Theme from the saved settings.
int ui_settings_theme(void);
void ui_settings_set_theme(int theme);
// The colour of the music widgets: the artwork's accent when the companion sent one,
// faded in over UI_DUR_SLOW (instantly without animations); else the theme's music colour.
uint32_t ui_music_accent(void);
// Music: ask the companion to seek / set the volume (only call when can_seek / can_volume).
// The board shows the new value at once, marked pending (g_ui.media.*_pending).
#define UI_SEEK_PENDING_MS 4000
#define UI_VOL_PENDING_MS  3000
void ui_media_seek(int seconds);
void ui_media_volume(int pct);
// A failure reason from `action_result` in the current language: the standard ones in
// PROTOCOL.md are translated, anything else is shown as sent. "" stays "".
const char *ui_reason_text(const char *error);
// A temperature in whole degrees in the unit chosen in Settings, and that unit.
int ui_degrees(float celsius);
const char *ui_temp_unit(void);
// Shared strings.
const char *ui_weekday(int wday);
const char *ui_month(int mon);  // 0-11
// Something in an app the user should see from anywhere: a watched website down
// (Agenda), a failing CI run (GitHub), a metro disruption (Transit). Shown as a
// dot on the app's dock button / "All apps" icon and in Home's status line.
bool ui_attention(int tab);
// The most important of those as one short line ("Portfolio is down"), and its
// page; NULL when all is well.
const char *ui_attention_text(int *tab);
// Claude Code (ui.c): the first session waiting on the user's answer (a permission prompt or
// a question); -1 when none. `with_input` also counts sessions that finished and wait for a reply.
int ui_claude_waiting(bool with_input);
// A state someone has to answer before Claude can go on: a permission prompt or a question.
static inline bool ui_claude_blocked(int state)
{
    return state == UI_CLAUDE_PERMISSION || state == UI_CLAUDE_QUESTION;
}
// "bureau needs approval · Bash" / "bureau has a question" for session i (EN or FR);
// `detail` adds the tool name of a permission prompt.
void ui_claude_alert_text(char *buf, int n, int i, bool detail);
// Seconds since a Claude session entered its state, or the usage reading's age, advanced
// locally since the message arrived; -1 when unknown.
int ui_claude_age(int age_s);
// "2 h 10 min" / "3 min" / "12 s" (EN and FR read the same). `short_form` drops the minutes
// after hours ("2 h") and days show as "3 d" / "3 j".
void ui_duration_text(char *buf, int n, int seconds, bool short_form);
// Pages that only have something to show while the computer is connected.
bool ui_tab_needs_pc(int tab);
// The night hours from menuconfig (CONFIG_BUREAU_NIGHT_START..END) and the clock is set.
bool ui_night_now(void);
// "9:41" / "21:41" in the format chosen in Settings (no AM/PM); false while the clock is not set.
bool ui_clock_text(char *buf, int n, int *hour24);
// Do not disturb: no pop-ups (a new Claude permission request, a failed media action), the
// attention dots muted, Home's status line and Standby's alert line replaced by a quiet
// "Do not disturb". Nothing is hidden: pages and dots still say what needs attention.
// Settings picks Off / On / During the night hours (SET_DND, SET_DND_NIGHT); Home's moon
// button toggles it. Under the night schedule that toggle lasts until the night starts or
// ends (not saved); otherwise it switches between Off and On (saved).
enum { UI_DND_OFF, UI_DND_ON, UI_DND_NIGHT };
int ui_dnd_mode(void);
void ui_dnd_set_mode(int mode);
void ui_dnd_toggle(void);
// Focus sessions: do not disturb for `minutes`, then a toast, confetti and the "done" chime.
// Not kept over a restart. The minutes are clamped to 1-180.
void ui_focus_start(int minutes);
void ui_focus_stop(void);
int ui_focus_left_s(void);  // seconds left, -1 when no session
// "Focus · 18 min left" (short: "Focus · 18 min"), "" when no session.
void ui_focus_text(char *buf, int n, bool short_form);
static inline bool ui_dnd_active(void) { return g_ui.dnd; }
// Standby's morning summary is due: SET_MORNING, the clock is set, between UI_MORNING_START
// and UI_MORNING_END, and not during the night hours (the night face wins).
#define UI_MORNING_START 6
#define UI_MORNING_END   10
bool ui_morning_now(void);
// The Home clock's greeting for that local time ("Good morning", "Happy Friday", ...).
struct tm;
const char *ui_greeting(const struct tm *tm);
// Seconds since the last transit message (kept by ui_transit.c's model); -1 when none.
int ui_transit_age_s(void);
#define UI_TRANSIT_STALE_S 150
// Formats a network rate: the number and its unit ("2.3", "Mb/s"; "2,3" in French).
void ui_rate_text(float kbps, char *num, int n, const char **unit);
// French writes decimals with a comma: turns the '.' in a formatted number into ',' when French.
void ui_decimal(char *num);
// A whole number with thousands grouped: "1,284" (English), "1 284" (French).
void ui_thousands(int v, char *buf, int n);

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
// The brightness settings changed: fade to the new level.
void ui_backlight_refresh(void);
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
