// Hardware test: a full-screen check of what this board has, for the first flash of a new
// board. Opened from Settings > About; the back button returns to Settings.
//
//   ┌ ‹  Hardware test                                                         ┐
//   │ ┌ TOUCH ─────────┐  BOARD      model, Wi-Fi, memory                       │
//   │ │      ┼         │  SCREEN     backlight sweep (or blink)                 │
//   │ │                │  CLOCK      RTC vs system time, "Write clock now"      │
//   │ │ x 412 · y 233  │  SPEAKER    volume, test tone                          │
//   │ └────────────────┘  MIC, BATTERY, microSD                                 │
//
// Only what the board has is shown (board_caps()). The touch box shows one point: the
// display driver hands LVGL the first finger only (board_touch_read), so that is what the
// UI can see. Timers and the backlight preview end when it closes or the UI is rebuilt.
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "board_caps.h"
#include "net.h"
#include "ui_internal.h"

#ifdef ESP_PLATFORM
#include "esp_heap_caps.h"
#endif

#define TOUCH_W  300
#define LIST_X   (TOUCH_W + UI_GAP)
#define LIST_W   (UI_BODY_W - LIST_X)  // 456
#define ROW_TXT  (LIST_W - 10 - 2 * UI_SP_S - 2 * UI_SP_M)
#define DOT      32
#define SWEEP_MS 1200

static lv_obj_t *s_root, *s_area, *s_dot, *s_vline, *s_hline, *s_xy;
static lv_obj_t *s_wifi, *s_mem, *s_rtc, *s_sys, *s_write, *s_mic_bar, *s_mic_val, *s_batt, *s_sd, *s_vol;
static lv_timer_t *s_mic_timer, *s_blink;
static int32_t s_sweep;
static int s_touches, s_test_vol = -1;
static bool s_reopen;

