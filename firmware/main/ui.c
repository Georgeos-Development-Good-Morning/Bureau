// The UI's core: the public API (ui.h) apart from what the computer sends (ui_model.c
// stores that in g_ui; this file tells the pages), the clock tick, screen sleep, the
// firmware-update overlay and rebuilds.
//
// The look lives in ui_theme.c (tokens) and ui_comp.c (components), the
// navigation in ui_nav.c, and each page in its own ui_<page>.c. See
// ui_internal.h for how they fit together.
//
// Kept cheap to draw on the ESP32-S3: flat fills (no shadows, blur or opacity
// layers), no scaled images, colour-only press feedback. Animations move or
// recolour small objects; the page slide and the sheet are short and, like
// every other animation, follow the Animations setting.
#include "ui.h"

#include <stdio.h>
#include <string.h>
#include <time.h>

#include "board_caps.h"
#include "board_power.h"
#include "hub_session.h"
#include "shopping.h"
#include "ui_internal.h"

ui_art_t g_art;

static lv_obj_t *s_wake_catcher, *s_update, *s_update_text, *s_update_bar;
static bool s_asleep, s_rebuild_pending, s_built;
static uint32_t s_offline_since;
static uint32_t s_accent_from, s_accent_to, s_accent_now;
static int s_accent_mix = 256;  // 0-256: how far from s_accent_from to s_accent_to

// ---- small shared helpers ---------------------------------------------------------------
int ui_degrees(float c)
{
    float t = g_ui.set.on[SET_FAHRENHEIT] ? c * 9 / 5 + 32 : c;
    return (int)(t + (t < 0 ? -0.5f : 0.5f));
}

const char *ui_temp_unit(void) { return g_ui.set.on[SET_FAHRENHEIT] ? "°F" : "°C"; }

const char *ui_weekday(int wday)
{
    static const char *const en[7] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
    if (wday < 0 || wday > 6) return "";
    return en[wday];
}

const char *ui_month(int mon)
{
    static const char *const en[12] = {"January", "February", "March", "April", "May", "June", "July",
                                       "August", "September", "October", "November", "December"};
    if (mon < 0 || mon > 11) return "";
    return en[mon];
}

bool ui_clock_text(char *buf, int n, int *hour24)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (hour24) *hour24 = tm.tm_hour;
    if (tm.tm_year < 120) {  // the clock is not set yet (no SNTP)
        snprintf(buf, n, "--:--");
        return false;
    }
    if (g_ui.set.on[SET_CLOCK_24H]) {
        snprintf(buf, n, "%02d:%02d", tm.tm_hour, tm.tm_min);
    } else {
        int h = tm.tm_hour % 12;
        snprintf(buf, n, "%d:%02d", h ? h : 12, tm.tm_min);
    }
    return true;
}

void ui_thousands(int v, char *buf, int n)
{
    char digits[16];
    snprintf(digits, sizeof(digits), "%d", v < 0 ? -v : v);
    int len = (int)strlen(digits), o = 0;
    if (v < 0 && o < n - 1) buf[o++] = '-';
    for (int i = 0; i < len && o < n - 1; i++) {
        if (i > 0 && (len - i) % 3 == 0 && o < n - 1) buf[o++] = ',';
        if (o < n - 1) buf[o++] = digits[i];
    }
    if (s_save_timer) lv_timer_pause(s_save_timer);
    if (!s_save_dirty) return;
    s_save_dirty = false;
    if (n > 0) buf[o] = '\0';
}

static void save_timer_cb(lv_timer_t *t)
{
    (void)t;
    ui_settings_flush();
}

void ui_settings_changed(void)
{
    s_save_dirty = true;
    if (!s_save_timer) s_save_timer = lv_timer_create(save_timer_cb, SETTINGS_SAVE_DELAY_MS, NULL);
    lv_timer_reset(s_save_timer);  // the delay counts from this change
    lv_timer_resume(s_save_timer);
}

