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
//
// Cheap on purpose: built when opened and deleted when closed; it changes at
// most once a second (the analog second hand, whose object only covers the
// hand) and otherwise once a minute (the time label). Nothing animates.
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_internal.h"

#define DIAL    368
#define DIAL_CX (48 + DIAL / 2)
#define DIAL_CY 240

enum { C_WEATHER, C_AGENDA, C_MUSIC, C_COUNT };

typedef struct {
    lv_obj_t *box, *icon, *line1, *line2, *art;
} comp_t;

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
    lv_obj_t *alert, *alert_text;
} A;

static void close_cb(lv_event_t *e);

bool ui_ambient_active(void) { return A.root != NULL; }

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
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
    char buf[48];
    if (tm->tm_year < 120) {
        set_text(A.date, TR("Setting the clock...", "Réglage de l'heure..."));
        if (A.date2) set_text(A.date2, "");
        return;
    }
    if (A.analog) {
        // Two lines beside the dial: the weekday, then the date.
        snprintf(buf, sizeof(buf), "%s", ui_weekday(tm->tm_wday));
        if (g_ui.fr && buf[0] >= 'a' && buf[0] <= 'z') buf[0] -= 'a' - 'A';
        set_text(A.date, buf);
        if (g_ui.fr) snprintf(buf, sizeof(buf), "%d %s", tm->tm_mday, ui_month(tm->tm_mon));
        else snprintf(buf, sizeof(buf), "%s %d", ui_month(tm->tm_mon), tm->tm_mday);
        set_text(A.date2, buf);
        return;
    }
    if (g_ui.fr) snprintf(buf, sizeof(buf), "%s %d %s", ui_weekday(tm->tm_wday), tm->tm_mday, ui_month(tm->tm_mon));
    else snprintf(buf, sizeof(buf), "%s, %s %d", ui_weekday(tm->tm_wday), ui_month(tm->tm_mon), tm->tm_mday);
    if (g_ui.fr && buf[0] >= 'a' && buf[0] <= 'z') buf[0] -= 'a' - 'A';
    set_text(A.date, buf);
}

