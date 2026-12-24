#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "ui_types.h"

// The pages. Home has the dock; every other page opens full-screen from it, from a Home
// tile or from the "All apps" sheet.
enum { UI_TAB_HOME, UI_TAB_SYSTEM, UI_TAB_MUSIC, UI_TAB_SHORTCUTS, UI_TAB_LIGHTS, UI_TAB_SHOPPING,
       UI_TAB_TRANSIT, UI_TAB_AGENDA, UI_TAB_GITHUB, UI_TAB_CLAUDE, UI_TAB_WEATHER, UI_TAB_SETTINGS, UI_TAB_COUNT };

// All of these must be called with display_lock() held.
void ui_init(void);
// Drop the previous connection's actionable ids and pending answers, even on a quick reconnect.
void ui_new_session(void);
// Standalone boot screen when NVS cannot be mounted. No settings, pages or network. `erase` runs on
// the UI task once the person confirmed it: it deletes everything saved and restarts.
void ui_storage_error(void (*erase)(void));
// Writes every edit still waiting (settings, the shopping list, the saved Wi-Fi networks, an
// unpaired computer) to flash now, including direct writes that failed. Every restart the firmware makes
// itself calls it first. NULL: all saved; else what could not be ("the shopping list"); the Wi-Fi
// networks and an unpaired computer only get one more try, logged. The caller holds the display
// lock.
const char *ui_save_all(void);
void ui_set_capabilities(uint32_t caps);
// Another computer signed in than the one whose data is shown: all of that goes, its charts too.
void ui_other_computer(void);
void ui_set_stats(const ui_stats_t *s);
void ui_set_media(const ui_media_t *m);
// Lyrics of the track `ui_set_media` last named; a different track (or none) drops them.
void ui_set_lyrics(const ui_lyrics_t *l);
void ui_set_shortcuts(const ui_shortcut_t *items, int n);
void ui_set_countdowns(const ui_countdown_t *events, int n);
void ui_set_sites(const ui_site_t *sites, int n);
// The computer's monitor turned on or off: "Sleep with the computer" follows it (ui_screen.h).
void ui_set_display(bool on);
// UI_MIC_*: the keys that mute the microphone are marked while it is muted.
void ui_set_mic(int state);
// NULL forgets it.
void ui_set_internet(const ui_internet_t *n);
// The companion's result for an action this board sent (shortcut keys, media controls).
void ui_action_result(const ui_action_result_t *r);
// Number of LVGL objects on the screen and the top layer (diagnostics).
int ui_obj_count(void);
// Objects in one page (diagnostics); -1 while it isn't built (pages are built when first opened).
int ui_page_obj_count(int tab);
// The cover of the current track: w x h pixels of RGB565, copied. NULL removes it.
void ui_set_album_art(const uint8_t *rgb565, int w, int h);
// Covers the screen with "Updating... 42 %" during a firmware update; a negative value removes it.
void ui_show_update(int percent);

// "Allow?" before a firmware update: a full-screen question over everything. `computer` is who
// asks; `version` the firmware it names ("" = unknown); `older` marks a deliberate downgrade;
// the source header is self-reported and never presented as verified. It keeps the screen
// awake, ignores Allow for a moment after it appears or after the screen wakes (the touch that
// wakes it must not answer; the rules are oc_dialog_* in ota_consent.h), and goes away by itself when `still_open()` says the board stopped
// asking. `answer(true|false)` runs on the UI task. NULL callbacks (the simulator) are skipped.
typedef struct {
    void (*answer)(bool allow);
    bool (*still_open)(void);
} ui_update_ask_cb_t;
void ui_update_ask(const char *computer, const char *version, bool older, const ui_update_ask_cb_t *cb);
void ui_update_ask_hide(void);
// Provided by the platform (display.c on the board): turns the screen's light on or off.
void ui_platform_backlight(bool on);
void ui_platform_restart(void);
// NULL empties the GitHub tab.
void ui_set_github(const ui_github_t *g);
void ui_set_lights(const ui_light_t *lights, int n);
// `all` of the same `lights` message: n entries, or n < 0 when the message had none (a companion
// that takes no hide/show: the page shows no Edit button). Settles pending hide/show taps. Sends
// no event: call it just before ui_set_lights(), which does.
void ui_set_light_entries(const ui_light_entry_t *entries, int n);
// NULL empties the Transit tab (for example when the computer goes away).
void ui_set_transit(const ui_transit_t *t);
// NULL clears it (no usage, no sessions). Ages keep advancing on the board between messages.
void ui_set_claude(const ui_claude_t *c);
// NULL (or valid = false) hides the weather.
void ui_set_weather(const ui_weather_t *w);
// Call after the shopping list (shopping.h) was changed from outside the UI.
void ui_shopping_changed(void);
// Switch to a tab (UI_TAB_*). Falls back to Home if that tab has nothing to show.
void ui_show_tab(int tab);
// The tab with this short name ("music", "claude"); -1 when there is none.
int ui_tab_by_key(const char *key);
// That short name for a tab; "" for a tab that does not exist.
const char *ui_tab_key(int tab);
// Opens (or closes) the "All apps" sheet over Home.
void ui_show_launcher(bool open);
// Switches theme (0 Midnight, 1 Aurora, 2 Frost) and saves it, as the Settings page does.
void ui_set_theme(int theme);