void ui_rate_text(float kbps, char *num, int n, const char **unit)
{
    if (!(kbps > 0)) kbps = 0;  // also NaN
    if (kbps < 1000) {
        snprintf(num, n, "%d", (int)(kbps + 0.5f));
        *unit = "kb/s";
    } else if (kbps < 100000) {
        snprintf(num, n, "%.1f", kbps / 1000.0f);
        *unit = "Mb/s";
    } else if (kbps < 999500) {
        snprintf(num, n, "%d", (int)(kbps / 1000.0f + 0.5f));
        *unit = "Mb/s";
    } else {
        snprintf(num, n, "%.1f", kbps / 1e6f > 999 ? 999.0f : kbps / 1e6f);
        *unit = "Gb/s";
    }
}

// A site that answered badly. A failed check (UI_SITE_ERROR) is not news worth a dot.
static int site_down(void)
{
    for (int i = 0; i < g_ui.n_sites; i++) {
        if (g_ui.sites[i].state == UI_SITE_DOWN) return i;
    }
    return -1;
}

static int ci_failing(void)
{
    for (int i = 0; i < g_ui.github.n_ci; i++) {
        if (g_ui.github.ci[i].status == UI_CI_FAILURE) return i;
    }
    return -1;
}

static int metro_alert(void)
{
    if (!g_ui.set.on[SET_TRANSIT_METRO]) return -1;
    for (int i = 0; i < g_ui.transit.n_lines; i++) {
        if (g_ui.transit.lines[i].status == UI_LINE_ALERT) return i;
    }
    return -1;
}

// ---- agents ---------------------------------------------------------------------------------
// A session that finished its turn shows on Home ("Your turn") only for this long: an open
// Claude Code or omp window can wait for hours, and the Agents page lists it all the while.
#define INPUT_FRESH_S (15 * 60)

int ui_claude_waiting(bool with_input)
{
    int input = -1;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (ui_claude_blocked(s->state)) return i;  // sent most urgent first: a permission prompt wins
        int age = ui_claude_age(s->age_s);
        if (s->state == UI_CLAUDE_INPUT && input < 0 && age <= INPUT_FRESH_S) input = i;  // -1: unknown, counts
    }
    return with_input ? input : -1;
}

int ui_claude_age(int age_s)
{
    if (age_s < 0) return -1;
    uint32_t more = lv_tick_elaps(g_ui.claude_tick) / 1000;
    return age_s > 1000000000 - (int)more ? 1000000000 : age_s + (int)more;
}

void ui_duration_text(char *buf, int n, int sec, bool short_form)
{
    if (sec < 0) sec = 0;
    int d = sec / 86400, h = sec / 3600 % 24, m = sec / 60 % 60;
    if (sec < 60) snprintf(buf, n, "%d s", sec);
    else if (sec < 3600) snprintf(buf, n, "%d min", sec / 60);
    else if (d == 0 && (short_form || m == 0)) snprintf(buf, n, "%d h", sec / 3600);
    else if (d == 0) snprintf(buf, n, "%d h %d min", h, m);
    else if (short_form || h == 0) snprintf(buf, n, "%d d", d);
    else snprintf(buf, n, "%d d %d h", d, h);
}

// The name Home and Standby give a session: its project, else its agent ("omp"), else "An agent".
static const char *claude_name(int i)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    return s->project[0] ? s->project : s->agent[0] ? s->agent : "An agent";
}

void ui_claude_alert_text(char *buf, int n, int i, bool detail)
{
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    if (s->state == UI_CLAUDE_QUESTION) snprintf(buf, n, "%s has a question", claude_name(i));
    else if (detail && s->detail[0]) snprintf(buf, n, "%s needs approval · %s", claude_name(i), s->detail);
    else snprintf(buf, n, "%s needs approval", claude_name(i));
}