static void clock_refresh(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    bool set = tm.tm_year >= 120;
    int minute = set ? tm.tm_hour * 60 + tm.tm_min : -1;
    if (A.analog) {
        // The second hand moves every second; the others only when the minute turns.
        if (A.sec && set && tm.tm_sec != A.last_sec) hand(A.sec, tm.tm_sec * 6, 164, 30);
        A.last_sec = tm.tm_sec;
        if (minute == A.last_min) return;
        A.last_min = minute;
        if (set) {
            hand(A.hour, (tm.tm_hour % 12) * 30 + tm.tm_min / 2, 104, 18);
            hand(A.min, tm.tm_min * 6, 152, 22);
        }
        ui_show(A.hour, set);
        ui_show(A.min, set);
        date_refresh(&tm);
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
}

// ---- complications: weather, next event, what is playing ------------------------------------
static bool comp_wanted(int i)
{
    switch (i) {
    case C_WEATHER: return g_ui.weather.valid && g_ui.set.on[SET_HOME_WEATHER];
    case C_AGENDA: return ui_tab_available(UI_TAB_AGENDA) && g_ui.n_countdowns > 0;
    case C_MUSIC: return g_ui.media.has_track && g_ui.media.playing;
    default: return false;
    }
}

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

static void comp_refresh(int i)
{
    comp_t *c = &A.c[i];
    char buf[96];
    if (!comp_wanted(i)) return;
    if (i == C_WEATHER) {
        const ui_weather_t *w = &g_ui.weather;
        int kind = ui_wx_kind(w->code);
        // At night the coloured icon stays out: dim red text only.
        if (!A.night && A.wx_drawn != kind * 2 + w->is_day) {
            A.wx_drawn = kind * 2 + w->is_day;
            ui_wx_icon(c->icon, 56, kind, w->is_day, A.pal.bg);
        }
        snprintf(buf, sizeof(buf), "%d°", ui_degrees(w->temp));
        set_text(c->line1, buf);
        set_text(c->line2, ui_wx_text(kind));
    } else if (i == C_AGENDA) {
        const ui_countdown_t *e = &g_ui.countdowns[0];
        for (int k = 1; k < g_ui.n_countdowns; k++) {
            if (g_ui.countdowns[k].days < e->days) e = &g_ui.countdowns[k];
        }
        set_text(c->line1, e->title);
        if (e->days <= 0) snprintf(buf, sizeof(buf), "%s", TR("Today", "Aujourd'hui"));
        else if (e->days == 1) snprintf(buf, sizeof(buf), "%s", TR("Tomorrow", "Demain"));
        else snprintf(buf, sizeof(buf), TR("In %d days", "Dans %d jours"), e->days);
        set_text(c->line2, buf);
        lv_obj_set_style_text_color(c->line2, UI_HEX(e->days <= 0 && !A.night ? 0xF2555A : A.pal.fg2), 0);
    } else {
        set_text(c->line1, g_ui.media.title);
        set_text(c->line2, g_ui.media.artist);
        bool art = !A.night && g_ui.thumb.data;
        if (art) lv_image_set_src(lv_obj_get_child(c->art, 0), &g_ui.thumb);
        ui_show(c->art, art);
        ui_show(c->icon, !art);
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
    int shown[C_COUNT], n = 0, natural[C_COUNT], total = 0;
    for (int i = 0; i < C_COUNT; i++) {
        bool on = comp_wanted(i);
        ui_show(A.c[i].box, on);
        if (!on) continue;
        comp_refresh(i);
        shown[n++] = i;
    }
    const int gap = 56, room = UI_SCREEN_W - 2 * 48;
    for (int k = 0; k < n; k++) {
        const comp_t *c = &A.c[shown[k]];
        bool icon = !(shown[k] == C_WEATHER && A.night);
        int iw = !icon ? 0 : shown[k] == C_MUSIC ? UI_THUMB + 16 : 56 + 14;
        natural[k] = iw + comp_text_w(c) + 4;
        if (natural[k] > 320) natural[k] = 320;
        total += natural[k];
    }
    int avail = room - (n - 1) * gap, x = 0;
    if (!A.analog) x = (UI_SCREEN_W - (total < avail ? total : avail) - (n - 1) * gap) / 2;
    for (int k = 0; k < 2; k++) ui_show(A.div[k], false);
    for (int k = 0; k < n; k++) {
        comp_t *c = &A.c[shown[k]];
        bool icon = !(shown[k] == C_WEATHER && A.night);
        int iw = !icon ? 0 : shown[k] == C_MUSIC ? UI_THUMB + 16 : 56 + 14;
        int w, y, h = shown[k] == C_MUSIC ? UI_THUMB : 64;
        if (A.analog) {
            // A column beside the dial, centred with the date above it.
            int top = (UI_SCREEN_H - (118 + n * 92 - 20)) / 2;
            if (k == 0) {
                lv_obj_set_y(A.date, top);
                lv_obj_set_y(A.date2, top + 42);
            }
            x = 470;
            w = UI_SCREEN_W - x - 32;
            y = top + 118 + k * 92;
        } else {
            w = total <= avail ? natural[k] : natural[k] * avail / total;
            y = 352 + (UI_THUMB - h) / 2;
            if (k > 0) {
                lv_obj_t *d = A.div[k - 1];
                ui_show(d, true);
                lv_obj_set_pos(d, x - gap / 2 - 1, 352 + (UI_THUMB - 48) / 2);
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
        if (!A.analog) x += w + gap;
    }
}

// ---- alert: a Claude session waits for approval ---------------------------------------------
static void alert_refresh(void)
{
    int i = g_ui.online && ui_tab_available(UI_TAB_CLAUDE) ? ui_claude_waiting(false) : -1;
    ui_show(A.alert, i >= 0);
    if (i < 0) return;
    const ui_claude_session_t *s = &g_ui.claude.sessions[i];
    const char *name = s->project[0] ? s->project : "Claude Code";
    char buf[96];
    if (s->detail[0]) snprintf(buf, sizeof(buf), TR("%s needs approval · %s", "%s attend votre accord · %s"), name, s->detail);
    else snprintf(buf, sizeof(buf), TR("%s needs approval", "%s attend votre accord"), name);
    set_text(A.alert_text, buf);
    // A very long project name ends in "..." rather than running off the screen.
    int room = UI_SCREEN_W - 2 * 48 - 18;
    bool fits = lv_text_get_width(buf, strlen(buf), FT.label, 0) <= room;
    lv_label_set_long_mode(A.alert_text, fits ? LV_LABEL_LONG_WRAP : LV_LABEL_LONG_DOT);
    lv_obj_set_width(A.alert_text, fits ? LV_SIZE_CONTENT : room);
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
    A.analog = g_ui.set.on[SET_AMBIENT_ANALOG];
    A.pal = ui_ambient_pal(A.night);
    A.last_min = A.last_sec = -2;
    A.wx_drawn = -1;
    A.date2 = A.sec = NULL;

    A.root = ui_box(lv_layer_top());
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
    if (on) build();
    else destroy();
}

void ui_ambient_event(int ev)
{
    if (!A.root) return;
    switch (ev) {
    case UI_EV_TICK:
        // Night started or ended: build again in the other colours.
        if (ui_night_now() != A.night) {
            destroy();
            build();
            return;
        }
        clock_refresh();
        break;
    case UI_EV_MEDIA:
    case UI_EV_ART:
    case UI_EV_WEATHER:
    case UI_EV_AGENDA:
    case UI_EV_LAYOUT:
    case UI_EV_ONLINE:
        comp_layout();
        alert_refresh();
        break;
    case UI_EV_CLAUDE: alert_refresh(); break;
    case UI_EV_DESTROY: destroy(); break;
    default: break;
    }
}
