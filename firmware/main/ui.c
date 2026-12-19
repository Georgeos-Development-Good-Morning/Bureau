// The UI's core: the public API (ui.h) apart from what the computer sends (ui_model.c
// stores that in g_ui; this file tells the pages), the clock tick, screen sleep, the
// firmware-update overlay and rebuilds.
//
// The look lives in ui_theme.c (tokens) and ui_comp.c (components), the
// navigation in ui_nav.c, and each page in its own ui_<page>.c. See
// ui_internal.h for how they fit together.
//
// Kept cheap to draw on the ESP32-S3: flat fills, or a small still gradient on a
// tile; no shadows or blur; covers arrive at the size they are shown; a press only
// changes colour; what is drawn half transparent (an opacity layer) is small, like a
// disabled row. Animations move or recolour small objects; the page slide and
// the sheet are short. All of them follow the Animations setting.
#include "ui.h"

#include <stdio.h>
#include <string.h>
#include <time.h>

#include "board_caps.h"
#include "board_power.h"
#include "hub_session.h"
#include "net.h"
#include "ota_consent.h"
#include "pair.h"
#include "pending_save.h"
#include "shopping.h"
#include "ui_actions.h"
#include "ui_internal.h"
#include "ui_weather_view.h"

ui_art_t g_art;

static lv_obj_t *s_wake_catcher, *s_update, *s_update_text, *s_update_bar;
static bool s_rebuild_pending, s_built;
// Quiet, asleep, Standby, how bright: decided in ui_screen.c (pure, host-tested); applied here.
static ui_screen_t s_screen;
static uint32_t s_accent_from, s_accent_to, s_accent_now;
static int s_accent_mix = 256;  // 0-256: how far from s_accent_from to s_accent_to

// ---- agents (the rules are in ui_agents.c; this is what shows them) ---------------------------
static void wake_for_alert(void);
static bool ask_visible(void);
static bool update_visible(void) { return s_update && !lv_obj_has_flag(s_update, LV_OBJ_FLAG_HIDDEN); }

static void claude_track_permission(void)
{
    // The first session blocked now that was not in the last message (ui_agents.c).
    int fresh = ui_agents_observe(hub_session_number());
    // What a fresh waiting agent does is ui_alert.c's: a chime wherever the board is (it stays quiet
    // under do not disturb or with sounds off), a dark screen lit for it, then the pop-up.
    ui_alert_in_t in = {
        .fresh = fresh >= 0,
        .built = s_built,
        .page = ui_tab_available(UI_TAB_CLAUDE),
        .alerts = g_ui.set.on[SET_CLAUDE_ALERTS],
        .full_screen = g_ui.set.on[SET_CLAUDE_FULL],
        .standby = ui_ambient_active(),
        .on_page = ui_nav_tab() == UI_TAB_CLAUDE,
        .dnd = ui_dnd_active(),
    };
    ui_alert_t act = ui_alert_decide(&in);
    if (act.chime) ui_sound_event(UI_SOUND_ATTENTION);
    if (act.wake) wake_for_alert();
    if (act.popup == UI_POPUP_NONE) return;
    if (act.popup == UI_POPUP_FULL && ui_needs_you_open(fresh)) return;  // else the screen is taken: a toast
    char msg[96];
    ui_claude_alert_text(msg, sizeof(msg), fresh, true);
    ui_toast(msg, TK.warn);
}

// ---- settings -----------------------------------------------------------------------------
int ui_settings_theme(void)
{
    if (g_ui.set.on[SET_THEME_FROST]) return UI_THEME_FROST;
    if (g_ui.set.on[SET_THEME_AURORA]) return UI_THEME_AURORA;
    return UI_THEME_MIDNIGHT;
}

void ui_settings_set_theme(int theme)
{
    if (theme == ui_settings_theme()) return;
    __atomic_store_n(&g_ui.set.on[SET_THEME_AURORA], theme == UI_THEME_AURORA, __ATOMIC_RELEASE);
    __atomic_store_n(&g_ui.set.on[SET_THEME_FROST], theme == UI_THEME_FROST, __ATOMIC_RELEASE);
    ui_settings_save_soon();
    ui_rebuild();
}

static void accent_retarget(bool animate);

// A run of toggles is one write: the save waits until SETTINGS_SAVE_DELAY_MS after the last
// change (NVS is small and wears; settings_save skips what did not change), and is tried again
// if it fails (pending_save.h). A power cut in that window loses only those last taps.
#define SETTINGS_SAVE_DELAY_MS 2000
static lv_timer_t *s_save_timer;
static pending_save_t s_save = PENDING_SAVE_INIT(SETTINGS_SAVE_DELAY_MS, true);

static void save_timer_cb(lv_timer_t *t);
static void arm_settings_save(void)
{
    int32_t due = pending_save_due_ms(&s_save, lv_tick_get());
    if (!s_save_timer && due >= 0) s_save_timer = lv_timer_create(save_timer_cb, SETTINGS_SAVE_DELAY_MS, NULL);
    if (!s_save_timer) return;
    if (due < 0) {
        lv_timer_pause(s_save_timer);
        return;
    }
    lv_timer_set_period(s_save_timer, (uint32_t)due);
    lv_timer_reset(s_save_timer);
    lv_timer_resume(s_save_timer);
}