// Sessions that were waiting on an answer (permission or question) in the last message, so
// the toast and chime come once when a session starts waiting, not with every message.
static char s_claude_perm[UI_CLAUDE_SESSIONS][32];
static int s_claude_n_perm;

static const char *claude_key(const ui_claude_session_t *s) { return s->id[0] ? s->id : s->project; }

static void wake_for_alert(void);

static void claude_track_permission(void)
{
    char now[UI_CLAUDE_SESSIONS][32] = {{0}};  // rows past n are copied too
    int n = 0, fresh = -1;
    for (int i = 0; i < g_ui.claude.n_sessions; i++) {
        const ui_claude_session_t *s = &g_ui.claude.sessions[i];
        if (!ui_claude_blocked(s->state)) continue;
        snprintf(now[n], sizeof(now[n]), "%s", claude_key(s));
        bool seen = false;
        for (int k = 0; k < s_claude_n_perm; k++) seen |= strcmp(s_claude_perm[k], now[n]) == 0;
        if (!seen && fresh < 0) fresh = i;
        n++;
    }
    memcpy(s_claude_perm, now, sizeof(now));
    s_claude_n_perm = n;
    // The chime rings wherever the board is (Standby, the Claude page): it is the one thing a
    // sound is for. ui_sound_event stays quiet under do not disturb or with sounds off.
    if (fresh >= 0 && s_built && ui_tab_available(UI_TAB_CLAUDE)) ui_sound_event(UI_SOUND_ATTENTION);
    // A dark screen lights up for it (the "Alerts" setting), so the question can be seen.
    if (fresh >= 0 && s_built && g_ui.set.on[SET_CLAUDE_ALERTS] && ui_tab_available(UI_TAB_CLAUDE)) wake_for_alert();
    // The pop-up: the "Alerts" setting. Standby shows its own line; the Claude page already
    // shows it; do not disturb means no pop-up (the dot, Home's tile and the page still say it).
    if (fresh < 0 || !s_built || !g_ui.set.on[SET_CLAUDE_ALERTS] || ui_ambient_active() ||
        ui_nav_tab() == UI_TAB_CLAUDE || !ui_tab_available(UI_TAB_CLAUDE) || ui_dnd_active()) {
        return;
    }
    char msg[96];
    ui_claude_alert_text(msg, sizeof(msg), fresh, true);
    ui_toast(msg, TK.warn);
}

bool ui_attention(int tab)
{
    if (!g_ui.online || !ui_tab_available(tab)) return false;
    switch (tab) {
    case UI_TAB_AGENDA: return site_down() >= 0;
    case UI_TAB_GITHUB: return ci_failing() >= 0;
    case UI_TAB_TRANSIT: return metro_alert() >= 0;
    case UI_TAB_CLAUDE: return ui_claude_waiting(false) >= 0;
    default: return false;
    }
}

const char *ui_attention_text(int *tab)
{
    static char buf[80];
    static const char *const LINE_EN[] = {"Green", "Orange", "Yellow", "Blue"};
    static const char *const IDS[] = {"1", "2", "4", "5"};
    int i;
    // A Claude session blocked on a permission prompt or a question comes first: someone has
    // to answer it.
    if (ui_attention(UI_TAB_CLAUDE) && (i = ui_claude_waiting(false)) >= 0) {
        ui_claude_alert_text(buf, sizeof(buf), i, false);
        *tab = UI_TAB_CLAUDE;
    } else if (ui_attention(UI_TAB_AGENDA) && (i = site_down()) >= 0) {
        snprintf(buf, sizeof(buf), "%s is down", g_ui.sites[i].name);
        *tab = UI_TAB_AGENDA;
    } else if (ui_attention(UI_TAB_GITHUB) && (i = ci_failing()) >= 0) {
        snprintf(buf, sizeof(buf), "CI failing: %s", g_ui.github.ci[i].repo);
        *tab = UI_TAB_GITHUB;
    } else if (ui_attention(UI_TAB_TRANSIT) && (i = metro_alert()) >= 0) {
        int k = 0;
        while (k < 4 && strcmp(IDS[k], g_ui.transit.lines[i].id) != 0) k++;
        if (k < 4) snprintf(buf, sizeof(buf), "%s line disrupted", LINE_EN[k]);
        else snprintf(buf, sizeof(buf), "Metro disrupted");
        *tab = UI_TAB_TRANSIT;
    } else if (g_ui.online && ui_tab_available(UI_TAB_CLAUDE) && (i = ui_claude_waiting(true)) >= 0) {
        // Finished and waiting for a reply: worth a line, not a dot.
        snprintf(buf, sizeof(buf), "%s is waiting for you", claude_name(i));
        *tab = UI_TAB_CLAUDE;
    } else {
        return NULL;
    }
    return buf;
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
    g_ui.set.on[SET_THEME_AURORA] = theme == UI_THEME_AURORA;
    g_ui.set.on[SET_THEME_FROST] = theme == UI_THEME_FROST;
    settings_save(&g_ui.set);
    ui_rebuild();
}