// ---- helpers ----------------------------------------------------------------------------------
static lv_obj_t *group(lv_obj_t *parent, const char *title)
{
    lv_obj_t *c = ui_card(parent);
    lv_obj_set_size(c, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(c, UI_SP_S, 0);
    lv_obj_set_style_pad_ver(c, UI_SP_M, 0);
    lv_obj_set_flex_flow(c, LV_FLEX_FLOW_COLUMN);
    lv_obj_t *t = ui_section(c, title, TK.text2);
    lv_obj_set_style_margin_left(t, UI_SP_M, 0);
    lv_obj_set_style_margin_bottom(t, UI_SP_XS, 0);
    return c;
}

static lv_obj_t *info_row(lv_obj_t *card, const char *name)
{
    lv_obj_t *r = ui_list_row(card, name, NULL, NULL);
    lv_obj_t *v = ui_row_detail(r);
    lv_obj_set_style_text_font(v, FT.body, 0);
    ui_value_text(v, NULL, TK.text2);
    return v;
}

static lv_obj_t *button_row(lv_obj_t *card, const char *name, const char *btn, lv_event_cb_t cb)
{
    lv_obj_t *r = ui_list_row(card, name, NULL, NULL);
    lv_obj_t *b = ui_button(r, btn, UI_BTN_SECONDARY, cb, NULL);
    lv_obj_align(b, LV_ALIGN_RIGHT_MID, 0, 0);
    lv_obj_update_layout(b);
    ui_one_line(ui_row_title(r), ROW_TXT - lv_obj_get_width(b) - UI_SP_L);
    return b;
}

// "14:03:22" in the clock format chosen in Settings.
static void hms(char *buf, int n, time_t t)
{
    struct tm tm;
    localtime_r(&t, &tm);
    int h = tm.tm_hour;
    if (!g_ui.set.on[SET_CLOCK_24H]) h = h % 12 ? h % 12 : 12;
    snprintf(buf, n, g_ui.set.on[SET_CLOCK_24H] ? "%02d:%02d:%02d" : "%d:%02d:%02d", h, tm.tm_min, tm.tm_sec);
}

static bool system_time_set(time_t now)
{
    struct tm tm;
    localtime_r(&now, &tm);
    return tm.tm_year >= 120;
}

// ---- refresh ----------------------------------------------------------------------------------
static void slow_refresh(void)
{
    if (!s_root) return;
    char buf[64];
    if (s_wifi) {
        const char *ip = net_ip();
        if (net_connected() && ip && ip[0]) {
            snprintf(buf, sizeof(buf), "%d dBm · %s", net_rssi(), ip);
            ui_value_text(s_wifi, buf, TK.text2);
        } else {
            ui_value_text(s_wifi, TR("Not connected", "Non connecté"), TK.warn);
        }
    }
    if (s_mem) {
#ifdef ESP_PLATFORM
        snprintf(buf, sizeof(buf), "%u KB · %.1f MB", (unsigned)(heap_caps_get_free_size(MALLOC_CAP_INTERNAL) / 1024),
                 heap_caps_get_free_size(MALLOC_CAP_SPIRAM) / 1048576.0);
        ui_value_text(s_mem, buf, TK.text2);
#else
        ui_value_text(s_mem, NULL, TK.text2);
#endif
    }
    time_t now = time(NULL);
    bool sys_ok = system_time_set(now);
    if (s_sys) {
        if (sys_ok) hms(buf, sizeof(buf), now);
        ui_value_text(s_sys, sys_ok ? buf : TR("Not set", "Pas réglée"), sys_ok ? TK.text2 : TK.warn);
    }
    if (s_rtc) {
        time_t rtc;
        if (board_rtc_get(&rtc)) {
            char t[24];
            hms(t, sizeof(t), rtc);
            long diff = (long)(rtc - now);
            if (sys_ok && diff != 0 && diff > -100000 && diff < 100000) snprintf(buf, sizeof(buf), "%s (%+ld s)", t, diff);
            else snprintf(buf, sizeof(buf), "%s", t);
            ui_value_text(s_rtc, buf, TK.text2);
        } else {
            ui_value_text(s_rtc, TR("No answer", "Pas de réponse"), TK.warn);
        }
    }
    if (s_write) ui_enable(s_write, sys_ok);
    if (s_batt) {
        if (g_ui.power.present) {
            snprintf(buf, sizeof(buf), "%d %%%s", g_ui.power.pct, g_ui.power.charging ? TR(" · charging", " · en charge") : "");
            ui_value_text(s_batt, buf, TK.text2);
        } else {
            ui_value_text(s_batt, NULL, TK.text2);
        }
    }
    if (s_sd) {
        bool in = board_sd_present();
        ui_value_text(s_sd, in ? TR("Card mounted", "Carte montée") : TR("No card", "Aucune carte"), in ? TK.ok : TK.text2);
    }
}

static void mic_refresh(lv_timer_t *t)
{
    (void)t;
    if (!s_mic_bar) return;
    int peak = 0;
    if (!board_mic_level(&peak)) {
        lv_bar_set_value(s_mic_bar, 0, LV_ANIM_OFF);
        ui_value_text(s_mic_val, TR("No capture", "Pas de capture"), TK.warn);
        return;
    }
    // -60 dBFS (silence) .. 0 dBFS (full scale) across the bar.
    float db = peak > 0 ? 20.0f * log10f((float)peak / 32767.0f) : -60.0f;
    if (db < -60) db = -60;
    lv_bar_set_value(s_mic_bar, (int32_t)((db + 60) * 100 / 60), LV_ANIM_OFF);
    char buf[16];
    snprintf(buf, sizeof(buf), "%d dB", (int)lroundf(db));
    ui_value_text(s_mic_val, buf, TK.text2);
}

// ---- touch ------------------------------------------------------------------------------------
static void touch_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (!in || !s_area) return;
    lv_point_t p;
    lv_indev_get_point(in, &p);
    lv_area_t a;
    lv_obj_get_coords(s_area, &a);
    int x = p.x - a.x1, y = p.y - a.y1;
    int w = lv_area_get_width(&a), h = lv_area_get_height(&a);
    x = x < 0 ? 0 : x >= w ? w - 1 : x;
    y = y < 0 ? 0 : y >= h ? h - 1 : y;
    bool down = lv_event_get_code(e) != LV_EVENT_RELEASED;
    if (lv_event_get_code(e) == LV_EVENT_PRESSED) s_touches++;
    lv_obj_set_pos(s_dot, x - DOT / 2, y - DOT / 2);
    lv_obj_set_x(s_vline, x - 1);
    lv_obj_set_y(s_hline, y - 1);
    ui_bg(s_dot, down ? TK.accent : TK.text3);
    ui_show(s_dot, true);
    ui_show(s_vline, down);
    ui_show(s_hline, down);
    lv_label_set_text_fmt(s_xy, "x %d · y %d   (%d)", (int)p.x, (int)p.y, s_touches);
    ui_text_color(s_xy, TK.text);
}