static bool settings_flush(void)
{
    bool ok = true;
    if (pending_save_begin(&s_save)) {
        ok = settings_save(&g_ui.set);
        pending_save_done(&s_save, lv_tick_get(), ok);
    }
    arm_settings_save();
    return ok;
}

static void save_timer_cb(lv_timer_t *t)
{
    (void)t;
    settings_flush();
}

void ui_settings_save_soon(void)
{
    pending_save_edited(&s_save, lv_tick_get());
    arm_settings_save();
}

const char *ui_save_all(void)
{
    bool settings = settings_flush();
    bool list = shop_store_flush();
    bool wifi = net_flush();
    pair_flush();
    return !settings ? "the board's settings" : !list ? "the shopping list" : !wifi ? "the saved Wi-Fi networks" : NULL;
}

void ui_settings_changed(void)
{
    ui_settings_save_soon();
    ui_nav_broadcast(UI_EV_LAYOUT);
    ui_nav_layout();
}

// ---- do not disturb ------------------------------------------------------------------------
int ui_dnd_mode(void)
{
    if (g_ui.set.on[SET_DND]) return UI_DND_ON;
    return g_ui.set.on[SET_DND_NIGHT] ? UI_DND_NIGHT : UI_DND_OFF;
}

bool ui_dnd_active(void) { return s_screen.dnd; }

// The moon button's "just this night" from before a restart, once the clock is set (there is no
// clock chip: after a power cut that is when the network answers).
static void dnd_restore(void)
{
    static bool s_done;
    time_t now = time(NULL);
    if (s_done || !ui_night_next_change(now)) return;
    s_done = true;
    ui_screen_dnd_restore(&s_screen, g_ui.set.dnd_hold, now, ui_night_now());
}

// Every second and after a change: tells everyone when do not disturb starts or ends.
static void dnd_check(void)
{
    dnd_restore();
    if (!ui_screen_dnd_update(&s_screen, ui_dnd_mode(), ui_night_now())) return;
    if (!s_built) return;
    ui_nav_broadcast(UI_EV_DND);
    ui_nav_badges();
}

void ui_dnd_set_mode(int mode)
{
    __atomic_store_n(&g_ui.set.on[SET_DND], mode == UI_DND_ON, __ATOMIC_RELEASE);
    __atomic_store_n(&g_ui.set.on[SET_DND_NIGHT], mode == UI_DND_NIGHT, __ATOMIC_RELEASE);
    ui_screen_dnd_mode_set(&s_screen);
    g_ui.set.dnd_hold = 0;
    ui_settings_save_soon();
    dnd_check();
}

void ui_dnd_toggle(void)
{
    int mode = ui_dnd_mode();
    int next = ui_screen_dnd_toggle(&s_screen, mode);
    if (mode != UI_DND_NIGHT) {
        ui_dnd_set_mode(next);
        return;
    }
    // Just this night (or this day) the other way, over a restart too.
    g_ui.set.dnd_hold = ui_screen_dnd_hold(&s_screen, ui_night_next_change(time(NULL)));
    ui_settings_save_soon();
    dnd_check();
}

// ---- focus sessions ------------------------------------------------------------------------
static void focus_finish(bool done)
{
    ui_screen_focus_end(&s_screen);
    dnd_check();
    ui_nav_broadcast(UI_EV_FOCUS);
    if (!done) return;
    // Do not disturb just ended (unless it is on anyway): a little celebration.
    if (!ui_screen_focus_celebrates(ui_ambient_active())) return;
    ui_toast("Focus done. Nice work!", TK.ok);
    ui_confetti(0, 0, UI_SCREEN_W, UI_SCREEN_H);
    ui_sound_event(UI_SOUND_DONE);
}

void ui_focus_start(int minutes)
{
    ui_screen_focus_start(&s_screen, lv_tick_get(), minutes);
    dnd_check();
    ui_nav_broadcast(UI_EV_FOCUS);
}

void ui_focus_stop(void)
{
    if (s_screen.focus_on) focus_finish(false);
}

bool ui_focus_active(void) { return s_screen.focus_on; }

int ui_focus_left_s(void) { return ui_screen_focus_left_s(&s_screen, lv_tick_get()); }

void ui_focus_text(char *buf, int n, bool short_form)
{
    int s = ui_focus_left_s();
    if (s < 0) {
        buf[0] = '\0';
        return;
    }
    int m = (s + 59) / 60;
    if (s < 60) snprintf(buf, n, "%s", short_form ? "Focus · <1 min" : "Focus · under a minute");
    else if (short_form) snprintf(buf, n, "Focus · %d min", m);
    else snprintf(buf, n, "Focus · %d min left", m);
}