static void accent_retarget(bool animate);

// A run of toggles is one write: the save waits until SETTINGS_SAVE_DELAY_MS after the last
// change (NVS is small and wears; settings_save skips what did not change). A power cut in
// that window loses only those last taps; the restarts the firmware makes itself (an update, a
// new identity) happen long after a person's last tap.
#define SETTINGS_SAVE_DELAY_MS 2000
static lv_timer_t *s_save_timer;
static bool s_save_dirty;

void ui_settings_flush(void)
{
    settings_save(&g_ui.set);
    ui_nav_broadcast(UI_EV_LAYOUT);
    ui_nav_layout();
}

// ---- do not disturb ------------------------------------------------------------------------
int ui_dnd_mode(void)
{
    if (g_ui.set.on[SET_DND]) return UI_DND_ON;
    return g_ui.set.on[SET_DND_NIGHT] ? UI_DND_NIGHT : UI_DND_OFF;
}

static bool dnd_compute(void)
{
    if (g_ui.focus_on) return true;  // a focus session is quiet whatever the setting
    switch (ui_dnd_mode()) {
    case UI_DND_ON: return true;
    case UI_DND_NIGHT: return g_ui.dnd_override >= 0 ? g_ui.dnd_override : ui_night_now();
    default: return false;
    }
}

// Every second and after a change: tells everyone when do not disturb starts or ends.
static void dnd_check(void)
{
    static bool s_night_was;
    bool night = ui_night_now();
    if (night != s_night_was) g_ui.dnd_override = -1;  // the schedule takes over again
    s_night_was = night;
    bool on = dnd_compute();
    if (on == g_ui.dnd) return;
    g_ui.dnd = on;
    if (!s_built) return;
    ui_nav_broadcast(UI_EV_DND);
    ui_nav_badges();
}

void ui_dnd_set_mode(int mode)
{
    g_ui.set.on[SET_DND] = mode == UI_DND_ON;
    g_ui.set.on[SET_DND_NIGHT] = mode == UI_DND_NIGHT;
    g_ui.dnd_override = -1;
    settings_save(&g_ui.set);
    dnd_check();
}

void ui_dnd_toggle(void)
{
    if (ui_dnd_mode() == UI_DND_NIGHT) {
        // Keeps the schedule: just this night (or this day) the other way.
        g_ui.dnd_override = !g_ui.dnd;
        dnd_check();
        return;
    }
    ui_dnd_set_mode(g_ui.dnd ? UI_DND_OFF : UI_DND_ON);
}

// ---- focus sessions ------------------------------------------------------------------------
static void focus_finish(bool done)
{
    g_ui.focus_on = false;
    dnd_check();
    ui_nav_broadcast(UI_EV_FOCUS);
    if (!done) return;
    // Do not disturb just ended (unless it is on anyway): a little celebration.
    ui_toast("Focus done. Nice work!", TK.ok);
    ui_confetti(0, 0, UI_SCREEN_W, UI_SCREEN_H);
    ui_sound_event(UI_SOUND_DONE);
}