// ---- backlight --------------------------------------------------------------------------------
static void sweep_step(void *var, int32_t v)
{
    (void)var;
    ui_backlight_preview((int)v);
}

static void sweep_done(lv_anim_t *a)
{
    (void)a;
    ui_backlight_preview(-1);
}

static void blink_end(lv_timer_t *t)
{
    (void)t;
    s_blink = NULL;  // a one-shot timer deletes itself
    ui_backlight_preview(-1);
}

static void backlight_cb(lv_event_t *e)
{
    (void)e;
    if (ui_board_has(BOARD_CAP_BACKLIGHT_LEVEL)) {
        // 100 % down to 10 % and back, whatever the Animations setting: this is the test.
        lv_anim_delete(&s_sweep, NULL);
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, &s_sweep);
        lv_anim_set_exec_cb(&a, sweep_step);
        lv_anim_set_values(&a, 100, 10);
        lv_anim_set_duration(&a, SWEEP_MS);
        lv_anim_set_playback_duration(&a, SWEEP_MS);
        lv_anim_set_completed_cb(&a, sweep_done);
        lv_anim_start(&a);
        return;
    }
    if (s_blink) return;
    ui_backlight_preview(0);  // off for half a second
    s_blink = lv_timer_create(blink_end, 500, NULL);
    lv_timer_set_repeat_count(s_blink, 1);
}

// ---- clock, speaker ---------------------------------------------------------------------------
static void write_clock_cb(lv_event_t *e)
{
    (void)e;
    time_t now = time(NULL);
    if (!system_time_set(now)) return;
    bool ok = board_rtc_set(now);
    ui_toast(ok ? TR("Clock chip set to the system time", "Puce d'horloge réglée sur l'heure système")
                : TR("The clock chip did not answer", "La puce d'horloge ne répond pas"),
             ok ? TK.ok : TK.warn);
    slow_refresh();
}

static void vol_paint(void)
{
    if (s_vol) ui_fill_slider_text(s_vol, s_test_vol, LIST_W - 10 - 2 * UI_SP_S - 2 * UI_SP_M - 150, TK.on_accent, TK.text2);
}

static void vol_cb(lv_event_t *e)
{
    (void)e;
    s_test_vol = (int)lv_slider_get_value(s_vol);
    vol_paint();
}

static void tone_cb(lv_event_t *e)
{
    (void)e;
    ui_sound_play(UI_SOUND_TEST, s_test_vol);
}

static void back_cb(lv_event_t *e)
{
    (void)e;
    ui_selftest_close();
}