// ---- music accent ---------------------------------------------------------------------------
// What the music widgets are tinted with in this theme.
static uint32_t accent_target(void)
{
    if (!g_ui.media.has_track || !g_ui.media.has_accent) return TK.id[UI_ID_MUSIC];
    uint32_t c = g_ui.media.accent & 0xFFFFFF;
    if (TK.fill_tiles) {
        // Aurora fills the tile with it, under white type: keep it deep enough.
        for (int i = 0; i < 10 && ui_luma(c) > 120; i++) c = ui_mix(0x000000, c, 15);
        for (int i = 0; i < 10 && ui_luma(c) < 40; i++) c = ui_mix(0xFFFFFF, c, 15);
        return c;
    }
    return ui_readable_accent(c);
}

uint32_t ui_music_accent(void) { return s_accent_now; }
uint32_t ui_music_accent_target(void) { return s_accent_to; }

static void accent_step(void *var, int32_t v)
{
    (void)var;
    s_accent_mix = v;
    // Around the colour wheel, not straight through RGB: opposite hues would meet in grey.
    s_accent_now = ui_mix_hue(s_accent_from, s_accent_to, v);
    ui_nav_broadcast(UI_EV_ACCENT);
}

static void accent_retarget(bool animate)
{
    uint32_t target = accent_target();
    if (target == s_accent_to && s_accent_mix >= 256) return;
    lv_anim_delete(&s_accent_mix, accent_step);
    s_accent_from = s_accent_now;
    s_accent_to = target;
    if (!animate || !ANIM || !s_built) {
        s_accent_mix = 256;
        s_accent_now = target;
        if (s_built) ui_nav_broadcast(UI_EV_ACCENT);
        return;
    }
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, &s_accent_mix);
    lv_anim_set_exec_cb(&a, accent_step);
    lv_anim_set_values(&a, 0, 256);
    lv_anim_set_duration(&a, UI_DUR_SLOW);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
    lv_anim_start(&a);
}

// ---- backlight ------------------------------------------------------------------------------
bool ui_board_has(uint32_t cap) { return (board_caps() & cap) != 0; }

static int s_bl_target = -1;    // the level last aimed at (dimming boards)
static int s_bl_sent = -1;      // the level the board was last given
static int s_bl_preview = -1;   // ui_backlight_preview(); -1 none
static int32_t s_bl_anim;       // the fade's variable

static bool bl_dims(void) { return ui_board_has(BOARD_CAP_BACKLIGHT_LEVEL); }

static void bl_send(int v)
{
    if (v == s_bl_sent) return;  // the board is only called when the level changes
    s_bl_sent = v;
    board_backlight_level(v);
}

static void bl_step(void *var, int32_t v)
{
    (void)var;
    bl_send((int)v);
}

// What the screen should be lit at now (dimming boards).
static int bl_wanted(void)
{
    return ui_screen_backlight(&s_screen, s_bl_preview, ui_night_now(), g_ui.set.num[SETN_BRIGHTNESS],
                               g_ui.set.num[SETN_NIGHT_BRIGHTNESS]);
}

static void bl_apply(bool animate)
{
    if (!bl_dims()) return;
    int target = bl_wanted();
    if (target == s_bl_target) return;
    s_bl_target = target;
    lv_anim_delete(&s_bl_anim, bl_step);
    if (!animate || !ANIM || s_bl_sent < 0 || s_bl_sent == target) {
        bl_send(target);
        return;
    }
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, &s_bl_anim);
    lv_anim_set_exec_cb(&a, bl_step);
    lv_anim_set_values(&a, s_bl_sent, target);
    lv_anim_set_duration(&a, UI_BL_FADE_MS);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);
}

void ui_backlight_preview(int pct)
{
    if (pct > 100) pct = 100;
    if (!bl_dims()) {
        // On / off only: 0 turns it off for now, anything else puts it back as it should be.
        s_bl_preview = pct;
        ui_platform_backlight(pct != 0 && !s_screen.asleep);
        if (pct > 0) s_bl_preview = -1;
        return;
    }
    s_bl_preview = pct < 0 ? -1 : pct;
    bl_apply(pct < 0);  // a slider being dragged follows the finger; letting go fades back
}

// While the screen is dark nothing is drawn: stats, covers and the clock still update the
// objects, but with invalidation off nothing becomes dirty, so LVGL's refresh timer stays
// parked and the CPU and the PSRAM frame buffer rest. Touch is still read (its own timer).
// On wake the whole screen is redrawn once before the backlight comes back, so the frame
// from before the sleep never flashes. Called only on a change, so the counts stay paired.
static void render_pause(bool pause)
{
    lv_display_t *d = lv_display_get_default();
    if (!d) return;
    lv_display_enable_invalidation(d, !pause);
    if (pause) return;
    lv_obj_invalidate(lv_screen_active());
    lv_obj_invalidate(lv_layer_top());
    lv_refr_now(d);
}

// Lights the screen for UI_SCREEN_WAKE_HOLD_MS as if it had been touched (a dark screen wakes,
// Standby stays), when ui_screen_alert_wakes allows it.
static void wake_for_alert(void)
{
    if (!ui_screen_alert_wakes(&s_screen, g_ui.set.on[SET_NIGHT_OFF], ui_night_now())) return;
    lv_display_trigger_activity(NULL);
}