void ui_focus_start(int minutes)
{
    if (minutes < 1) minutes = 1;
    if (minutes > 180) minutes = 180;
    g_ui.focus_on = true;
    g_ui.focus_end = lv_tick_get() + (uint32_t)minutes * 60000u;
    dnd_check();
    ui_nav_broadcast(UI_EV_FOCUS);
}

void ui_focus_stop(void)
{
    if (g_ui.focus_on) focus_finish(false);
}

int ui_focus_left_s(void)
{
    if (!g_ui.focus_on) return -1;
    int32_t left = (int32_t)(g_ui.focus_end - lv_tick_get());  // wraps safely
    return left > 0 ? (int)((left + 999) / 1000) : 0;
}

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

// ---- screen sleep ---------------------------------------------------------------------------
#define SLEEP_AFTER_MS (5 * 60 * 1000)  // "Sleep with PC": this long after the computer went away
#define WAKE_HOLD_MS   (60 * 1000)      // a touch (or a Claude alert) keeps the screen on this long
#define MIN_MS         (60u * 1000u)

bool ui_morning_now(void)
{
    if (!g_ui.set.on[SET_MORNING] || ui_night_now()) return false;
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    return tm.tm_year >= 120 && tm.tm_hour >= UI_MORNING_START && tm.tm_hour < UI_MORNING_END;
}

bool ui_night_now(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_year < 120) return false;  // clock not set yet
    int h = tm.tm_hour, start = CONFIG_BUREAU_NIGHT_START, end = CONFIG_BUREAU_NIGHT_END;
    return start > end ? (h >= start || h < end) : (h >= start && h < end);  // usually spans midnight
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
    if (s_asleep) return 0;
    if (s_bl_preview >= 0) return s_bl_preview;
    return g_ui.set.num[ui_night_now() ? SETN_NIGHT_BRIGHTNESS : SETN_BRIGHTNESS];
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
        ui_platform_backlight(pct != 0 && !s_asleep);
        if (pct > 0) s_bl_preview = -1;
        return;
    }
    s_bl_preview = pct < 0 ? -1 : pct;
    bl_apply(pct < 0);  // a slider being dragged follows the finger; letting go fades back
}

void ui_backlight_refresh(void) { bl_apply(true); }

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

// Lights the screen for WAKE_HOLD_MS as if it had been touched (a dark screen wakes, Standby
// stays). Not under do not disturb, and not in the hours the user asked for it to be off.
static void wake_for_alert(void)
{
    if (ui_dnd_active() || (g_ui.set.on[SET_NIGHT_OFF] && ui_night_now())) return;
    lv_display_trigger_activity(NULL);
}

// ---- "Allow?" before a firmware update ------------------------------------------------------
// Built on first use, like the update sheet. Allow is ignored for ASK_ARM_MS after the question
// appears and after the screen wakes: the touch that wakes a dark screen (or lands as the sheet
// appears) must not answer it.
#define ASK_ARM_MS 800

static lv_obj_t *s_ask, *s_ask_count, *s_ask_allow;
static lv_timer_t *s_ask_timer;
static uint32_t s_ask_armed;  // lv tick from which Allow counts
static char s_ask_computer[40], s_ask_version[40];
static bool s_ask_older, s_ask_github;
static ui_update_ask_cb_t s_ask_cb;

static bool ask_visible(void) { return s_ask && !lv_obj_has_flag(s_ask, LV_OBJ_FLAG_HIDDEN); }

static void ask_answer(bool allow)
{
    if (allow && (s_asleep || lv_tick_elaps(s_ask_armed) < ASK_ARM_MS)) return;  // not a deliberate tap
    ui_update_ask_hide();
    if (s_ask_cb.answer) s_ask_cb.answer(allow);
}