// ---- building ---------------------------------------------------------------------------------
static void touch_card(lv_obj_t *body)
{
    lv_obj_t *c = ui_card(body);
    lv_obj_set_size(c, TOUCH_W, UI_BODY_H);
    lv_obj_t *t = ui_section(c, TR("TOUCH", "TOUCHER"), TK.text2);
    lv_obj_set_pos(t, 0, 0);
    int aw = TOUCH_W - 2 * UI_PAD_CARD, ah = UI_BODY_H - 2 * UI_PAD_CARD - 28 - 84;
    s_area = ui_rect(c, 0, 28, aw, ah, TK.surface2, UI_R_CHIP);
    lv_obj_add_flag(s_area, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_remove_flag(s_area, LV_OBJ_FLAG_GESTURE_BUBBLE | LV_OBJ_FLAG_SCROLL_CHAIN);
    lv_obj_set_style_clip_corner(s_area, false, 0);
    lv_obj_add_event_cb(s_area, touch_cb, LV_EVENT_PRESSED, NULL);
    lv_obj_add_event_cb(s_area, touch_cb, LV_EVENT_PRESSING, NULL);
    lv_obj_add_event_cb(s_area, touch_cb, LV_EVENT_RELEASED, NULL);
    s_vline = ui_rect(s_area, 0, 0, 2, ah, ui_mix(TK.accent, TK.surface2, 45), 0);
    s_hline = ui_rect(s_area, 0, 0, aw, 2, ui_mix(TK.accent, TK.surface2, 45), 0);
    s_dot = ui_rect(s_area, 0, 0, DOT, DOT, TK.accent, UI_R_FULL);
    ui_show(s_vline, false);
    ui_show(s_hline, false);
    ui_show(s_dot, false);
    s_xy = ui_label(c, FT.body, TK.text3, TR("Touch the box", "Touchez la zone"));
    ui_one_line(s_xy, aw);
    lv_obj_set_pos(s_xy, 0, 28 + ah + UI_SP_M);
    lv_obj_t *n = ui_label(c, FT.caption, TK.text2,
                           TR("One point at a time: the touch driver reports the first finger.",
                              "Un point à la fois : le pilote tactile ne donne que le premier doigt."));
    lv_obj_set_width(n, aw);
    lv_label_set_long_mode(n, LV_LABEL_LONG_WRAP);
    lv_obj_set_pos(n, 0, 28 + ah + UI_SP_M + 30);
}

static void build(void)
{
    s_root = ui_box(lv_layer_top());
    lv_obj_set_size(s_root, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_add_flag(s_root, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath can be pressed
    lv_obj_set_style_bg_color(s_root, UI_HEX(TK.bg), 0);
    lv_obj_set_style_bg_opa(s_root, LV_OPA_COVER, 0);
    g_ui.hold_ambient = true;

    // Header: back, icon, title.
    lv_obj_t *back = ui_icon_btn(s_root, LV_SYMBOL_LEFT, UI_TAP, UI_BTN_SECONDARY, back_cb, NULL);
    lv_obj_set_pos(back, UI_MARGIN, (UI_HEADER_H - UI_TAP) / 2);
    lv_obj_set_ext_click_area(back, 8);
    lv_obj_set_style_bg_color(back, UI_HEX(TK.surface), 0);
    lv_obj_t *icon = ui_icon(s_root, UI_GLYPH_GEAR, 26, TK.id[UI_ID_SETTINGS]);
    lv_obj_set_pos(icon, UI_MARGIN + UI_TAP + 16, (UI_HEADER_H - 26) / 2);
    lv_obj_t *t = ui_label(s_root, FT.title, TK.text, TR("Hardware test", "Test du matériel"));
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, UI_MARGIN + UI_TAP + 16 + 26 + 12, (UI_HEADER_H - lv_font_get_line_height(FT.title)) / 2);

    lv_obj_t *body = ui_box(s_root);
    lv_obj_set_pos(body, UI_BODY_X, UI_BODY_Y);
    lv_obj_set_size(body, UI_BODY_W, UI_BODY_H);
    touch_card(body);

    lv_obj_t *list = ui_scroll_pile(body, UI_GAP);
    lv_obj_set_pos(list, LIST_X, 0);
    lv_obj_set_size(list, LIST_W, UI_BODY_H);
    lv_obj_set_style_pad_right(list, 10, 0);
    lv_obj_set_style_pad_bottom(list, UI_SP_S, 0);

    lv_obj_t *g = group(list, TR("BOARD", "CARTE"));
    lv_obj_t *model = info_row(g, TR("Model", "Modèle"));
    ui_value_text(model, board_name(), TK.text2);
    ui_one_line(model, ROW_TXT - 120);
    lv_obj_set_style_text_align(model, LV_TEXT_ALIGN_RIGHT, 0);
    s_wifi = info_row(g, "Wi-Fi");
#ifdef ESP_PLATFORM
    s_mem = info_row(g, TR("Free RAM · PSRAM", "RAM libre · PSRAM"));
#endif

    lv_obj_t *sc = group(list, TR("SCREEN", "ÉCRAN"));
    if (ui_board_has(BOARD_CAP_BACKLIGHT_LEVEL)) button_row(sc, TR("Backlight sweep", "Balayage de luminosité"), TR("Run", "Lancer"), backlight_cb);
    else button_row(sc, TR("Backlight blink", "Clignotement de l'écran"), TR("Run", "Lancer"), backlight_cb);

    if (ui_board_has(BOARD_CAP_RTC)) {
        lv_obj_t *c = group(list, TR("CLOCK CHIP (RTC)", "PUCE D'HORLOGE (RTC)"));
        s_rtc = info_row(c, TR("Clock chip", "Puce d'horloge"));
        s_sys = info_row(c, TR("System clock", "Horloge système"));
        s_write = button_row(c, TR("Write the system time", "Écrire l'heure système"), TR("Write", "Écrire"), write_clock_cb);
    }
    if (ui_board_has(BOARD_CAP_SPEAKER)) {
        lv_obj_t *c = group(list, TR("SPEAKER", "HAUT-PARLEUR"));
        if (s_test_vol < 0) s_test_vol = g_ui.set.num[SETN_VOLUME];
        lv_obj_t *r = ui_list_row(c, TR("Volume", "Volume"), NULL, NULL);
        int sw = ROW_TXT - 150;
        s_vol = ui_fill_slider(r, 44);
        lv_obj_set_width(s_vol, sw);
        lv_obj_align(s_vol, LV_ALIGN_RIGHT_MID, 0, 0);
        lv_slider_set_range(s_vol, 0, 100);
        lv_slider_set_value(s_vol, s_test_vol, LV_ANIM_OFF);
        lv_obj_set_style_bg_color(s_vol, UI_HEX(TK.accent), LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(s_vol, UI_HEX(TK.on_accent), LV_PART_KNOB);
        lv_obj_add_event_cb(s_vol, vol_cb, LV_EVENT_VALUE_CHANGED, NULL);
        vol_paint();
        lv_obj_t *b = button_row(c, TR("Test tone", "Tonalité d'essai"), TR("Play", "Écouter"), tone_cb);
        if (!ui_sound_available()) ui_enable(b, false);  // the sounds could not be made
    }
    if (ui_board_has(BOARD_CAP_MIC)) {
        lv_obj_t *c = group(list, TR("MICROPHONE", "MICROPHONE"));
        lv_obj_t *r = ui_list_row(c, TR("Level", "Niveau"), NULL, NULL);
        s_mic_val = ui_row_detail(r);
        lv_obj_set_style_text_font(s_mic_val, FT.body, 0);
        s_mic_bar = ui_bar(r, TK.ok, TK.surface2);
        lv_obj_set_size(s_mic_bar, ROW_TXT - 100 - 110, 12);
        lv_obj_align(s_mic_bar, LV_ALIGN_LEFT_MID, 100, 0);
        s_mic_timer = lv_timer_create(mic_refresh, 100, NULL);
        mic_refresh(NULL);
    }
    if (ui_board_has(BOARD_CAP_BATTERY_LEVEL)) {
        lv_obj_t *c = group(list, TR("BATTERY", "BATTERIE"));
        s_batt = info_row(c, TR("Level", "Niveau"));
    }
    if (ui_board_has(BOARD_CAP_SD)) {
        lv_obj_t *c = group(list, "MICROSD");
        s_sd = info_row(c, TR("Card", "Carte"));
    }
    slow_refresh();
}

static void forget(void)
{
    if (s_mic_timer) lv_timer_delete(s_mic_timer);
    if (s_blink) lv_timer_delete(s_blink);
    s_mic_timer = s_blink = NULL;
    lv_anim_delete(&s_sweep, NULL);
    ui_backlight_preview(-1);
    if (s_root) lv_obj_delete(s_root);
    s_root = s_area = s_dot = s_vline = s_hline = s_xy = NULL;
    s_wifi = s_mem = s_rtc = s_sys = s_write = s_mic_bar = s_mic_val = s_batt = s_sd = s_vol = NULL;
    g_ui.hold_ambient = false;
}

// ---- API --------------------------------------------------------------------------------------
void ui_selftest_open(void)
{
    if (s_root) return;
    s_touches = 0;
    build();
}

void ui_selftest_close(void)
{
    bool was = s_root != NULL;
    forget();
    s_test_vol = -1;
    if (was) ui_nav_show(UI_TAB_SETTINGS, false);
}

bool ui_selftest_is_open(void) { return s_root != NULL; }

void ui_selftest_event(int ev)
{
    if (!s_root) return;
    switch (ev) {
    case UI_EV_TICK:
    case UI_EV_POWER: slow_refresh(); break;
    case UI_EV_DESTROY:
        // A language change rebuilds everything: open again afterwards (ui_selftest_rebuilt).
        s_reopen = true;
        forget();
        break;
    default: break;
    }
}

void ui_selftest_rebuilt(void)
{
    if (!s_reopen) return;
    s_reopen = false;
    build();
}