// ---- "Allow?" before a firmware update ------------------------------------------------------
// Built on first use, like the update sheet. This draws; when Allow counts, when the dialog goes
// away and whether the screen stays lit are decided by oc_dialog_* (ota_consent.h, host-tested).

static lv_obj_t *s_ask, *s_ask_count, *s_ask_allow;
static lv_timer_t *s_ask_timer;
static oc_dialog_t s_ask_dlg;
static char s_ask_computer[40], s_ask_version[40];
static bool s_ask_older, s_ask_github;
static ui_update_ask_cb_t s_ask_cb;

static bool ask_visible(void) { return s_ask && !lv_obj_has_flag(s_ask, LV_OBJ_FLAG_HIDDEN); }

static void ask_answer(bool allow)
{
    ui_update_ask_hide();
    if (s_ask_cb.answer) s_ask_cb.answer(allow);
}

static void ask_allow_cb(lv_event_t *e)
{
    (void)e;
    if (oc_dialog_click(&s_ask_dlg, s_screen.asleep)) ask_answer(true);
}

static void ask_press_cb(lv_event_t *e)
{
    switch (lv_event_get_code(e)) {
    case LV_EVENT_PRESSED: oc_dialog_press(&s_ask_dlg, lv_tick_get(), s_screen.asleep); break;
    case LV_EVENT_RELEASED: {
        if (s_ask_allow && !ui_release_inside(s_ask_allow)) {
            oc_dialog_cancel_press(&s_ask_dlg);
            break;
        }
        oc_dialog_release(&s_ask_dlg);
        break;
    }
    case LV_EVENT_PRESS_LOST:
    case LV_EVENT_SCROLL_BEGIN:
    case LV_EVENT_DEFOCUSED:
    case LV_EVENT_DELETE: oc_dialog_cancel_press(&s_ask_dlg); break;
    default: break;
    }
}
static void ask_deny_cb(lv_event_t *e) { (void)e; ask_answer(false); }

static void ask_tick(lv_timer_t *t)
{
    (void)t;
    if (!ask_visible()) return;
    bool asking = s_ask_cb.still_open ? s_ask_cb.still_open() : true;
    if (oc_dialog_should_close(&s_ask_dlg, asking)) ui_update_ask_hide();  // timed out, or answered elsewhere
}

static void ask_drop_objects(void)
{
    if (s_ask) {
        lv_obj_delete(s_ask);
        s_ask = s_ask_count = s_ask_allow = NULL;
    }
}

void ui_update_ask_hide(void)
{
    if (s_ask_timer) {
        lv_timer_delete(s_ask_timer);
        s_ask_timer = NULL;
    }
    ask_drop_objects();
    oc_dialog_close(&s_ask_dlg);
}