static void ask_allow_cb(lv_event_t *e) { (void)e; ask_answer(true); }
static void ask_deny_cb(lv_event_t *e) { (void)e; ask_answer(false); }

static void ask_tick(lv_timer_t *t)
{
    (void)t;
    if (!ask_visible()) return;
    if (s_ask_cb.still_open && !s_ask_cb.still_open()) ui_update_ask_hide();  // timed out, or answered elsewhere
}

bool ui_confirm_updates(void) { return g_ui.set.on[SET_CONFIRM_UPDATES]; }

void ui_update_ask_hide(void)
{
    if (s_ask_timer) {
        lv_timer_delete(s_ask_timer);
        s_ask_timer = NULL;
    }
    if (s_ask) {
        lv_obj_delete(s_ask);
        s_ask = s_ask_count = s_ask_allow = NULL;
    }
}

static void ask_build(void)
{
    s_ask = ui_box(lv_layer_top());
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
        snprintf(line, sizeof(line), "%s%s%s (from GitHub). Install now?", "Version ", ver[0] ? "v" : "", ver[0] ? ver : "?");
        if (!ver[0]) snprintf(line, sizeof(line), "A new version (from GitHub). Install now?");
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
    ui_ambient_show(false);   // the question must be seen
    ask_build();
    s_ask_armed = lv_tick_get();
    if (!s_ask_timer) s_ask_timer = lv_timer_create(ask_tick, 500, NULL);
    lv_display_trigger_activity(NULL);  // wake a dark screen: this is why someone should look
}

// Decides four times a second whether the screen should be lit.
static void sleep_cb(lv_timer_t *t)
{
    (void)t;
    if (hub_session_online()) s_offline_since = lv_tick_get();
    uint32_t idle = lv_display_get_inactive_time(NULL);
    uint32_t idle_off = g_ui.set.num[SETN_IDLE_OFF_MIN] * MIN_MS;  // 0: never
    bool sleep = (g_ui.set.on[SET_SLEEP_WITH_PC] && lv_tick_elaps(s_offline_since) > SLEEP_AFTER_MS) ||
                 (g_ui.set.on[SET_NIGHT_OFF] && ui_night_now()) ||
                 // Performance mode is watched without touching it: it keeps the screen on.
                 (idle_off && !g_ui.hold_ambient && idle > idle_off);
    if (idle < WAKE_HOLD_MS) sleep = false;  // someone just touched it (or ui_wake_screen)
    bool updating = s_update && !lv_obj_has_flag(s_update, LV_OBJ_FLAG_HIDDEN);
    if (updating) sleep = false;  // show update progress
    if (ask_visible()) {          // someone must see the "Allow?" question
        sleep = false;
        updating = true;          // and Standby must not cover it
    }
    // Standby after a while without a touch, unless the screen is about to go dark anyway
    // (sleep wins) or something full-screen is up.
    if (g_ui.set.on[SET_AMBIENT] && !sleep && !s_asleep && !updating && !g_ui.hold_ambient && !ui_ambient_active() &&
        idle > g_ui.set.num[SETN_STANDBY_MIN] * MIN_MS) {
        ui_ambient_show(true);
    }
    if (sleep != s_asleep) {
        s_asleep = sleep;
        // An invisible sheet over everything while the screen is off, so the touch
        // that wakes it doesn't also press whatever is underneath.
        ui_show(s_wake_catcher, sleep);
        if (sleep) {
            ui_nav_launcher(false);
            ui_ambient_show(false);  // the screen wakes up where it was, not on Standby
            if (!bl_dims()) ui_platform_backlight(false);
            render_pause(true);
        } else {
            render_pause(false);
            s_ask_armed = lv_tick_get();  // the touch that woke it must not answer
            if (!bl_dims()) ui_platform_backlight(true);
        }
    }
    bl_apply(true);  // wake, sleep, night starting or ending: fade (nothing when unchanged)
}

bool ui_screen_asleep(void) { return s_asleep; }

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
static void forget_pc_data(void)
{
    // The PC went away: don't keep showing stale numbers.
    uint32_t cleared = ui_model_forget_pc();
    s_claude_n_perm = 0;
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

static void tick_cb(lv_timer_t *t)
{
    bool online = hub_session_online();
    if (online != g_ui.online) {
        bool was = g_ui.online;
        g_ui.online = online;
        if (online) g_ui.ever_online = true;
        if (was && !online) forget_pc_data();
        ui_nav_broadcast(UI_EV_ONLINE);
        ui_nav_layout();
    }
    // The media position between messages, and a seek or volume change the computer never
    // confirmed. `t` is NULL when this is called directly (not by the 1 s timer), which must
    // not add a second.
    if (ui_model_tick(t != NULL)) ui_nav_broadcast(UI_EV_MEDIA);
    power_poll();
    if (g_ui.focus_on && ui_focus_left_s() == 0) focus_finish(true);
    dnd_check();
    ui_nav_broadcast(UI_EV_TICK);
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
    bool update_shown = s_update && !lv_obj_has_flag(s_update, LV_OBJ_FLAG_HIDDEN);
    bool ask_shown = ask_visible();

    ui_nav_broadcast(UI_EV_DESTROY);
    s_built = false;
    ui_overlays_clear();
    lv_obj_clean(lv_screen_active());
    if (s_update) {
        lv_obj_delete(s_update);
        s_update = NULL;
    }
    if (s_ask) ui_update_ask_hide();
    ui_theme_load(ui_settings_theme());
    lv_anim_delete(&s_accent_mix, accent_step);
    s_accent_mix = 256;
    s_accent_now = s_accent_to = accent_target();
    build_all();
    ui_nav_show(tab, false);
    if (update_shown) ui_show_update(0);
    if (ask_shown) {  // a theme change: the same question, in the new colours
        ui_update_ask_cb_t cb = s_ask_cb;
        char who[sizeof(s_ask_computer)], ver[sizeof(s_ask_version)];
        memcpy(who, s_ask_computer, sizeof(who));
        memcpy(ver, s_ask_version, sizeof(ver));
        ui_update_ask(who, ver, s_ask_older, s_ask_github, &cb);
    }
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
    g_ui.media.volume = g_ui.media.reported_vol = -1;
    g_ui.dnd_override = -1;
    g_ui.dnd = dnd_compute();
    g_ui.online = hub_session_online();
    g_ui.ever_online = g_ui.online;
    ui_theme_init(ui_settings_theme());
    s_accent_now = s_accent_to = s_accent_from = accent_target();

    build_all();
    ui_nav_show(UI_TAB_HOME, false);

    lv_timer_create(tick_cb, 1000, NULL);

    s_wake_catcher = ui_box(lv_layer_top());
    lv_obj_set_size(s_wake_catcher, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_add_flag(s_wake_catcher, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    s_offline_since = lv_tick_get();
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
    hub_session_send_action("media", id);
    ui_nav_broadcast(UI_EV_MEDIA);
}

void ui_media_volume(int pct)
{
    if (!ui_model_volume(&pct)) return;
    char id[24];
    snprintf(id, sizeof(id), "volume:%d", pct);
    hub_session_send_action("media", id);
}

const char *ui_reason_text(const char *error)
{
    // The standard reasons in PROTOCOL.md ("action_result") are already readable English.
    return error ? error : "";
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
    if (percent >= 0) ui_ambient_show(false);  // the progress must be seen
    if (!s_update) {
        // Built on first use: a plain sheet over everything.
        s_update = ui_box(lv_layer_top());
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

void ui_show_tab(int tab) { ui_nav_show(tab, true); }

void ui_show_launcher(bool open) { ui_nav_launcher(open); }

void ui_set_theme(int theme)
{
    ui_settings_set_theme(theme);
}