static void ask_build(void)
{
    s_ask = ui_layer_box(UI_LAYER_ASK);
    lv_obj_set_size(s_ask, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(s_ask, UI_HEX(TK.bg), 0);
    lv_obj_set_style_bg_opa(s_ask, LV_OPA_COVER, 0);
    lv_obj_add_flag(s_ask, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath can be pressed

    lv_obj_t *col = ui_vbox(s_ask, UI_SP_M);
    lv_obj_set_width(col, 560);
    lv_obj_set_flex_align(col, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_center(col);

    char line[160];
    const char *title = s_ask_github ? "Update available" : "Install new firmware?";
    const char *ver = s_ask_version[0] ? s_ask_version : "";
    if (s_ask_github) {
        const char *warning = s_ask_older ? " This is an OLDER version." : "";
        if (ver[0]) snprintf(line, sizeof(line), "Version v%s (from GitHub). Install now?%s", ver, warning);
        else snprintf(line, sizeof(line), "A new version (from GitHub). Install now?%s", warning);
    } else if (ver[0]) {
        snprintf(line, sizeof(line), "Firmware v%s from %s.%s", ver, s_ask_computer[0] ? s_ask_computer : "a computer",
                 s_ask_older ? " This is an OLDER version." : "");
    } else {
        snprintf(line, sizeof(line), "New firmware from %s.%s", s_ask_computer[0] ? s_ask_computer : "a computer",
                 s_ask_older ? " This is an OLDER version." : "");
    }
    lv_obj_t *t = ui_label(col, FT.title, TK.text, title);
    lv_obj_set_style_text_align(t, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_t *b = ui_label(col, FT.body, TK.text2, line);
    lv_obj_set_width(b, LV_PCT(100));
    lv_obj_set_style_text_align(b, LV_TEXT_ALIGN_CENTER, 0);
    if (s_ask_github && s_ask_computer[0]) {
        snprintf(line, sizeof(line), "Asked by %s", s_ask_computer);
        lv_obj_t *by = ui_label(col, FT.label, TK.text3, line);
        lv_obj_set_style_text_align(by, LV_TEXT_ALIGN_CENTER, 0);
    }
    lv_obj_t *hint = ui_label(col, FT.label, TK.text3, "Restarts when done. No answer within a minute counts as Deny.");
    lv_obj_set_width(hint, LV_PCT(100));
    lv_obj_set_style_text_align(hint, LV_TEXT_ALIGN_CENTER, 0);

    lv_obj_t *row = ui_hbox(col, UI_SP_L);
    lv_obj_set_style_pad_top(row, UI_SP_L, 0);
    lv_obj_t *deny = ui_button(row, s_ask_github ? "Not now" : "Deny", UI_BTN_SECONDARY, ask_deny_cb, NULL);
    lv_obj_set_width(deny, 200);
    s_ask_allow = ui_button(row, s_ask_github ? "Install" : "Allow", UI_BTN_PRIMARY, ask_allow_cb, NULL);
    lv_obj_set_width(s_ask_allow, 200);
    lv_obj_remove_flag(s_ask_allow, LV_OBJ_FLAG_PRESS_LOCK);
    lv_obj_add_event_cb(s_ask_allow, ask_press_cb, LV_EVENT_ALL, NULL);
}

void ui_update_ask(const char *computer, const char *version, bool older, bool github, const ui_update_ask_cb_t *cb)
{
    snprintf(s_ask_computer, sizeof(s_ask_computer), "%s", computer ? computer : "");
    snprintf(s_ask_version, sizeof(s_ask_version), "%s", version ? version : "");
    s_ask_older = older;
    s_ask_github = github;
    memset(&s_ask_cb, 0, sizeof(s_ask_cb));
    if (cb) s_ask_cb = *cb;
    ui_update_ask_hide();
    ui_layer_going_up(UI_LAYER_ASK);  // the question must be seen
    ask_build();
    oc_dialog_open(&s_ask_dlg, lv_tick_get());
    if (!s_ask_timer) s_ask_timer = lv_timer_create(ask_tick, OC_POLL_MS, NULL);
    lv_display_trigger_activity(NULL);  // wake a dark screen: this is why someone should look
}

static void wake_pressed(lv_event_t *e)
{
    lv_indev_t *indev = lv_event_get_param(e);
    if (indev) lv_indev_wait_release(indev);
}

// Four times a second: what the screen should do (ui_screen_sleep decides), then doing it.
static void sleep_cb(lv_timer_t *t)
{
    (void)t;
    ui_screen_in_t in = {
        .now = lv_tick_get(),
        .online = hub_session_online(),
        .idle_ms = lv_display_get_inactive_time(NULL),
        .night = ui_night_now(),
        .sleep_with_pc = g_ui.set.on[SET_SLEEP_WITH_PC],
        .pc_display_off = (g_ui.caps & CAP_DISPLAY) && g_ui.pc_display_off,
        .off_at_night = g_ui.set.on[SET_NIGHT_OFF],
        .standby_on = g_ui.set.on[SET_AMBIENT],
        .idle_off_min = g_ui.set.num[SETN_IDLE_OFF_MIN],
        .standby_min = g_ui.set.num[SETN_STANDBY_MIN],
        .held = ui_layers_holds_standby(ui_layers_now()),
        .updating = update_visible(),
        .asking = oc_dialog_keeps_screen_lit(&s_ask_dlg),
        .standby_shown = ui_ambient_active(),
    };
    ui_screen_decision_t d = ui_screen_sleep(&s_screen, &in);
    if (d.wake) lv_display_trigger_activity(NULL);
    if (d.open_standby) ui_ambient_show(true);
    if (d.changed) {
        bool sleep = d.asleep;
        hub_session_set_screen(!sleep);  // on wake before the redraw: the cover is on its way sooner
        // An invisible sheet over everything while the screen is off, so the touch
        // that wakes it doesn't also press whatever is underneath.
        ui_show(s_wake_catcher, sleep);
        ui_layer_restack();
        if (sleep) {
            ui_nav_launcher(false);
            ui_ambient_show(false);  // the screen wakes up where it was, not on Standby
            if (!bl_dims()) ui_platform_backlight(false);
            render_pause(true);
        } else {
            render_pause(false);
            oc_dialog_woke(&s_ask_dlg, lv_tick_get());  // the touch that woke it must not answer
            ui_needs_you_woke();
            if (!bl_dims()) ui_platform_backlight(true);
        }
    }
    bl_apply(true);  // wake, sleep, night starting or ending: fade (nothing when unchanged)
}

bool ui_screen_asleep(void) { return s_screen.asleep; }

// ---- battery --------------------------------------------------------------------------------
// Boards without one (the ESP32-S3-Touch-LCD-7) never report anything, and nothing is shown.
static void power_poll(void)
{
    int pct = 0;
    bool charging = false;
    bool present = board_power_get(&pct, &charging);
    if (!present) pct = 0, charging = false;
    pct = pct < 0 ? 0 : pct > 100 ? 100 : pct;
    if (present == g_ui.power.present && pct == g_ui.power.pct && charging == g_ui.power.charging) return;
    g_ui.power.present = present;
    g_ui.power.pct = pct;
    g_ui.power.charging = charging;
    ui_nav_broadcast(UI_EV_POWER);
}

// ---- clock tick -----------------------------------------------------------------------------
static void forget_pc_data(uint32_t session)
{
    // The PC went away: don't keep showing stale numbers.
    uint32_t cleared = ui_model_forget_pc();
    hub_session_dropped(session);  // the companion is told if this session carries on (`forgot`)
    ui_set_album_art(NULL, 0, 0);
    uint32_t told = 0;  // countdowns and sites share an event: once is enough
    for (int k = 0; k < UI_PC_COUNT; k++) {
        int ev = ui_pc_event(k);
        if (!(cleared & (1u << k)) || (told & (1u << ev))) continue;
        told |= 1u << ev;
        ui_nav_broadcast(ev);
    }
    accent_retarget(true);
}

// The board's date turned (or its clock just became set): what is worked out from the date is
// asked again, once. Weather (today's entry, "Now") and the agenda (a countdown's days) are the
// two things that read it; their pages, Home's tiles and Standby follow these events.
static void date_check(void)
{
    static int s_ymd;
    int ymd = ui_wx_clock_now().ymd;  // 0 while the clock is not set
    if (ymd == s_ymd) return;
    s_ymd = ymd;
    if (ymd == 0) return;
    ui_nav_broadcast(UI_EV_WEATHER);
    ui_nav_broadcast(UI_EV_AGENDA);
}

static void tick_cb(lv_timer_t *t)
{
    uint32_t session = hub_session_number();  // before the clock is read: see hub_session_dropped
    bool online = hub_session_online();
    if (online != g_ui.online) {
        bool was = g_ui.online;
        g_ui.online = online;
        if (online) g_ui.ever_online = true;
        if (was && !online) forget_pc_data(session);
        ui_nav_broadcast(UI_EV_ONLINE);
        ui_nav_layout();
    }
    // The media position between messages, and a seek or volume change the computer never
    // confirmed. `t` is NULL when this is called directly (not by the 1 s timer), which must
    // not add a second.
    if (ui_model_tick(t != NULL)) ui_nav_broadcast(UI_EV_MEDIA);
    power_poll();
    if (ui_screen_focus_due(&s_screen, lv_tick_get())) focus_finish(true);
    dnd_check();
    date_check();
    ui_nav_broadcast(UI_EV_TICK);
    if (t) ui_nav_evict();  // from the timer only: no page's own event is running
}

// ---- building -------------------------------------------------------------------------------
static void build_all(void)
{
    lv_obj_t *scr = lv_screen_active();
    lv_obj_set_style_bg_color(scr, UI_HEX(TK.bg), 0);
    lv_obj_set_style_bg_opa(scr, LV_OPA_COVER, 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);
    ui_nav_build(scr);
    s_built = true;
    ui_nav_layout();
    tick_cb(NULL);
}

static void rebuild_now(void *unused)
{
    (void)unused;
    s_rebuild_pending = false;
    int tab = ui_nav_tab();
    bool update_shown = update_visible();
    bool ask_shown = ask_visible();

    ui_nav_broadcast(UI_EV_DESTROY);
    s_built = false;
    ui_overlays_clear();
    lv_obj_clean(lv_screen_active());
    if (s_update) {
        lv_obj_delete(s_update);
        s_update = NULL;
    }
    ask_drop_objects();   // the question's state stays; only its objects are built again below
    ui_theme_load(ui_settings_theme());
    lv_anim_delete(&s_accent_mix, accent_step);
    s_accent_mix = 256;
    s_accent_now = s_accent_to = accent_target();
    build_all();
    ui_nav_show(tab);
    if (update_shown) ui_show_update(0);
    if (ask_shown) ask_build();   // a theme change: the same question, in the new colours
}

void ui_rebuild(void)
{
    if (s_rebuild_pending) return;
    s_rebuild_pending = true;
    lv_async_call(rebuild_now, NULL);
}

// ---- public API ---------------------------------------------------------------------------
void ui_init(void)
{
    settings_load(&g_ui.set);
    memset(g_ui.hist, 255, sizeof(g_ui.hist));
    for (int i = 0; i < UI_CHART_POINTS; i++) g_ui.net_hist[0][i] = g_ui.net_hist[1][i] = -1;
    // Until a companion says what it supports, show the basics.
    g_ui.caps = CAP_STATS_CPU | CAP_STATS_RAM;
    g_ui.media.volume = g_ui.media.vol.shown = g_ui.media.vol.reported = -1;
    g_ui.media.shuffle.shown = g_ui.media.shuffle.reported = -1;
    g_ui.media.repeat.shown = g_ui.media.repeat.reported = -1;
    ui_screen_init(&s_screen);
    dnd_restore();
    // As before: set straight, nobody told; the night hours are first noted by the next tick.
    s_screen.dnd = ui_screen_dnd_compute(&s_screen, ui_dnd_mode(), ui_night_now());
    g_ui.online = hub_session_online();
    g_ui.ever_online = g_ui.online;
    ui_theme_init(ui_settings_theme());
    s_accent_now = s_accent_to = s_accent_from = accent_target();

    build_all();
    ui_nav_show(UI_TAB_HOME);

    lv_timer_create(tick_cb, 1000, NULL);

    s_wake_catcher = ui_layer_box(UI_LAYER_WAKE);
    lv_obj_set_size(s_wake_catcher, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_add_flag(s_wake_catcher, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN | LV_OBJ_FLAG_PRESS_LOCK);
    lv_obj_add_event_cb(s_wake_catcher, wake_pressed, LV_EVENT_PRESSED, NULL);
    ui_screen_start(&s_screen, lv_tick_get());
    lv_timer_create(sleep_cb, 250, NULL);
    bl_apply(false);  // the saved brightness from the start
    ui_sound_init();
}

void ui_set_capabilities(uint32_t caps)
{
    if (caps == g_ui.caps) return;
    g_ui.caps = caps;
    ui_nav_broadcast(UI_EV_LAYOUT);
    ui_nav_layout();
}

// ---- the model's seam (ui_model.h) -------------------------------------------------------------
uint32_t ui_model_now(void) { return lv_tick_get(); }

// The computer's data of this kind was stored: the pages hear about it, then what hangs off it.
void ui_model_stored(int kind)
{
    ui_nav_broadcast(ui_pc_event(kind));
    switch (kind) {
    case UI_PC_MEDIA:
        accent_retarget(true);
        break;
    case UI_PC_SITES:
    case UI_PC_GITHUB:
    case UI_PC_TRANSIT:
        ui_nav_badges();
        break;
    case UI_PC_CLAUDE:
        ui_nav_badges();
        claude_track_permission();
        break;
    default:
        break;
    }
}

void ui_media_seek(int seconds)
{
    if (!ui_model_seek(&seconds)) return;
    char id[24];
    snprintf(id, sizeof(id), "seek:%d", seconds);
    ui_actions_send(UI_ACT_MEDIA, id);
    ui_nav_broadcast(UI_EV_MEDIA);
}

void ui_media_volume(int pct)
{
    if (!ui_model_volume(&pct)) return;
    char id[24];
    snprintf(id, sizeof(id), "volume:%d", pct);
    ui_actions_send(UI_ACT_MEDIA, id);
}

void ui_media_shuffle(void)
{
    int on = ui_model_shuffle();
    if (on < 0) return;
    ui_actions_send(UI_ACT_MEDIA, on ? "shuffle:on" : "shuffle:off");
    ui_nav_broadcast(UI_EV_MEDIA);
}

void ui_media_repeat(void)
{
    int repeat = ui_model_repeat();
    if (repeat < 0) return;
    char id[24];
    snprintf(id, sizeof(id), "repeat:%s", ui_repeat_word(repeat));
    ui_actions_send(UI_ACT_MEDIA, id);
    ui_nav_broadcast(UI_EV_MEDIA);
}

static int count_objs(lv_obj_t *o)
{
    int n = 1;
    uint32_t k = lv_obj_get_child_count(o);
    for (uint32_t i = 0; i < k; i++) n += count_objs(lv_obj_get_child(o, i));
    return n;
}

int ui_obj_count(void) { return count_objs(lv_screen_active()) + count_objs(lv_layer_top()); }

int ui_page_obj_count(int tab)
{
    lv_obj_t *root = ui_nav_root(tab);
    return root ? count_objs(root) : -1;
}

// Scales the centre square of the cover to n x n once, so nothing is scaled
// at draw time: a box filter going down, bilinear going up.
static uint8_t *scale_square(const uint16_t *src, int w, int h, int n)
{
    uint16_t *dst = lv_malloc((size_t)n * n * 2);
    if (!dst) return NULL;
    int side = w < h ? w : h, x0 = (w - side) / 2, y0 = (h - side) / 2;
    for (int ty = 0; ty < n; ty++) {
        for (int tx = 0; tx < n; tx++) {
            uint32_t r = 0, g = 0, b = 0, cnt = 0;
            if (n < side) {
                int sy0 = y0 + ty * side / n, sy1 = y0 + (ty + 1) * side / n;
                int sx0 = x0 + tx * side / n, sx1 = x0 + (tx + 1) * side / n;
                for (int y = sy0; y < sy1 || y == sy0; y++) {
                    for (int x = sx0; x < sx1 || x == sx0; x++) {
                        uint16_t p = src[y * w + x];
                        r += p >> 11;
                        g += (p >> 5) & 0x3F;
                        b += p & 0x1F;
                        cnt++;
                    }
                }
            } else {
                // Bilinear, in 1/256 steps.
                int fx = ((tx * 2 + 1) * side * 128) / n - 128, fy = ((ty * 2 + 1) * side * 128) / n - 128;
                if (fx < 0) fx = 0;
                if (fy < 0) fy = 0;
                int ix = fx >> 8, iy = fy >> 8, ax = fx & 255, ay = fy & 255;
                int ix1 = ix + 1 < side ? ix + 1 : ix, iy1 = iy + 1 < side ? iy + 1 : iy;
                const uint16_t p[4] = {src[(y0 + iy) * w + x0 + ix], src[(y0 + iy) * w + x0 + ix1],
                                       src[(y0 + iy1) * w + x0 + ix], src[(y0 + iy1) * w + x0 + ix1]};
                const int wt[4] = {(256 - ax) * (256 - ay), ax * (256 - ay), (256 - ax) * ay, ax * ay};
                for (int k = 0; k < 4; k++) {
                    r += (p[k] >> 11) * wt[k];
                    g += ((p[k] >> 5) & 0x3F) * wt[k];
                    b += (p[k] & 0x1F) * wt[k];
                }
                cnt = 65536;
            }
            dst[ty * n + tx] = (uint16_t)(((r / cnt) << 11) | ((g / cnt) << 5) | (b / cnt));
        }
    }
    return (uint8_t *)dst;
}

static void image_dsc(lv_image_dsc_t *d, uint8_t *px, int w, int h)
{
    memset(d, 0, sizeof(*d));
    if (!px) return;
    d->header.magic = LV_IMAGE_HEADER_MAGIC;
    d->header.cf = LV_COLOR_FORMAT_RGB565;
    d->header.w = w;
    d->header.h = h;
    d->header.stride = w * 2;
    d->data_size = (uint32_t)w * h * 2;
    d->data = px;
}

void ui_set_album_art(const uint8_t *rgb565, int w, int h)
{
    uint8_t *old = (uint8_t *)g_art.art.data, *old_thumb = (uint8_t *)g_art.thumb.data;
    uint8_t *big = NULL, *thumb = NULL;
    if (rgb565 && w > 0 && h > 0) {
        // The frame buffer from the network may not be aligned for 16-bit reads.
        size_t bytes = (size_t)w * h * 2;
        uint16_t *src = lv_malloc(bytes);
        if (src) {
            memcpy(src, rgb565, bytes);
            thumb = scale_square(src, w, h, UI_THUMB);
            if (w == UI_ART && h == UI_ART) {
                big = (uint8_t *)src;  // already the Music page's size (art_max): drawn 1:1, no copy
            } else {
                big = scale_square(src, w, h, UI_ART);
                lv_free(src);
            }
        }
        if (!big || !thumb) {
            lv_free(big);
            lv_free(thumb);
            big = thumb = NULL;
        }
    }
    // Pages drop their reference before the old pixels go.
    if (old) lv_image_cache_drop(&g_art.art);
    if (old_thumb) lv_image_cache_drop(&g_art.thumb);
    image_dsc(&g_art.art, big, UI_ART, UI_ART);
    image_dsc(&g_art.thumb, thumb, UI_THUMB, UI_THUMB);
    if (s_built) ui_nav_broadcast(UI_EV_ART);
    if (old) lv_free(old);
    if (old_thumb) lv_free(old_thumb);
}

void ui_show_update(int percent)
{
    if (percent >= 0) ui_layer_going_up(UI_LAYER_UPDATE);  // the progress must be seen
    if (!s_update) {
        // Built on first use: a plain sheet over everything.
        s_update = ui_layer_box(UI_LAYER_UPDATE);
        lv_obj_set_size(s_update, UI_SCREEN_W, UI_SCREEN_H);
        lv_obj_set_style_bg_color(s_update, UI_HEX(TK.bg), 0);
        lv_obj_set_style_bg_opa(s_update, LV_OPA_COVER, 0);
        lv_obj_add_flag(s_update, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath can be pressed
        s_update_text = ui_label(s_update, FT.title, TK.text, "");
        lv_obj_align(s_update_text, LV_ALIGN_CENTER, 0, -28);
        s_update_bar = ui_bar(s_update, TK.accent, TK.surface2);
        lv_obj_set_size(s_update_bar, 420, 8);
        lv_obj_align(s_update_bar, LV_ALIGN_CENTER, 0, 20);
        lv_obj_t *hint = ui_label(s_update, FT.label, TK.text3,
                                  "Keep the board plugged in");
        lv_obj_align(hint, LV_ALIGN_CENTER, 0, 64);
    }
    ui_show(s_update, percent >= 0);
    ui_layer_restack();  // over whatever was opened since it was last up
    if (percent < 0) return;
    if (percent > 100) percent = 100;
    lv_label_set_text_fmt(s_update_text, "%s  %d %%", "Updating", percent);
    lv_bar_set_value(s_update_bar, percent, LV_ANIM_OFF);
}

void ui_set_weather(const ui_weather_t *w)
{
    bool was = g_ui.weather.valid;
    if (w) g_ui.weather = *w;
    else g_ui.weather.valid = false;
    ui_nav_broadcast(UI_EV_WEATHER);
    if (was != g_ui.weather.valid) ui_nav_layout();  // the Weather app comes or goes
}

void ui_shopping_changed(void) { ui_nav_broadcast(UI_EV_SHOPPING); }

void ui_show_tab(int tab) { ui_nav_show(tab); }

void ui_show_launcher(bool open) { ui_nav_launcher(open); }

void ui_set_theme(int theme)
{
    ui_settings_set_theme(theme);
}
