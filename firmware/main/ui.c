// The whole UI: a tab rail on the left and eleven pages (Home, System,
// Music, Shortcuts, Lights, Shopping, Transit, Agenda, GitHub, Claude, Settings). 800x480, dark theme, English or French.
//
// Kept cheap to draw on the ESP32-S3: flat fills only (no shadows, gradients,
// opacity layers or scaled/rotated objects). Animations move or resize small
// objects; the one full-page animation (the slide when changing tab) is short
// and can be turned off on the Settings tab.
#include "ui.h"

#include <stdio.h>
#include <string.h>
#include <time.h>

#include "hub_server.h"
#include "lvgl.h"
#include "sdkconfig.h"
#include "settings.h"
#include "shopping.h"

extern const uint8_t inter_med_start[] asm("_binary_Inter_Medium_ttf_start");
extern const uint8_t inter_med_end[] asm("_binary_Inter_Medium_ttf_end");
extern const uint8_t inter_semi_start[] asm("_binary_Inter_SemiBold_ttf_start");
extern const uint8_t inter_semi_end[] asm("_binary_Inter_SemiBold_ttf_end");

static settings_t s_set;
#define ANIM (s_set.on[SET_ANIMATIONS])
#define TEMP_UNIT (s_set.on[SET_FAHRENHEIT] ? "°F" : "°C")

// ---- theme -----------------------------------------------------------------------
#define C_BG       0x0B0E13
#define C_RAIL     0x10141B
#define C_CARD     0x161B23
#define C_EDGE     0x232A35  // 1 px outlines
#define C_TRACK    0x262E3A  // bar tracks, resting buttons
#define C_PRESS    0x35415A  // button while touched
#define C_TEXT     0xECEFF4
#define C_MUTED    0x8791A1
#define C_FAINT    0x566070  // placeholders ("--", "Nothing playing")
#define C_ACCENT   0x5B9CFF
#define C_ACCENT_P 0x8AB8FF  // accent while touched
#define C_VIOLET   0xB07CFF
#define C_OK       0x3DD68C
#define C_WARN     0xF5A524
#define C_HOT      0xF2555A
#define C_CYAN     0x4CD3E0
#define C_SUN      0xFFC83D
#define C_MOON     0xD9DEE8
#define C_CLOUD    0xA9B3C2

#define SCREEN_W 800
#define SCREEN_H 480
#define RAIL_W   84
#define PAGE_W   (SCREEN_W - RAIL_W)
#define PAD      20
#define INNER_W  (PAGE_W - 2 * PAD)
#define GAP      16

// A meter turns amber, then red, as the load climbs.
#define LOAD_WARN 80
#define LOAD_HOT  92

enum { M_CPU, M_RAM, M_GPU, M_COUNT };
static const uint32_t METER_COLOR[M_COUNT] = {C_ACCENT, C_VIOLET, C_OK};
static const char *const METER_NAME[M_COUNT] = {"CPU", "RAM", "GPU"};
static const uint32_t PALETTE[] = {C_ACCENT, C_VIOLET, C_OK, C_WARN, C_HOT, C_CYAN};

static const lv_font_t *f_clock, *f_big, *f_title, *f_text, *f_small, *f_tiny;

static lv_font_t *ttf(const uint8_t *start, const uint8_t *end, int px)
{
    // No kerning: stb_truetype's pair lookups make redraws much slower.
    return lv_tiny_ttf_create_data_ex(start, end - start, px, LV_FONT_KERNING_NONE, 256);
}

// ---- strings -----------------------------------------------------------------------
static bool s_fr;

typedef struct {
    const char *online, *offline, *nothing_playing, *no_shortcuts, *hint;
    const char *tabs[UI_TAB_COUNT];
    const char *greetings[4];  // morning, afternoon, evening, night
    const char *system, *shortcuts, *now_playing, *history, *network, *disk, *gb;
    const char *weather[8];  // indexed by WX_*
    const char *settings, *groups[5], *names[SET_COUNT], *settings_note;
    const char *shop_title, *shop_left, *shop_clear, *shop_empty, *shop_hint;
    const char *transit, *metro, *buses, *lines[UI_TRANSIT_LINES], *normal, *waiting;
    const char *contributions, *streak, *gh_counts[3], *ci[4];  // ci indexed by UI_CI_*
    const char *lights, *light_on, *light_off, *scene, *no_lights;
    const char *days_left, *sites, *today, *tomorrow, *down, *updating;
    const char *cl_limits[2], *resets_in, *cl_unknown, *cl_waiting, *cl_reasons[3], *cl_none, *cl_none_hint;
    const char *cl_needs_you, *day_letter;
    const char *days[7], *months[12];
} strings_t;

static const strings_t EN = {
    "Connected", "Waiting for PC", "Nothing playing", "No shortcuts set up",
    "Start the Bureau app on your computer\nto see its stats, music and shortcuts.",
    {"Home", "System", "Music", "Shortcuts", "Lights", "Shopping", "Transit", "Agenda", "GitHub", "Claude", "Settings"},
    {"Good morning", "Good afternoon", "Good evening", "Good night"},
    "System", "Shortcuts", "NOW PLAYING", "HISTORY", "NETWORK", "DISK", "GB",
    {"Clear", "Partly cloudy", "Cloudy", "Fog", "Drizzle", "Rain", "Snow", "Thunderstorm"},
    "Settings", {"HOME", "TABS", "DISPLAY", "TRANSIT", "CLAUDE CODE"},
    {"Weather", "PC load", "Now playing", "System", "Music", "Shortcuts",
     "Animations", "24-hour clock", "Fahrenheit", "Shopping", "Transit", "Metro", "Buses", "Lights", "GitHub", "Agenda",
     "Sleep with PC", "Off at night", "Usage tab", "Input alerts"},
    "Language and shortcuts are set in the Bureau app on your computer.",
    "Shopping list", "left", "Clear ticked", "Your list is empty", "Add items from your phone at",
    "Transit", "METRO", "NEXT BUSES", {"Green", "Orange", "Yellow", "Blue"}, "Normal service",
    "Waiting for transit data",
    "contributions this year", "day streak", {"Open pull requests", "Review requests", "Assigned issues"},
    {"--", "passing", "failing", "running"},
    "Lights", "On", "Off", "Scene", "Waiting for your lights",
    "DAYS LEFT", "SITES", "Today", "Tomorrow", "down", "Updating",
    {"5-HOUR SESSION", "THIS WEEK"}, "Resets in", "Shows after Claude Code's next reply", "WAITING FOR YOU",
    {"Waiting for your reply", "Permission needed", "Has a question"}, "No session needs you",
    "When Claude Code asks for permission or waits for your reply, it shows up here.",
    "needs you", "d",
    {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"},
    {"January", "February", "March", "April", "May", "June", "July", "August",
     "September", "October", "November", "December"},
};
static const strings_t FR = {
    "Connecté", "En attente du PC", "Rien en lecture", "Aucun raccourci configuré",
    "Lancez l'application Bureau sur votre ordinateur\npour voir ses stats, sa musique et ses raccourcis.",
    {"Accueil", "Système", "Musique", "Raccourcis", "Lumières", "Courses", "Transport", "Agenda", "GitHub", "Claude", "Réglages"},
    {"Bonjour", "Bon après-midi", "Bonsoir", "Bonne nuit"},
    "Système", "Raccourcis", "EN LECTURE", "HISTORIQUE", "RÉSEAU", "DISQUE", "Go",
    {"Dégagé", "Éclaircies", "Nuageux", "Brouillard", "Bruine", "Pluie", "Neige", "Orage"},
    "Réglages", {"ACCUEIL", "ONGLETS", "AFFICHAGE", "TRANSPORT", "CLAUDE CODE"},
    {"Météo", "Charge du PC", "Lecture", "Système", "Musique", "Raccourcis",
     "Animations", "Format 24 h", "Fahrenheit", "Courses", "Transport", "Métro", "Bus", "Lumières", "GitHub", "Agenda",
     "Veille avec le PC", "Éteint la nuit", "Onglet d'usage", "Alertes d'attente"},
    "La langue et les raccourcis se règlent dans l'application Bureau sur votre ordinateur.",
    "Liste de courses", "à acheter", "Retirer les cochés", "La liste est vide", "Ajoutez des articles depuis votre téléphone à",
    "Transport", "MÉTRO", "PROCHAINS BUS", {"Verte", "Orange", "Jaune", "Bleue"}, "Service normal",
    "En attente des données de transport",
    "contributions cette année", "jours de suite", {"Pull requests ouvertes", "Revues demandées", "Issues assignées"},
    {"--", "réussi", "échec", "en cours"},
    "Lumières", "Allumée", "Éteinte", "Scène", "En attente de vos lumières",
    "JOURS RESTANTS", "SITES", "Aujourd'hui", "Demain", "hors ligne", "Mise à jour",
    {"SESSION DE 5 H", "CETTE SEMAINE"}, "Réinitialisé dans", "Après la prochaine réponse de Claude Code",
    "EN ATTENTE DE VOUS", {"Attend votre réponse", "Autorisation requise", "A une question"},
    "Aucune session en attente",
    "Quand Claude Code demande une autorisation ou attend votre réponse, la session s'affiche ici.",
    "a besoin de vous", "j",
    {"dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"},
    {"janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août",
     "septembre", "octobre", "novembre", "décembre"},
};
#define STR (s_fr ? &FR : &EN)

// ---- state -------------------------------------------------------------------------
// A percentage shown as a number plus a bar (Home tile) or an arc (System gauge).
typedef struct {
    lv_obj_t *card, *value, *unit, *ind, *sub;
    bool arc;
    uint32_t color;
    int shown;  // value currently on screen, -1 = "--"
} meter_t;

// Bouncing bars shown while music plays.
#define EQ_MAX_BARS 7
typedef struct {
    lv_obj_t *bars[EQ_MAX_BARS];
    int n, min_h, max_h;
    bool on;
} eq_t;

static lv_obj_t *s_pages[UI_TAB_COUNT];
static lv_obj_t *s_tab_btn[UI_TAB_COUNT], *s_tab_icon[UI_TAB_COUNT], *s_tab_text[UI_TAB_COUNT];
static lv_obj_t *s_tab_ind, *s_rail_dot;
static int s_tab;

// Home
static lv_obj_t *s_home_row, *s_ampm;
static lv_obj_t *s_greeting, *s_clock, *s_date, *s_seconds, *s_status_dot, *s_status_text;
static lv_obj_t *s_strip, *s_strip_title, *s_strip_artist, *s_strip_play;
static lv_obj_t *s_hint, *s_hint_text;
static lv_obj_t *s_wx, *s_wx_icon, *s_wx_temp, *s_wx_text, *s_wx_range;
static ui_weather_t s_weather;
static int s_wx_drawn = -1;  // icon currently drawn: kind * 2 + is_day
static meter_t s_tile[M_COUNT];
static eq_t s_eq_small;

// System
static lv_obj_t *s_sys_title, *s_chart, *s_chart_title, *s_side_card;
static lv_chart_series_t *s_series[M_COUNT];
static lv_obj_t *s_legend[M_COUNT];
static lv_obj_t *s_net_box, *s_net_title, *s_net_down, *s_net_up;
static lv_obj_t *s_disk_box, *s_disk_title, *s_disk_text, *s_disk_bar;
static meter_t s_gauge[M_COUNT];

// Music
static lv_obj_t *s_np_caption, *s_media_title, *s_media_artist, *s_media_play;
static lv_obj_t *s_progress_row, *s_progress, *s_elapsed, *s_total;
static eq_t s_eq_big;

// Shopping
static lv_obj_t *s_shop_title, *s_shop_sub, *s_shop_list, *s_shop_clear, *s_shop_clear_text;
static lv_obj_t *s_shop_empty, *s_shop_empty_title, *s_shop_empty_hint;

// Transit
typedef struct {
    lv_obj_t *disc, *name, *status, *track, *train;
    int anim;  // what is animating now: LINE_ANIM_*
} line_row_t;
enum { LINE_ANIM_NONE, LINE_ANIM_TRAIN, LINE_ANIM_PULSE };
typedef struct {
    lv_obj_t *row, *route, *label, *next, *later;
} dep_row_t;
static lv_obj_t *s_tr_title, *s_tr_metro, *s_tr_metro_title, *s_tr_buses, *s_tr_buses_title, *s_tr_waiting;
static line_row_t s_tr_line[UI_TRANSIT_LINES];
static dep_row_t s_tr_dep[UI_TRANSIT_DEPS];
static ui_transit_t s_transit;
static lv_obj_t *s_tr_road, *s_tr_bus, *s_tr_bus_route;
static bool s_bus_driving;

// GitHub
static lv_obj_t *s_gh_title, *s_gh_user, *s_gh_grid, *s_gh_total, *s_gh_total_text, *s_gh_streak, *s_gh_streak_text;
static lv_obj_t *s_gh_count_name[3], *s_gh_count[3], *s_gh_ci_card, *s_gh_waiting;
static struct {
    lv_obj_t *row, *dot, *repo, *status;
    bool pulsing;
} s_gh_ci[UI_GH_REPOS];
static ui_github_t s_github;
static int s_gh_cols;  // columns of the chart drawn so far (it sweeps in when the tab opens)

// Lights
typedef struct {
    lv_obj_t *card, *halo, *bulb, *name, *state, *slider;
} light_card_t;
static lv_obj_t *s_li_title, *s_li_grid, *s_li_waiting;
static light_card_t s_li_card[UI_MAX_LIGHTS];
static ui_light_t s_lights[UI_MAX_LIGHTS];
static int s_n_lights;

// Agenda
static lv_obj_t *s_ag_title, *s_ag_events_card, *s_ag_events_title, *s_ag_sites_card, *s_ag_sites_title;
static struct {
    lv_obj_t *row, *number, *title, *date;
} s_ag_event[UI_MAX_COUNTDOWNS];
static struct {
    lv_obj_t *row, *dot, *name, *status;
    bool pulsing;
} s_ag_site[UI_MAX_SITES];
static ui_countdown_t s_countdowns[UI_MAX_COUNTDOWNS];
static ui_site_t s_sites[UI_MAX_SITES];
static int s_n_countdowns, s_n_sites;

// Album art, screen sleep, firmware update
// Claude Code tab: two usage rings, and the sessions waiting for you.
static struct {
    meter_t ring;
    lv_obj_t *name, *resets, *when;
} s_cl_limit[2];
static lv_obj_t *s_cl_title, *s_cl_wait_card, *s_cl_wait_title, *s_cl_none, *s_cl_none_title, *s_cl_none_hint;
static struct {
    lv_obj_t *row, *dot, *project, *reason, *since;
    bool pulsing;
} s_cl_row[UI_CLAUDE_WAITING];
static ui_claude_t s_claude = {.session_pct = -1, .week_pct = -1, .session_reset_min = -1, .week_reset_min = -1};
// The alert across the top of every other tab. Tapping it opens the Claude tab;
// it stays down until another session starts waiting.
static lv_obj_t *s_cl_banner, *s_cl_banner_dot, *s_cl_banner_text, *s_cl_banner_more;
static bool s_cl_dismissed;

static lv_obj_t *s_art_img, *s_art_eq;
static lv_image_dsc_t s_art_dsc;
static uint8_t *s_art_px;
static lv_obj_t *s_wake_catcher, *s_update, *s_update_text, *s_update_bar;
static bool s_asleep;
static uint32_t s_offline_since;

// Settings
static lv_obj_t *s_set_title, *s_set_group[5], *s_set_name[SET_COUNT], *s_set_switch[SET_COUNT], *s_set_note;

// Shortcuts
static lv_obj_t *s_sc_title, *s_sc_grid, *s_sc_empty;
static ui_shortcut_t s_shortcuts[UI_MAX_SHORTCUTS];

static uint32_t s_caps;
static bool s_was_online, s_has_track, s_playing;
static int s_pos_s, s_dur_s;

static void shop_rebuild(void);
static void shop_header_refresh(void);
static void transit_refresh(void);
static void transit_anim_refresh(void);
static void github_refresh(void);
static void github_anim_refresh(bool opened);
static void lights_refresh(void);
static void tab_colors(void);
static void sleep_cb(lv_timer_t *t);
static void agenda_refresh(void);
static void agenda_anim_refresh(void);
static void claude_refresh(void);
static void claude_anim_refresh(void);
static void banner_refresh(void);
static lv_obj_t *card_row(lv_obj_t *page, int y, int h);

// ---- small helpers -------------------------------------------------------------------
// A plain container: no background, border, padding or scrolling.
static lv_obj_t *box(lv_obj_t *parent)
{
    lv_obj_t *b = lv_obj_create(parent);
    lv_obj_set_style_bg_opa(b, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(b, 0, 0);
    lv_obj_set_style_pad_all(b, 0, 0);
    lv_obj_set_style_radius(b, 0, 0);
    lv_obj_remove_flag(b, LV_OBJ_FLAG_SCROLLABLE);
    return b;
}

static lv_obj_t *card(lv_obj_t *parent)
{
    lv_obj_t *c = lv_obj_create(parent);
    lv_obj_set_style_bg_color(c, lv_color_hex(C_CARD), 0);
    lv_obj_set_style_border_color(c, lv_color_hex(C_EDGE), 0);
    lv_obj_set_style_border_width(c, 1, 0);
    lv_obj_set_style_radius(c, 20, 0);
    lv_obj_set_style_pad_all(c, 16, 0);
    lv_obj_remove_flag(c, LV_OBJ_FLAG_SCROLLABLE);
    return c;
}

static lv_obj_t *label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, font, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(color), 0);
    lv_label_set_text(l, text);
    return l;
}

// Small grey heading in capitals ("NETWORK").
static lv_obj_t *caption(lv_obj_t *parent, const char *text)
{
    lv_obj_t *l = label(parent, f_small, C_MUTED, text);
    lv_obj_set_style_text_letter_space(l, 1, 0);
    return l;
}

static lv_obj_t *dot(lv_obj_t *parent, int size, uint32_t color)
{
    lv_obj_t *d = lv_obj_create(parent);
    lv_obj_set_size(d, size, size);
    lv_obj_set_style_radius(d, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(d, 0, 0);
    lv_obj_set_style_bg_color(d, lv_color_hex(color), 0);
    lv_obj_remove_flag(d, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    return d;
}

// A row that lays its children out left to right, centred vertically.
static lv_obj_t *hbox(lv_obj_t *parent, int gap)
{
    lv_obj_t *b = box(parent);
    lv_obj_set_flex_flow(b, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(b, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(b, gap, 0);
    return b;
}

// One line that ends in "..." when the text is too long.
static void one_line(lv_obj_t *l, const lv_font_t *font)
{
    lv_obj_set_height(l, lv_font_get_line_height(font));
    lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
}

static void bar_style(lv_obj_t *bar, uint32_t color)
{
    lv_bar_set_range(bar, 0, 100);
    lv_obj_set_style_bg_color(bar, lv_color_hex(C_TRACK), LV_PART_MAIN);
    lv_obj_set_style_bg_opa(bar, LV_OPA_COVER, LV_PART_MAIN);
    lv_obj_set_style_bg_color(bar, lv_color_hex(color), LV_PART_INDICATOR);
    lv_obj_set_style_radius(bar, LV_RADIUS_CIRCLE, LV_PART_MAIN);
    lv_obj_set_style_radius(bar, LV_RADIUS_CIRCLE, LV_PART_INDICATOR);
    lv_obj_set_style_anim_duration(bar, 350, 0);
}

// Touch feedback: the button changes colour the moment it is touched and fades
// back when released. The default theme's shadow and grow-on-press are off
// (both are slow to redraw).
static void button_style(lv_obj_t *b, uint32_t color, uint32_t pressed)
{
    static const lv_style_prop_t props[] = {LV_STYLE_BG_COLOR, 0};
    static lv_style_transition_dsc_t fade_back;
    if (!fade_back.props) {
        lv_style_transition_dsc_init(&fade_back, props, lv_anim_path_ease_out, 350, 0, NULL);
    }
    lv_obj_set_style_bg_color(b, lv_color_hex(color), 0);
    lv_obj_set_style_bg_color(b, lv_color_hex(pressed), LV_STATE_PRESSED);
    lv_obj_set_style_transition(b, &fade_back, 0);
    lv_obj_set_style_shadow_width(b, 0, 0);
    lv_obj_set_style_transform_width(b, 0, LV_STATE_PRESSED);
    lv_obj_set_style_transform_height(b, 0, LV_STATE_PRESSED);
    lv_obj_set_style_color_filter_opa(b, LV_OPA_TRANSP, LV_STATE_PRESSED);
}

static void set_visible(lv_obj_t *obj, bool visible)
{
    if (visible) lv_obj_remove_flag(obj, LV_OBJ_FLAG_HIDDEN);
    else lv_obj_add_flag(obj, LV_OBJ_FLAG_HIDDEN);
}

static lv_color_t tint(uint32_t color, uint32_t base, int pct)
{
    return lv_color_mix(lv_color_hex(color), lv_color_hex(base), (uint8_t)(255 * pct / 100));
}

static void anim_x_cb(void *obj, int32_t v) { lv_obj_set_x(obj, v); }
static void anim_y_cb(void *obj, int32_t v) { lv_obj_set_y(obj, v); }
static void anim_height_cb(void *obj, int32_t v) { lv_obj_set_height(obj, v); }
static void anim_translate_y_cb(void *obj, int32_t v) { lv_obj_set_style_translate_y(obj, v, 0); }
static void anim_bg_opa_cb(void *obj, int32_t v) { lv_obj_set_style_bg_opa(obj, (lv_opa_t)v, 0); }

// ---- meters --------------------------------------------------------------------------
static void meter_show(void *var, int32_t v)
{
    meter_t *m = var;
    m->shown = v;
    lv_label_set_text_fmt(m->value, "%d", (int)v);
    if (m->arc) {
        lv_arc_set_value(m->ind, v);
    } else {
        // The small "%" sits on the number's baseline, right after its last digit.
        lv_obj_align_to(m->unit, m->value, LV_ALIGN_OUT_RIGHT_BOTTOM, 3, -6);
        lv_bar_set_value(m->ind, v, LV_ANIM_OFF);
    }
}

static void meter_set(meter_t *m, float pct)
{
    lv_anim_delete(m, meter_show);
    if (pct < 0) {
        m->shown = -1;
        lv_label_set_text(m->value, "--");
        lv_obj_set_style_text_color(m->value, lv_color_hex(C_FAINT), 0);
        lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);
        if (m->arc) lv_arc_set_value(m->ind, 0);
        else lv_bar_set_value(m->ind, 0, LV_ANIM_OFF);
        if (m->sub) lv_label_set_text(m->sub, "");
        return;
    }
    int target = (int)(pct + 0.5f);
    if (target > 100) target = 100;

    uint32_t color = target >= LOAD_HOT ? C_HOT : target >= LOAD_WARN ? C_WARN : m->color;
    if (m->arc) lv_obj_set_style_arc_color(m->ind, lv_color_hex(color), LV_PART_INDICATOR);
    else lv_obj_set_style_bg_color(m->ind, lv_color_hex(color), LV_PART_INDICATOR);
    lv_obj_set_style_text_color(m->value, lv_color_hex(C_TEXT), 0);
    lv_obj_remove_flag(m->unit, LV_OBJ_FLAG_HIDDEN);

    // Count from the number on screen to the new one.
    int from = m->shown < 0 ? 0 : m->shown;
    if (from == target) {
        meter_show(m, target);
        return;
    }
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, m);
    lv_anim_set_exec_cb(&a, meter_show);
    lv_anim_set_values(&a, from, target);
    lv_anim_set_duration(&a, 450);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);
}

static void meter_heading(lv_obj_t *parent, const char *name, uint32_t color)
{
    lv_obj_t *d = dot(parent, 8, color);
    lv_obj_align(d, LV_ALIGN_TOP_LEFT, 0, 7);
    lv_obj_t *t = label(parent, f_small, C_MUTED, name);
    lv_obj_align(t, LV_ALIGN_TOP_LEFT, 16, 0);
}

// Home tile: name, number, bar.
static void tile_make(meter_t *m, lv_obj_t *row, int which)
{
    m->arc = false;
    m->color = METER_COLOR[which];
    m->shown = -1;
    m->card = card(row);
    lv_obj_set_height(m->card, LV_PCT(100));
    lv_obj_set_flex_grow(m->card, 1);
    meter_heading(m->card, METER_NAME[which], m->color);

    m->value = label(m->card, f_big, C_FAINT, "--");
    lv_obj_align(m->value, LV_ALIGN_TOP_LEFT, 0, 22);
    m->unit = label(m->card, f_text, C_MUTED, "%");
    lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);

    m->ind = lv_bar_create(m->card);
    lv_obj_set_size(m->ind, LV_PCT(100), 8);
    lv_obj_align(m->ind, LV_ALIGN_BOTTOM_MID, 0, 0);
    bar_style(m->ind, m->color);
}

// System gauge: name, three-quarter ring with the number inside, a detail line.
static void gauge_make(meter_t *m, lv_obj_t *row, int which)
{
    m->arc = true;
    m->color = METER_COLOR[which];
    m->shown = -1;
    m->card = card(row);
    lv_obj_set_height(m->card, LV_PCT(100));
    lv_obj_set_flex_grow(m->card, 1);
    meter_heading(m->card, METER_NAME[which], m->color);

    m->ind = lv_arc_create(m->card);
    lv_obj_set_size(m->ind, 122, 122);
    lv_obj_align(m->ind, LV_ALIGN_TOP_MID, 0, 22);
    lv_arc_set_rotation(m->ind, 135);
    lv_arc_set_bg_angles(m->ind, 0, 270);
    lv_arc_set_range(m->ind, 0, 100);
    lv_arc_set_value(m->ind, 0);
    lv_obj_remove_style(m->ind, NULL, LV_PART_KNOB);
    lv_obj_remove_flag(m->ind, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_arc_width(m->ind, 11, LV_PART_MAIN);
    lv_obj_set_style_arc_width(m->ind, 11, LV_PART_INDICATOR);
    lv_obj_set_style_arc_color(m->ind, lv_color_hex(C_TRACK), LV_PART_MAIN);
    lv_obj_set_style_arc_color(m->ind, lv_color_hex(m->color), LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(m->ind, true, LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(m->ind, true, LV_PART_INDICATOR);

    m->value = label(m->ind, f_big, C_FAINT, "--");
    lv_obj_align(m->value, LV_ALIGN_CENTER, 0, -6);
    m->unit = label(m->ind, f_small, C_MUTED, "%");
    lv_obj_align(m->unit, LV_ALIGN_CENTER, 0, 26);
    lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);

    m->sub = label(m->card, f_small, C_MUTED, "");
    lv_obj_align(m->sub, LV_ALIGN_BOTTOM_MID, 0, 2);
}

// ---- weather -------------------------------------------------------------------------
enum { WX_CLEAR, WX_PARTLY, WX_CLOUDY, WX_FOG, WX_DRIZZLE, WX_RAIN, WX_SNOW, WX_STORM };

// WMO weather code -> one of our eight kinds.
static int wx_kind(int code)
{
    if (code <= 1) return WX_CLEAR;
    if (code == 2) return WX_PARTLY;
    if (code == 3) return WX_CLOUDY;
    if (code <= 48) return WX_FOG;
    if (code <= 57) return WX_DRIZZLE;
    if (code <= 67) return WX_RAIN;
    if (code <= 77) return WX_SNOW;
    if (code <= 82) return WX_RAIN;   // rain showers
    if (code <= 86) return WX_SNOW;   // snow showers
    return WX_STORM;
}

// A filled circle or pill: the building block of the weather icons.
static lv_obj_t *shape(lv_obj_t *parent, int x, int y, int w, int h, uint32_t color)
{
    lv_obj_t *o = lv_obj_create(parent);
    lv_obj_set_size(o, w, h);
    lv_obj_set_pos(o, x, y);
    lv_obj_set_style_radius(o, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(o, 0, 0);
    lv_obj_set_style_bg_color(o, lv_color_hex(color), 0);
    lv_obj_remove_flag(o, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    return o;
}

static void wx_cloud(lv_obj_t *box, int dy)
{
    shape(box, 8, 36 + dy, 56, 22, C_CLOUD);
    shape(box, 14, 24 + dy, 28, 28, C_CLOUD);
    shape(box, 28, 14 + dy, 34, 34, C_CLOUD);
}

// Draws the icon into a 72 x 72 box out of circles and pills (the fonts have
// no weather symbols). A moon is a light disc with a background-coloured disc
// over it.
static void wx_icon(lv_obj_t *box, int kind, bool day)
{
    lv_obj_clean(box);
    if (kind == WX_CLEAR && day) {
        lv_obj_t *halo = shape(box, 8, 8, 56, 56, C_BG);
        lv_obj_set_style_bg_opa(halo, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(halo, 3, 0);
        lv_obj_set_style_border_color(halo, tint(C_SUN, C_BG, 35), 0);
        shape(box, 18, 18, 36, 36, C_SUN);
        return;
    }
    if (kind == WX_CLEAR) {
        shape(box, 14, 14, 44, 44, C_MOON);
        shape(box, 30, 8, 36, 36, C_BG);
        return;
    }
    if (kind == WX_PARTLY) {
        if (day) {
            shape(box, 34, 4, 32, 32, C_SUN);
        } else {
            shape(box, 36, 4, 28, 28, C_MOON);
            shape(box, 46, 0, 24, 24, C_BG);
        }
        wx_cloud(box, 6);
        return;
    }
    if (kind == WX_CLOUDY) {
        wx_cloud(box, 0);
        return;
    }
    wx_cloud(box, -8);  // room underneath for what is falling
    switch (kind) {
    case WX_FOG:
        shape(box, 12, 55, 48, 4, C_MUTED);
        shape(box, 20, 64, 32, 4, C_MUTED);
        break;
    case WX_DRIZZLE:
        shape(box, 25, 56, 4, 8, C_ACCENT);
        shape(box, 43, 56, 4, 8, C_ACCENT);
        break;
    case WX_RAIN:
        shape(box, 20, 55, 4, 13, C_ACCENT);
        shape(box, 34, 55, 4, 13, C_ACCENT);
        shape(box, 48, 55, 4, 13, C_ACCENT);
        break;
    case WX_SNOW:
        shape(box, 19, 55, 7, 7, C_TEXT);
        shape(box, 33, 61, 7, 7, C_TEXT);
        shape(box, 47, 55, 7, 7, C_TEXT);
        break;
    default: {  // storm
        lv_obj_t *bolt = lv_label_create(box);
        lv_obj_set_style_text_font(bolt, &lv_font_montserrat_24, 0);
        lv_obj_set_style_text_color(bolt, lv_color_hex(C_SUN), 0);
        lv_label_set_text(bolt, LV_SYMBOL_CHARGE);
        lv_obj_set_pos(bolt, 28, 44);
        break;
    }
    }
}

// A temperature in whole degrees, in the unit chosen in Settings.
static int degrees(float c)
{
    float t = s_set.on[SET_FAHRENHEIT] ? c * 9 / 5 + 32 : c;
    return (int)(t + (t < 0 ? -0.5f : 0.5f));
}

static void weather_refresh(void)
{
    bool show = s_weather.valid && s_set.on[SET_HOME_WEATHER];
    set_visible(s_wx, show);
    if (!show) return;
    int kind = wx_kind(s_weather.code);
    if (s_wx_drawn != kind * 2 + s_weather.is_day) {
        s_wx_drawn = kind * 2 + s_weather.is_day;
        wx_icon(s_wx_icon, kind, s_weather.is_day);
    }
    lv_label_set_text_fmt(s_wx_temp, "%d°", degrees(s_weather.temp));
    lv_label_set_text(s_wx_text, STR->weather[kind]);
    lv_label_set_text_fmt(s_wx_range, "%d° / %d°", degrees(s_weather.high), degrees(s_weather.low));
}

// ---- equaliser -----------------------------------------------------------------------
static void eq_make(eq_t *eq, lv_obj_t *parent, int n, int bar_w, int gap, int min_h, int max_h)
{
    eq->n = n;
    eq->min_h = min_h;
    eq->max_h = max_h;
    eq->on = false;
    lv_obj_set_size(parent, n * bar_w + (n - 1) * gap, max_h);
    for (int i = 0; i < n; i++) {
        lv_obj_t *b = lv_obj_create(parent);
        lv_obj_set_size(b, bar_w, min_h);
        lv_obj_align(b, LV_ALIGN_BOTTOM_LEFT, i * (bar_w + gap), 0);
        lv_obj_set_style_radius(b, bar_w / 2, 0);
        lv_obj_set_style_border_width(b, 0, 0);
        // Blue on the left blending to violet on the right.
        lv_obj_set_style_bg_color(b, tint(C_VIOLET, C_ACCENT, n > 1 ? 100 * i / (n - 1) : 0), 0);
        lv_obj_remove_flag(b, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        eq->bars[i] = b;
    }
}

// Each bar bounces at its own speed and height, so together they look alive.
static void eq_set(eq_t *eq, bool on)
{
    if (!ANIM) on = false;
    if (on == eq->on) return;
    eq->on = on;
    static const uint8_t speed[EQ_MAX_BARS] = {31, 23, 37, 27, 41, 25, 33};  // x10 ms
    static const uint8_t reach[EQ_MAX_BARS] = {70, 100, 55, 90, 75, 100, 60};  // % of max
    for (int i = 0; i < eq->n; i++) {
        lv_obj_t *b = eq->bars[i];
        lv_anim_delete(b, anim_height_cb);
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, b);
        lv_anim_set_exec_cb(&a, anim_height_cb);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        if (on) {
            int top = eq->min_h + (eq->max_h - eq->min_h) * reach[i] / 100;
            lv_anim_set_values(&a, eq->min_h, top);
            lv_anim_set_duration(&a, speed[i] * 10);
            lv_anim_set_playback_duration(&a, speed[i] * 10);
            lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        } else {
            lv_anim_set_values(&a, lv_obj_get_height(b), eq->min_h);
            lv_anim_set_duration(&a, 250);
        }
        lv_anim_start(&a);
    }
}

// Only the equaliser on the visible page runs.
static void eq_refresh(void)
{
    eq_set(&s_eq_small, s_playing && s_tab == UI_TAB_HOME);
    eq_set(&s_eq_big, s_playing && s_tab == UI_TAB_MUSIC && lv_obj_has_flag(s_art_img, LV_OBJ_FLAG_HIDDEN));
}

// ---- tabs ----------------------------------------------------------------------------
static bool tab_available(int tab)
{
    switch (tab) {
    case UI_TAB_SYSTEM:
        return s_set.on[SET_TAB_SYSTEM] &&
               (s_caps & (CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK | CAP_STATS_NET));
    case UI_TAB_MUSIC:
        return s_set.on[SET_TAB_MUSIC] && (s_caps & CAP_MEDIA);
    case UI_TAB_SHORTCUTS:
        return s_set.on[SET_TAB_SHORTCUTS] && (s_caps & CAP_SHORTCUTS);
    case UI_TAB_SHOPPING:
        return s_set.on[SET_TAB_SHOPPING];  // lives on the board: no computer needed
    case UI_TAB_LIGHTS:
        return s_set.on[SET_TAB_LIGHTS] && (s_caps & CAP_LIGHTS);
    case UI_TAB_GITHUB:
        return s_set.on[SET_TAB_GITHUB] && (s_caps & CAP_GITHUB);
    case UI_TAB_CLAUDE:
        return s_set.on[SET_TAB_CLAUDE] && (s_caps & CAP_CLAUDE);
    case UI_TAB_AGENDA:
        return s_set.on[SET_TAB_AGENDA] && (s_caps & (CAP_COUNTDOWNS | CAP_UPTIME));
    case UI_TAB_TRANSIT:
        return s_set.on[SET_TAB_TRANSIT] && (s_caps & CAP_TRANSIT) &&
               (s_set.on[SET_TRANSIT_METRO] || s_set.on[SET_TRANSIT_BUSES]);
    default:
        return true;
    }
}

// The open tab is blue. The Agenda tab turns red while a watched site is down,
// and the Claude tab amber while a session waits for you, so both can be seen
// from any tab.
static void tab_colors(void)
{
    bool site_down = false;
    for (int i = 0; i < s_n_sites; i++) site_down |= !s_sites[i].up;
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        uint32_t c = i == UI_TAB_AGENDA && site_down              ? C_HOT
                     : i == UI_TAB_CLAUDE && s_claude.n_waiting > 0 ? C_WARN
                     : i == s_tab                                   ? C_ACCENT
                                                                    : C_MUTED;
        lv_obj_set_style_text_color(s_tab_icon[i], lv_color_hex(c), 0);
        lv_obj_set_style_text_color(s_tab_text[i], lv_color_hex(c), 0);
    }
}

static void tab_select(int tab, bool animate)
{
    if (tab < 0 || tab >= UI_TAB_COUNT || !tab_available(tab)) tab = UI_TAB_HOME;
    int old = s_tab;
    s_tab = tab;

    for (int i = 0; i < UI_TAB_COUNT; i++) set_visible(s_pages[i], i == tab);
    tab_colors();
    eq_refresh();
    agenda_anim_refresh();
    transit_anim_refresh();
    github_anim_refresh(old != tab);
    if (tab == UI_TAB_CLAUDE) s_cl_dismissed = true;  // seen: the banner can go
    claude_anim_refresh();
    banner_refresh();

    // The highlight slides to the new tab and overshoots a little.
    lv_obj_update_layout(lv_obj_get_parent(s_tab_ind));
    lv_area_t where;
    lv_obj_get_coords(s_tab_btn[tab], &where);  // screen coordinates; the rail starts at y = 0
    int32_t to = where.y1 + 1;
    lv_anim_delete(s_tab_ind, anim_y_cb);
    if (!animate || old == tab) {
        lv_obj_set_y(s_tab_ind, to);
    } else {
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_tab_ind);
        lv_anim_set_exec_cb(&a, anim_y_cb);
        lv_anim_set_values(&a, lv_obj_get_y(s_tab_ind), to);
        lv_anim_set_duration(&a, 320);
        lv_anim_set_path_cb(&a, lv_anim_path_overshoot);
        lv_anim_start(&a);
    }

    // The new page slides in from the side it sits on in the rail.
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        lv_anim_delete(s_pages[i], anim_translate_y_cb);
        lv_obj_set_style_translate_y(s_pages[i], 0, 0);
    }
    if (ANIM && animate && old != tab) {
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_pages[tab]);
        lv_anim_set_exec_cb(&a, anim_translate_y_cb);
        lv_anim_set_values(&a, tab > old ? 36 : -36, 0);
        lv_anim_set_duration(&a, 260);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);
    }
}

static void tab_step(int dir)
{
    for (int t = s_tab + dir; t >= 0 && t < UI_TAB_COUNT; t += dir) {
        if (tab_available(t)) {
            tab_select(t, true);
            return;
        }
    }
}

static void tab_cb(lv_event_t *e)
{
    tab_select((int)(intptr_t)lv_event_get_user_data(e), true);
}

// Swipe up or down anywhere to move to the next or previous tab.
static void gesture_cb(lv_event_t *e)
{
    lv_dir_t dir = lv_indev_get_gesture_dir(lv_indev_active());
    if (dir == LV_DIR_TOP) tab_step(1);
    else if (dir == LV_DIR_BOTTOM) tab_step(-1);
}

// ---- touch handlers (run in the LVGL task) -----------------------------------------
static void media_cb(lv_event_t *e)
{
    hub_server_send_action("media", (const char *)lv_event_get_user_data(e));
}

static void shortcut_cb(lv_event_t *e)
{
    hub_server_send_action("shortcut", (const char *)lv_event_get_user_data(e));
}

static lv_obj_t *icon_button(lv_obj_t *parent, const char *symbol, const char *id, int size,
                             bool primary, const lv_font_t *font)
{
    lv_obj_t *b = lv_button_create(parent);
    lv_obj_set_size(b, size, size);
    lv_obj_set_style_radius(b, LV_RADIUS_CIRCLE, 0);
    button_style(b, primary ? C_ACCENT : C_TRACK, primary ? C_ACCENT_P : C_PRESS);
    lv_obj_add_event_cb(b, media_cb, LV_EVENT_CLICKED, (void *)id);
    lv_obj_t *l = lv_label_create(b);
    lv_obj_set_style_text_font(l, font, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(primary ? C_BG : C_TEXT), 0);
    lv_label_set_text(l, symbol);
    lv_obj_center(l);
    return l;
}

// Previous / play / next. Returns the play button's icon label.
static lv_obj_t *media_controls(lv_obj_t *row, int side, int middle, const lv_font_t *font)
{
    icon_button(row, LV_SYMBOL_PREV, "prev", side, false, font);
    lv_obj_t *play = icon_button(row, LV_SYMBOL_PLAY, "play_pause", middle, true, font);
    icon_button(row, LV_SYMBOL_NEXT, "next", side, false, font);
    return play;
}

// ---- now playing ---------------------------------------------------------------------
static void progress_refresh(void)
{
    if (s_dur_s <= 0) {
        lv_obj_add_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);
        return;
    }
    if (s_pos_s > s_dur_s) s_pos_s = s_dur_s;
    if (s_pos_s < 0) s_pos_s = 0;
    lv_obj_remove_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);
    lv_label_set_text_fmt(s_elapsed, "%d:%02d", s_pos_s / 60, s_pos_s % 60);
    lv_label_set_text_fmt(s_total, "%d:%02d", s_dur_s / 60, s_dur_s % 60);
    lv_bar_set_value(s_progress, (int)(100LL * s_pos_s / s_dur_s), LV_ANIM_OFF);
}

// ---- shopping list -------------------------------------------------------------------
static void shop_header_refresh(void)
{
    int total = shopping_count(), left = 0;
    for (int i = 0; i < total; i++) left += !shopping_item(i)->done;
    // "3 left · bureau.local": how much is still to buy, and where to add more.
    if (total) lv_label_set_text_fmt(s_shop_sub, "%d %s  ·  " CONFIG_BUREAU_HOSTNAME ".local", left, STR->shop_left);
    else lv_label_set_text(s_shop_sub, "");
    lv_obj_align_to(s_shop_sub, s_shop_title, LV_ALIGN_OUT_RIGHT_BOTTOM, 14, -3);
    set_visible(s_shop_clear, left < total);
    set_visible(s_shop_empty, total == 0);
    set_visible(s_shop_list, total > 0);
}

// A row is: a circle (with a check mark inside), then the item's text.
static void shop_row_style(lv_obj_t *row, bool done)
{
    lv_obj_t *circle = lv_obj_get_child(row, 0), *text = lv_obj_get_child(row, 1);
    lv_obj_set_style_bg_opa(circle, done ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_color(circle, lv_color_hex(done ? C_OK : C_FAINT), 0);
    set_visible(lv_obj_get_child(circle, 0), done);
    lv_obj_set_style_text_color(text, lv_color_hex(done ? C_FAINT : C_TEXT), 0);
    lv_obj_set_style_text_decor(text, done ? LV_TEXT_DECOR_STRIKETHROUGH : LV_TEXT_DECOR_NONE, 0);
}

// Tapping a row ticks or unticks it. Only that row is redrawn.
static void shop_row_cb(lv_event_t *e)
{
    uint16_t id = (uint16_t)(uintptr_t)lv_event_get_user_data(e);
    if (!shopping_toggle(id)) return;
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        if (it->id == id) shop_row_style(lv_event_get_current_target(e), it->done);
    }
    shop_header_refresh();
}

// Rebuilds every row. Used when items were added or removed.
static void shop_rebuild(void)
{
    lv_obj_clean(s_shop_list);
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        lv_obj_t *row = lv_obj_create(s_shop_list);
        lv_obj_set_size(row, (INNER_W - 12) / 2, 54);  // two columns
        lv_obj_set_style_bg_color(row, lv_color_hex(C_CARD), 0);
        lv_obj_set_style_bg_color(row, lv_color_hex(C_PRESS), LV_STATE_PRESSED);
        lv_obj_set_style_border_color(row, lv_color_hex(C_EDGE), 0);
        lv_obj_set_style_border_width(row, 1, 0);
        lv_obj_set_style_radius(row, 16, 0);
        lv_obj_set_style_pad_hor(row, 14, 0);
        lv_obj_set_style_pad_ver(row, 0, 0);
        lv_obj_remove_flag(row, LV_OBJ_FLAG_SCROLLABLE);
        lv_obj_add_event_cb(row, shop_row_cb, LV_EVENT_CLICKED, (void *)(uintptr_t)it->id);

        lv_obj_t *circle = lv_obj_create(row);
        lv_obj_set_size(circle, 28, 28);
        lv_obj_align(circle, LV_ALIGN_LEFT_MID, 0, 0);
        lv_obj_set_style_radius(circle, LV_RADIUS_CIRCLE, 0);
        lv_obj_set_style_border_width(circle, 2, 0);
        lv_obj_set_style_bg_color(circle, lv_color_hex(C_OK), 0);
        lv_obj_set_style_pad_all(circle, 0, 0);
        lv_obj_remove_flag(circle, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        lv_obj_t *check = lv_label_create(circle);
        lv_obj_set_style_text_font(check, &lv_font_montserrat_14, 0);
        lv_obj_set_style_text_color(check, lv_color_hex(C_BG), 0);
        lv_label_set_text(check, LV_SYMBOL_OK);
        lv_obj_center(check);

        lv_obj_t *text = label(row, f_text, C_TEXT, it->text);
        lv_obj_set_width(text, (INNER_W - 12) / 2 - 30 - 42);
        one_line(text, f_text);
        lv_obj_align(text, LV_ALIGN_LEFT_MID, 42, 0);

        shop_row_style(row, it->done);
    }
    shop_header_refresh();
}

static void shop_clear_cb(lv_event_t *e)
{
    if (shopping_clear_done()) shop_rebuild();
}

static void shopping_make(lv_obj_t *p)
{
    s_shop_title = label(p, f_title, C_TEXT, EN.shop_title);
    lv_obj_set_pos(s_shop_title, PAD + 2, 16);
    s_shop_sub = label(p, f_small, C_MUTED, "");

    s_shop_clear = lv_button_create(p);
    lv_obj_set_size(s_shop_clear, LV_SIZE_CONTENT, 38);
    lv_obj_align(s_shop_clear, LV_ALIGN_TOP_RIGHT, -PAD, 12);
    lv_obj_set_style_radius(s_shop_clear, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_pad_hor(s_shop_clear, 16, 0);
    button_style(s_shop_clear, C_TRACK, C_PRESS);
    lv_obj_add_event_cb(s_shop_clear, shop_clear_cb, LV_EVENT_CLICKED, NULL);
    s_shop_clear_text = label(s_shop_clear, f_small, C_TEXT, EN.shop_clear);
    lv_obj_center(s_shop_clear_text);

    // Two columns of rows; scrolls when there are more than fit.
    s_shop_list = box(p);
    lv_obj_set_size(s_shop_list, INNER_W, 406);
    lv_obj_set_pos(s_shop_list, PAD, 62);
    lv_obj_add_flag(s_shop_list, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_set_scroll_dir(s_shop_list, LV_DIR_VER);
    // Dragging here scrolls the list; it must not also change tab.
    lv_obj_remove_flag(s_shop_list, LV_OBJ_FLAG_GESTURE_BUBBLE);
    lv_obj_set_flex_flow(s_shop_list, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_style_pad_column(s_shop_list, 12, 0);
    lv_obj_set_style_pad_row(s_shop_list, 10, 0);
    lv_obj_set_style_pad_bottom(s_shop_list, 12, 0);

    // Empty list: say how to add things.
    s_shop_empty = box(p);
    lv_obj_set_size(s_shop_empty, INNER_W, 200);
    lv_obj_align(s_shop_empty, LV_ALIGN_CENTER, 0, 10);
    lv_obj_set_flex_flow(s_shop_empty, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_shop_empty, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(s_shop_empty, 10, 0);
    s_shop_empty_title = label(s_shop_empty, f_title, C_MUTED, EN.shop_empty);
    s_shop_empty_hint = label(s_shop_empty, f_text, C_FAINT, EN.shop_hint);
    label(s_shop_empty, f_title, C_ACCENT, "http://" CONFIG_BUREAU_HOSTNAME ".local");

    shop_rebuild();
}

// ---- transit -------------------------------------------------------------------------
// The four metro lines, in the order they are listed, with their map colours.
static const char *const LINE_ID[UI_TRANSIT_LINES] = {"1", "2", "4", "5"};
static const uint32_t LINE_COLOR[UI_TRANSIT_LINES] = {0x2DBE60, 0xF08A24, 0xFFD91A, 0x2E9BE6};

#define ROAD_W   470
#define BUS_W    70
#define BUS_STOP (ROAD_W - 40 - BUS_W)  // where the bus waits: just before the sign

static void bus_arrive(lv_anim_t *done);

// The bus pulls away from the stop and drives off to the right...
static void bus_leave(lv_anim_t *done)
{
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_tr_bus);
    lv_anim_set_exec_cb(&a, anim_x_cb);
    lv_anim_set_values(&a, BUS_STOP, ROAD_W + 10);
    lv_anim_set_delay(&a, 1800);  // time spent at the stop
    lv_anim_set_duration(&a, 1700);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in);
    lv_anim_set_completed_cb(&a, bus_arrive);
    lv_anim_start(&a);
}

// ...then the next one comes in from the left and slows down to the stop.
static void bus_arrive(lv_anim_t *done)
{
    lv_obj_set_x(s_tr_bus, -BUS_W - 10);
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_tr_bus);
    lv_anim_set_exec_cb(&a, anim_x_cb);
    lv_anim_set_values(&a, -BUS_W - 10, BUS_STOP);
    lv_anim_set_delay(&a, done ? 900 : 0);
    lv_anim_set_duration(&a, 2600);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_set_completed_cb(&a, bus_leave);
    lv_anim_start(&a);
}

// Starts or stops the tab's animations so they match what is on screen: the
// bus drives while the tab is open; a line running normally has a little
// train gliding along its track; a disrupted line's disc pulses.
static void transit_anim_refresh(void)
{
    bool active = ANIM && s_tab == UI_TAB_TRANSIT;

    bool drive = active && !lv_obj_has_flag(s_tr_road, LV_OBJ_FLAG_HIDDEN);
    if (drive != s_bus_driving) {
        s_bus_driving = drive;
        lv_anim_delete(s_tr_bus, anim_x_cb);
        if (drive) bus_arrive(NULL);
        else lv_obj_set_x(s_tr_bus, BUS_STOP);  // parked at the stop
    }

    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        line_row_t *r = &s_tr_line[i];
        int status = UI_LINE_UNKNOWN;
        for (int k = 0; k < s_transit.n_lines; k++) {
            if (strcmp(s_transit.lines[k].id, LINE_ID[i]) == 0) status = s_transit.lines[k].status;
        }
        int32_t travel = lv_obj_get_width(r->track) - lv_obj_get_width(r->train);
        int want = !active                    ? LINE_ANIM_NONE
                   : status == UI_LINE_NORMAL ? LINE_ANIM_TRAIN
                   : status == UI_LINE_ALERT  ? LINE_ANIM_PULSE
                                              : LINE_ANIM_NONE;
        set_visible(r->track, status != UI_LINE_UNKNOWN);
        lv_obj_set_style_bg_color(r->train, lv_color_hex(status == UI_LINE_ALERT ? C_WARN : LINE_COLOR[i]), 0);
        if (want == r->anim) continue;
        r->anim = want;
        lv_anim_delete(r->train, anim_x_cb);
        lv_anim_delete(r->disc, anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(r->disc, LV_OPA_COVER, 0);
        lv_obj_set_x(r->train, travel / 2);  // stopped mid-track
        if (want == LINE_ANIM_NONE) continue;
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        if (want == LINE_ANIM_TRAIN) {
            lv_anim_set_var(&a, r->train);
            lv_anim_set_exec_cb(&a, anim_x_cb);
            lv_anim_set_values(&a, 0, travel);
            lv_anim_set_duration(&a, 2400 + i * 450);  // each line at its own pace
            lv_anim_set_playback_duration(&a, 2400 + i * 450);
            lv_anim_set_repeat_delay(&a, 500);
            lv_anim_set_playback_delay(&a, 500);
        } else {
            lv_anim_set_var(&a, r->disc);
            lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
            lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_30);
            lv_anim_set_duration(&a, 800);
            lv_anim_set_playback_duration(&a, 800);
        }
        lv_anim_start(&a);
    }
}

// A side view of a bus, built from rectangles and circles (72 x 38), facing right.
static void bus_make(lv_obj_t *road)
{
    s_tr_bus = box(road);
    lv_obj_set_size(s_tr_bus, BUS_W, 38);
    lv_obj_set_pos(s_tr_bus, BUS_STOP, 6);
    lv_obj_t *body = shape(s_tr_bus, 0, 0, BUS_W, 31, C_ACCENT);
    lv_obj_set_style_radius(body, 8, 0);
    lv_obj_set_style_pad_all(body, 0, 0);
    for (int i = 0; i < 4; i++) {
        lv_obj_set_style_radius(shape(body, 6 + i * 12, 5, 9, 9, 0xDDEBFF), 2, 0);  // windows
    }
    lv_obj_set_style_radius(shape(body, 56, 5, 9, 13, 0xDDEBFF), 3, 0);  // windscreen
    shape(body, 65, 22, 4, 4, C_SUN);                                     // headlight
    s_tr_bus_route = label(body, f_tiny, C_BG, "");                       // route number on the side
    lv_obj_align(s_tr_bus_route, LV_ALIGN_BOTTOM_LEFT, 8, -1);
    for (int i = 0; i < 2; i++) {
        lv_obj_t *wheel = shape(s_tr_bus, i ? 49 : 9, 25, 13, 13, C_BG);
        lv_obj_set_style_border_width(wheel, 3, 0);
        lv_obj_set_style_border_color(wheel, lv_color_hex(C_MUTED), 0);
    }
}

static void transit_refresh(void)
{
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        const ui_transit_line_t *line = NULL;
        for (int k = 0; k < s_transit.n_lines; k++) {
            if (strcmp(s_transit.lines[k].id, LINE_ID[i]) == 0) line = &s_transit.lines[k];
        }
        lv_label_set_text(s_tr_line[i].name, STR->lines[i]);
        int status = line ? line->status : UI_LINE_UNKNOWN;
        lv_label_set_text(s_tr_line[i].status, status == UI_LINE_ALERT    ? line->text
                                               : status == UI_LINE_NORMAL ? STR->normal
                                                                          : "--");
        lv_obj_set_style_text_color(s_tr_line[i].status,
                                    lv_color_hex(status == UI_LINE_ALERT    ? C_WARN
                                                 : status == UI_LINE_NORMAL ? C_OK
                                                                            : C_FAINT), 0);
    }
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_tr_dep[i];
        set_visible(r->row, i < s_transit.n_deps);
        if (i >= s_transit.n_deps) continue;
        const ui_transit_dep_t *d = &s_transit.deps[i];
        lv_label_set_text(r->route, d->route);
        lv_label_set_text(r->label, d->label);
        // Soonest time large; the next one or two small underneath.
        if (d->n_minutes == 0) lv_label_set_text(r->next, "--");
        else if (d->minutes[0] < 1) lv_label_set_text(r->next, "<1 min");
        else lv_label_set_text_fmt(r->next, "%d min", d->minutes[0]);
        lv_obj_set_style_text_color(r->next, lv_color_hex(d->n_minutes ? C_TEXT : C_FAINT), 0);
        if (d->n_minutes >= 3) lv_label_set_text_fmt(r->later, "%d · %d", d->minutes[1], d->minutes[2]);
        else if (d->n_minutes == 2) lv_label_set_text_fmt(r->later, "%d", d->minutes[1]);
        else lv_label_set_text(r->later, "");
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, d->n_minutes >= 2 ? -11 : 0);
    }
    // A bus about to arrive stands out in green.
    for (int i = 0; i < s_transit.n_deps; i++) {
        const ui_transit_dep_t *d = &s_transit.deps[i];
        if (d->n_minutes && d->minutes[0] <= 1) {
            lv_obj_set_style_text_color(s_tr_dep[i].next, lv_color_hex(C_OK), 0);
        }
    }

    // The bus in the header carries the number of the next one to arrive.
    const ui_transit_dep_t *soonest = NULL;
    for (int i = 0; i < s_transit.n_deps; i++) {
        const ui_transit_dep_t *d = &s_transit.deps[i];
        if (d->n_minutes && (!soonest || d->minutes[0] < soonest->minutes[0])) soonest = d;
    }
    lv_label_set_text(s_tr_bus_route, soonest ? soonest->route : "");

    // Each half can be switched off in Settings.
    bool metro = s_transit.n_lines > 0 && s_set.on[SET_TRANSIT_METRO];
    bool buses = s_transit.n_deps > 0 && s_set.on[SET_TRANSIT_BUSES];
    set_visible(s_tr_metro, metro);
    set_visible(s_tr_buses, buses);
    set_visible(s_tr_road, buses);
    set_visible(s_tr_waiting, !metro && !buses);
    // The destination gets whatever width the card has (more when the metro is hidden).
    lv_obj_update_layout(s_tr_buses);
    for (int i = 0; i < s_transit.n_deps; i++) {
        lv_obj_set_width(s_tr_dep[i].label, lv_obj_get_content_width(s_tr_dep[i].row) - 74 - 88);
    }
    transit_anim_refresh();
}

static void transit_make(lv_obj_t *p)
{
    s_tr_title = label(p, f_title, C_TEXT, EN.transit);
    lv_obj_set_pos(s_tr_title, PAD + 2, 16);
    s_tr_waiting = label(p, f_text, C_FAINT, EN.waiting);
    lv_obj_align(s_tr_waiting, LV_ALIGN_CENTER, 0, 10);

    // Beside the title: a road with a bus stop at its right end. A bus drives
    // in, waits at the stop, and drives off (see bus_arrive / bus_leave).
    s_tr_road = box(p);
    lv_obj_set_size(s_tr_road, ROAD_W, 50);
    lv_obj_align(s_tr_road, LV_ALIGN_TOP_RIGHT, -PAD, 6);
    lv_obj_set_style_radius(shape(s_tr_road, 0, 45, ROAD_W, 3, C_EDGE), 0, 0);        // the road
    lv_obj_set_style_radius(shape(s_tr_road, ROAD_W - 24, 14, 3, 31, C_MUTED), 0, 0);  // sign post
    lv_obj_t *sign = shape(s_tr_road, ROAD_W - 34, 2, 23, 23, C_ACCENT);
    lv_obj_set_style_radius(sign, 6, 0);
    lv_obj_set_style_pad_all(sign, 0, 0);
    lv_obj_t *sign_icon = lv_label_create(sign);
    lv_obj_set_style_text_font(sign_icon, &lv_font_montserrat_14, 0);
    lv_obj_set_style_text_color(sign_icon, lv_color_hex(C_BG), 0);
    lv_label_set_text(sign_icon, LV_SYMBOL_GPS);
    lv_obj_center(sign_icon);
    bus_make(s_tr_road);

    lv_obj_t *row = card_row(p, 62, 402);

    // Metro: one row per line. A disc in the line's colour with its number,
    // the line's name, and its status (up to two lines of text when disrupted).
    s_tr_metro = card(row);
    lv_obj_set_height(s_tr_metro, LV_PCT(100));
    lv_obj_set_flex_grow(s_tr_metro, 4);
    s_tr_metro_title = caption(s_tr_metro, EN.metro);
    for (int i = 0; i < UI_TRANSIT_LINES; i++) {
        lv_obj_t *line = box(s_tr_metro);
        lv_obj_set_size(line, LV_PCT(100), 78);
        lv_obj_set_pos(line, 0, 36 + i * 84);
        lv_obj_t *disc = dot(line, 40, LINE_COLOR[i]);
        lv_obj_set_pos(disc, 0, 2);
        lv_obj_set_style_pad_all(disc, 0, 0);
        lv_obj_center(label(disc, f_text, C_BG, LINE_ID[i]));
        s_tr_line[i].disc = disc;
        // To the right of the name: a short track with a train on it.
        lv_obj_t *track = box(line);
        lv_obj_set_size(track, 96, 10);
        lv_obj_align(track, LV_ALIGN_TOP_RIGHT, 0, 9);
        lv_obj_set_style_radius(shape(track, 0, 4, 96, 2, C_TRACK), 0, 0);
        s_tr_line[i].track = track;
        s_tr_line[i].train = shape(track, 36, 0, 24, 10, LINE_COLOR[i]);
        s_tr_line[i].name = label(line, f_text, C_TEXT, EN.lines[i]);
        lv_obj_set_pos(s_tr_line[i].name, 54, 0);
        s_tr_line[i].status = label(line, f_small, C_FAINT, "--");
        lv_obj_set_pos(s_tr_line[i].status, 54, 29);
        lv_obj_set_size(s_tr_line[i].status, lv_pct(100) , 2 * lv_font_get_line_height(f_small));
        lv_obj_set_style_pad_right(s_tr_line[i].status, 54, 0);  // width is 100% minus the disc
        lv_obj_set_style_text_line_space(s_tr_line[i].status, 0, 0);
        lv_label_set_long_mode(s_tr_line[i].status, LV_LABEL_LONG_DOT);
    }

    // Buses: route badge, where it goes, minutes until the next ones.
    s_tr_buses = card(row);
    lv_obj_set_height(s_tr_buses, LV_PCT(100));
    lv_obj_set_flex_grow(s_tr_buses, 5);
    s_tr_buses_title = caption(s_tr_buses, EN.buses);
    for (int i = 0; i < UI_TRANSIT_DEPS; i++) {
        dep_row_t *r = &s_tr_dep[i];
        r->row = box(s_tr_buses);
        lv_obj_set_size(r->row, LV_PCT(100), 52);
        lv_obj_set_pos(r->row, 0, 34 + i * 56);
        lv_obj_t *badge = lv_obj_create(r->row);
        lv_obj_set_size(badge, 62, 36);
        lv_obj_align(badge, LV_ALIGN_LEFT_MID, 0, 0);
        lv_obj_set_style_radius(badge, 10, 0);
        lv_obj_set_style_border_width(badge, 0, 0);
        lv_obj_set_style_pad_all(badge, 0, 0);
        lv_obj_set_style_bg_color(badge, tint(C_ACCENT, C_CARD, 24), 0);
        lv_obj_remove_flag(badge, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        r->route = label(badge, f_text, C_ACCENT, "");
        lv_obj_center(r->route);
        r->label = label(r->row, f_text, C_TEXT, "");
        lv_obj_set_width(r->label, 176);
        one_line(r->label, f_text);
        lv_obj_align(r->label, LV_ALIGN_LEFT_MID, 74, 0);
        r->next = label(r->row, f_text, C_TEXT, "");
        lv_obj_align(r->next, LV_ALIGN_RIGHT_MID, 0, 0);
        r->later = label(r->row, f_small, C_MUTED, "");
        lv_obj_align(r->later, LV_ALIGN_RIGHT_MID, 0, 14);
    }
    transit_refresh();
}

// ---- github --------------------------------------------------------------------------
#define GH_CELL 18
#define GH_GAP  4

// The chart is one object that paints its squares itself: 140 separate
// objects would be far heavier than 140 rectangles.
static void gh_grid_draw(lv_event_t *e)
{
    static const uint32_t shade[5] = {C_TRACK, 0x0E4429, 0x006D32, 0x26A641, 0x39D353};
    lv_obj_t *obj = lv_event_get_target(e);
    lv_area_t box_area;
    lv_obj_get_coords(obj, &box_area);
    lv_draw_rect_dsc_t dsc;
    lv_draw_rect_dsc_init(&dsc);
    dsc.radius = 4;
    dsc.bg_opa = LV_OPA_COVER;
    int first = UI_GH_WEEKS - s_github.n_weeks;  // short history sits at the right
    for (int w = 0; w < s_github.n_weeks && w < s_gh_cols; w++) {
        for (int d = 0; d < s_github.days[w]; d++) {
            lv_area_t cell;
            cell.x1 = box_area.x1 + (first + w) * (GH_CELL + GH_GAP);
            cell.y1 = box_area.y1 + d * (GH_CELL + GH_GAP);
            cell.x2 = cell.x1 + GH_CELL - 1;
            cell.y2 = cell.y1 + GH_CELL - 1;
            dsc.bg_color = lv_color_hex(shade[s_github.level[w][d] > 4 ? 4 : s_github.level[w][d]]);
            lv_draw_rect(lv_event_get_layer(e), &dsc, &cell);
        }
    }
}

static void gh_cols_cb(void *obj, int32_t v)
{
    s_gh_cols = v;
    lv_obj_invalidate(obj);
}

// When the tab opens, the chart sweeps in from the left. A CI run in progress
// has a pulsing dot while the tab is open.
static void github_anim_refresh(bool opened)
{
    bool active = s_tab == UI_TAB_GITHUB;
    if (active && opened && ANIM) {
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_gh_grid);
        lv_anim_set_exec_cb(&a, gh_cols_cb);
        lv_anim_set_values(&a, 0, UI_GH_WEEKS);
        lv_anim_set_duration(&a, 700);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);
    } else if (!lv_anim_get(s_gh_grid, gh_cols_cb)) {
        gh_cols_cb(s_gh_grid, UI_GH_WEEKS);
    }
    for (int i = 0; i < UI_GH_REPOS; i++) {
        bool pulse = active && ANIM && i < s_github.n_ci && s_github.ci[i].status == UI_CI_RUNNING;
        if (pulse == s_gh_ci[i].pulsing) continue;
        s_gh_ci[i].pulsing = pulse;
        lv_anim_delete(s_gh_ci[i].dot, anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(s_gh_ci[i].dot, LV_OPA_COVER, 0);
        if (!pulse) continue;
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_gh_ci[i].dot);
        lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
        lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
        lv_anim_set_duration(&a, 700);
        lv_anim_set_playback_duration(&a, 700);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_start(&a);
    }
}

static void github_refresh(void)
{
    static const uint32_t ci_color[4] = {C_FAINT, C_OK, C_HOT, C_WARN};
    const ui_github_t *g = &s_github;
    bool have = g->n_weeks > 0 || g->prs >= 0 || g->n_ci > 0;
    set_visible(s_gh_waiting, !have);
    if (g->user[0]) lv_label_set_text_fmt(s_gh_user, "@%s", g->user);
    else lv_label_set_text(s_gh_user, "");
    lv_obj_align_to(s_gh_user, s_gh_title, LV_ALIGN_OUT_RIGHT_BOTTOM, 12, -3);
    lv_label_set_text_fmt(s_gh_total, "%d", g->total);
    lv_label_set_text_fmt(s_gh_streak, "%d", g->streak);
    lv_obj_set_style_text_color(s_gh_streak, lv_color_hex(g->streak ? C_WARN : C_FAINT), 0);
    lv_obj_align_to(s_gh_streak_text, s_gh_streak, LV_ALIGN_OUT_RIGHT_BOTTOM, 8, -5);

    const int counts[3] = {g->prs, g->reviews, g->issues};
    for (int i = 0; i < 3; i++) {
        if (counts[i] < 0) lv_label_set_text(s_gh_count[i], "--");
        else lv_label_set_text_fmt(s_gh_count[i], "%d", counts[i]);
        // Something waiting on you (a review request) stands out.
        lv_obj_set_style_text_color(s_gh_count[i], lv_color_hex(counts[i] <= 0 ? C_FAINT
                                                                : i == 1      ? C_WARN
                                                                              : C_TEXT), 0);
    }
    set_visible(s_gh_ci_card, g->n_ci > 0);
    for (int i = 0; i < UI_GH_REPOS; i++) {
        set_visible(s_gh_ci[i].row, i < g->n_ci);
        if (i >= g->n_ci) continue;
        int st = g->ci[i].status;
        lv_label_set_text(s_gh_ci[i].repo, g->ci[i].repo);
        lv_label_set_text(s_gh_ci[i].status, STR->ci[st]);
        lv_obj_set_style_text_color(s_gh_ci[i].status, lv_color_hex(ci_color[st]), 0);
        lv_obj_set_style_bg_color(s_gh_ci[i].dot, lv_color_hex(ci_color[st]), 0);
    }
    lv_obj_invalidate(s_gh_grid);
    github_anim_refresh(false);
}

static void github_make(lv_obj_t *p)
{
    s_gh_title = label(p, f_title, C_TEXT, "GitHub");
    lv_obj_set_pos(s_gh_title, PAD + 2, 16);
    s_gh_user = label(p, f_small, C_MUTED, "");
    s_gh_waiting = label(p, f_small, C_FAINT, "...");
    lv_obj_align(s_gh_waiting, LV_ALIGN_TOP_RIGHT, -PAD, 22);

    // Contribution chart on the left, the year's total and the streak on the right.
    lv_obj_t *top = card(p);
    lv_obj_set_size(top, INNER_W, 190);
    lv_obj_set_pos(top, PAD, 62);
    s_gh_grid = box(top);
    lv_obj_set_size(s_gh_grid, UI_GH_WEEKS * (GH_CELL + GH_GAP), 7 * (GH_CELL + GH_GAP));
    lv_obj_align(s_gh_grid, LV_ALIGN_LEFT_MID, 0, 2);
    lv_obj_add_event_cb(s_gh_grid, gh_grid_draw, LV_EVENT_DRAW_MAIN, NULL);
    s_gh_cols = UI_GH_WEEKS;
    lv_obj_t *side = box(top);
    lv_obj_set_size(side, 186, LV_PCT(100));
    lv_obj_align(side, LV_ALIGN_RIGHT_MID, 0, 0);
    s_gh_total = label(side, f_big, C_TEXT, "0");
    lv_obj_set_pos(s_gh_total, 0, 4);
    s_gh_total_text = label(side, f_small, C_MUTED, EN.contributions);
    lv_obj_set_width(s_gh_total_text, 186);
    lv_obj_set_pos(s_gh_total_text, 0, 52);
    s_gh_streak = label(side, f_title, C_FAINT, "0");
    lv_obj_align(s_gh_streak, LV_ALIGN_BOTTOM_LEFT, 0, -4);
    s_gh_streak_text = label(side, f_small, C_MUTED, EN.streak);

    lv_obj_t *row = card_row(p, 268, 196);

    // Open work: three counts.
    lv_obj_t *work = card(row);
    lv_obj_set_height(work, LV_PCT(100));
    lv_obj_set_flex_grow(work, 1);
    for (int i = 0; i < 3; i++) {
        lv_obj_t *line = box(work);
        lv_obj_set_size(line, LV_PCT(100), 50);
        lv_obj_set_pos(line, 0, 4 + i * 54);
        s_gh_count_name[i] = label(line, f_text, C_MUTED, EN.gh_counts[i]);
        lv_obj_align(s_gh_count_name[i], LV_ALIGN_LEFT_MID, 0, 0);
        s_gh_count[i] = label(line, f_title, C_FAINT, "--");
        lv_obj_align(s_gh_count[i], LV_ALIGN_RIGHT_MID, 0, 0);
    }

    // CI: the latest run of each chosen repository.
    s_gh_ci_card = card(row);
    lv_obj_set_height(s_gh_ci_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_gh_ci_card, 1);
    caption(s_gh_ci_card, "CI");
    for (int i = 0; i < UI_GH_REPOS; i++) {
        lv_obj_t *line = box(s_gh_ci_card);
        lv_obj_set_size(line, LV_PCT(100), 32);
        lv_obj_set_pos(line, 0, 30 + i * 34);
        s_gh_ci[i].row = line;
        s_gh_ci[i].dot = dot(line, 12, C_FAINT);
        lv_obj_align(s_gh_ci[i].dot, LV_ALIGN_LEFT_MID, 2, 0);
        s_gh_ci[i].repo = label(line, f_text, C_TEXT, "");
        lv_obj_set_width(s_gh_ci[i].repo, 170);
        one_line(s_gh_ci[i].repo, f_text);
        lv_obj_align(s_gh_ci[i].repo, LV_ALIGN_LEFT_MID, 26, 0);
        s_gh_ci[i].status = label(line, f_small, C_FAINT, "");
        lv_obj_align(s_gh_ci[i].status, LV_ALIGN_RIGHT_MID, 0, 0);
    }
    github_refresh();
}

// ---- lights --------------------------------------------------------------------------
static void light_send(const ui_light_t *l, const char *what)
{
    char id[48];
    snprintf(id, sizeof(id), "%s:%s", l->id, what);
    hub_server_send_action("light", id);
}

// Shows one light's state on its card.
static void light_card_show(int i)
{
    const ui_light_t *l = &s_lights[i];
    light_card_t *c = &s_li_card[i];
    bool lit = l->scene || l->on == 1;
    uint32_t color = l->scene ? C_ACCENT : C_SUN;
    lv_obj_set_style_bg_color(c->bulb, lit ? lv_color_hex(color) : lv_color_hex(C_TRACK), 0);
    lv_obj_set_style_border_color(c->halo, lit ? tint(color, C_CARD, 35) : lv_color_hex(C_CARD), 0);
    lv_obj_set_style_border_color(c->card, lit && !l->scene ? tint(C_SUN, C_CARD, 40) : lv_color_hex(C_EDGE), 0);
    lv_label_set_text(c->name, l->name);
    if (l->scene) lv_label_set_text(c->state, STR->scene);
    else if (l->on < 0) lv_label_set_text(c->state, "--");
    else if (l->on && l->brightness >= 0) lv_label_set_text_fmt(c->state, "%s · %d %%", STR->light_on, l->brightness);
    else lv_label_set_text(c->state, l->on ? STR->light_on : STR->light_off);
    lv_obj_set_style_text_color(c->state, lv_color_hex(lit && !l->scene ? C_SUN : C_MUTED), 0);

    bool dimmable = !l->scene && l->brightness >= 0;
    set_visible(c->slider, dimmable);
    // Leave the slider alone while a finger is dragging it.
    if (dimmable && !lv_obj_has_state(c->slider, LV_STATE_PRESSED)) {
        lv_slider_set_value(c->slider, l->brightness, LV_ANIM_OFF);
    }
}

// Tapping a card switches the light (or runs the scene). The card changes at
// once; the companion's next message confirms or corrects it.
static void light_tap_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    ui_light_t *l = &s_lights[i];
    if (l->scene) {
        light_send(l, "run");
        return;
    }
    l->on = l->on == 1 ? 0 : 1;
    light_send(l, "toggle");
    light_card_show(i);
}

// Letting go of the slider sets the brightness (and turns the light on).
static void light_slider_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    ui_light_t *l = &s_lights[i];
    char what[16];
    l->brightness = (int)lv_slider_get_value(s_li_card[i].slider);
    l->on = 1;
    snprintf(what, sizeof(what), "bri:%d", l->brightness);
    light_send(l, what);
    light_card_show(i);
}

static void lights_refresh(void)
{
    set_visible(s_li_waiting, s_n_lights == 0);
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        set_visible(s_li_card[i].card, i < s_n_lights);
        if (i < s_n_lights) light_card_show(i);
    }
}

static void lights_make(lv_obj_t *p)
{
    s_li_title = label(p, f_title, C_TEXT, EN.lights);
    lv_obj_set_pos(s_li_title, PAD + 2, 16);
    s_li_waiting = label(p, f_text, C_FAINT, EN.no_lights);
    lv_obj_align(s_li_waiting, LV_ALIGN_CENTER, 0, 10);

    // Up to six cards, three across.
    s_li_grid = box(p);
    lv_obj_set_size(s_li_grid, INNER_W, 402);
    lv_obj_set_pos(s_li_grid, PAD, 62);
    lv_obj_set_flex_flow(s_li_grid, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_style_pad_gap(s_li_grid, 14, 0);
    for (int i = 0; i < UI_MAX_LIGHTS; i++) {
        light_card_t *c = &s_li_card[i];
        c->card = card(s_li_grid);
        lv_obj_set_size(c->card, (INNER_W - 28) / 3, 194);
        lv_obj_set_style_bg_color(c->card, lv_color_hex(C_PRESS), LV_STATE_PRESSED);
        lv_obj_add_flag(c->card, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(c->card, light_tap_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);

        // A bulb: a ring of glow, the glass, and a small base.
        c->halo = shape(c->card, 0, 0, 60, 60, C_CARD);
        lv_obj_set_style_bg_opa(c->halo, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(c->halo, 4, 0);
        c->bulb = shape(c->card, 10, 10, 40, 40, C_TRACK);
        lv_obj_set_style_radius(shape(c->card, 22, 52, 16, 9, C_MUTED), 3, 0);

        c->name = label(c->card, f_text, C_TEXT, "");
        lv_obj_set_width(c->name, LV_PCT(100));
        one_line(c->name, f_text);
        lv_obj_set_pos(c->name, 0, 72);
        c->state = label(c->card, f_small, C_MUTED, "");
        lv_obj_set_pos(c->state, 0, 101);

        c->slider = lv_slider_create(c->card);
        lv_obj_set_size(c->slider, LV_PCT(88), 8);
        lv_obj_align(c->slider, LV_ALIGN_BOTTOM_MID, 0, -8);
        lv_slider_set_range(c->slider, 1, 100);
        lv_obj_set_ext_click_area(c->slider, 16);  // easier to grab
        lv_obj_remove_flag(c->slider, LV_OBJ_FLAG_GESTURE_BUBBLE);  // dragging it must not change tab
        lv_obj_set_style_bg_color(c->slider, lv_color_hex(C_TRACK), LV_PART_MAIN);
        lv_obj_set_style_bg_opa(c->slider, LV_OPA_COVER, LV_PART_MAIN);
        lv_obj_set_style_bg_color(c->slider, lv_color_hex(C_SUN), LV_PART_INDICATOR);
        lv_obj_set_style_bg_color(c->slider, lv_color_hex(C_TEXT), LV_PART_KNOB);
        lv_obj_set_style_pad_all(c->slider, 7, LV_PART_KNOB);
        lv_obj_set_style_shadow_width(c->slider, 0, LV_PART_KNOB);
        lv_obj_add_event_cb(c->slider, light_slider_cb, LV_EVENT_RELEASED, (void *)(intptr_t)i);
    }
    lights_refresh();
}

// ---- agenda --------------------------------------------------------------------------
// A site that is down has a pulsing dot while the tab is open.
static void agenda_anim_refresh(void)
{
    for (int i = 0; i < UI_MAX_SITES; i++) {
        bool pulse = ANIM && s_tab == UI_TAB_AGENDA && i < s_n_sites && !s_sites[i].up;
        if (pulse == s_ag_site[i].pulsing) continue;
        s_ag_site[i].pulsing = pulse;
        lv_anim_delete(s_ag_site[i].dot, anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(s_ag_site[i].dot, LV_OPA_COVER, 0);
        if (!pulse) continue;
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_ag_site[i].dot);
        lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
        lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
        lv_anim_set_duration(&a, 600);
        lv_anim_set_playback_duration(&a, 600);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_start(&a);
    }
}

static void agenda_refresh(void)
{
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        set_visible(s_ag_event[i].row, i < s_n_countdowns);
        if (i >= s_n_countdowns) continue;
        const ui_countdown_t *e = &s_countdowns[i];
        // The nearer the date, the warmer the number.
        uint32_t color = e->days <= 0 ? C_HOT : e->days <= 3 ? C_WARN : e->days <= 14 ? C_TEXT : C_MUTED;
        lv_label_set_text_fmt(s_ag_event[i].number, "%d", e->days < 0 ? 0 : e->days);
        lv_obj_set_style_text_color(s_ag_event[i].number, lv_color_hex(color), 0);
        lv_label_set_text(s_ag_event[i].title, e->title);
        const char *month = e->month >= 1 && e->month <= 12 ? STR->months[e->month - 1] : "";
        if (e->days <= 0) lv_label_set_text(s_ag_event[i].date, STR->today);
        else if (e->days == 1) lv_label_set_text(s_ag_event[i].date, STR->tomorrow);
        else if (s_fr) lv_label_set_text_fmt(s_ag_event[i].date, "%d %s", e->day, month);
        else lv_label_set_text_fmt(s_ag_event[i].date, "%s %d", month, e->day);
    }
    for (int i = 0; i < UI_MAX_SITES; i++) {
        set_visible(s_ag_site[i].row, i < s_n_sites);
        if (i >= s_n_sites) continue;
        const ui_site_t *site = &s_sites[i];
        lv_label_set_text(s_ag_site[i].name, site->name);
        lv_obj_set_style_bg_color(s_ag_site[i].dot, lv_color_hex(site->up ? C_OK : C_HOT), 0);
        if (site->up) lv_label_set_text_fmt(s_ag_site[i].status, "%d ms", site->ms);
        else lv_label_set_text(s_ag_site[i].status, STR->down);
        lv_obj_set_style_text_color(s_ag_site[i].status, lv_color_hex(site->up ? C_MUTED : C_HOT), 0);
    }
    // Each half shows only when the computer sends it; the other takes the room.
    set_visible(s_ag_events_card, s_n_countdowns > 0);
    set_visible(s_ag_sites_card, s_n_sites > 0);
    agenda_anim_refresh();
}

static void agenda_make(lv_obj_t *p)
{
    s_ag_title = label(p, f_title, C_TEXT, "Agenda");
    lv_obj_set_pos(s_ag_title, PAD + 2, 16);
    lv_obj_t *row = card_row(p, 62, 402);

    // Countdowns: days left as a big number, then what it is and when.
    s_ag_events_card = card(row);
    lv_obj_set_height(s_ag_events_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_ag_events_card, 1);
    s_ag_events_title = caption(s_ag_events_card, EN.days_left);
    for (int i = 0; i < UI_MAX_COUNTDOWNS; i++) {
        lv_obj_t *line = box(s_ag_events_card);
        lv_obj_set_size(line, LV_PCT(100), 52);
        lv_obj_set_pos(line, 0, 34 + i * 56);
        s_ag_event[i].row = line;
        s_ag_event[i].number = label(line, f_title, C_TEXT, "");
        lv_obj_set_width(s_ag_event[i].number, 52);
        lv_obj_set_style_text_align(s_ag_event[i].number, LV_TEXT_ALIGN_RIGHT, 0);
        lv_obj_align(s_ag_event[i].number, LV_ALIGN_LEFT_MID, 0, 0);
        s_ag_event[i].title = label(line, f_text, C_TEXT, "");
        lv_obj_set_width(s_ag_event[i].title, LV_PCT(100));
        lv_obj_set_style_pad_right(s_ag_event[i].title, 68, 0);  // leaves room for the number column
        one_line(s_ag_event[i].title, f_text);
        lv_obj_set_pos(s_ag_event[i].title, 68, 0);
        s_ag_event[i].date = label(line, f_small, C_MUTED, "");
        lv_obj_set_pos(s_ag_event[i].date, 68, 28);
    }

    // Sites: a dot, the name, and how fast it answered (or that it didn't).
    s_ag_sites_card = card(row);
    lv_obj_set_height(s_ag_sites_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_ag_sites_card, 1);
    s_ag_sites_title = caption(s_ag_sites_card, EN.sites);
    for (int i = 0; i < UI_MAX_SITES; i++) {
        lv_obj_t *line = box(s_ag_sites_card);
        lv_obj_set_size(line, LV_PCT(100), 52);
        lv_obj_set_pos(line, 0, 34 + i * 56);
        s_ag_site[i].row = line;
        s_ag_site[i].dot = dot(line, 12, C_OK);
        lv_obj_align(s_ag_site[i].dot, LV_ALIGN_LEFT_MID, 2, 0);
        s_ag_site[i].name = label(line, f_text, C_TEXT, "");
        lv_obj_set_width(s_ag_site[i].name, LV_PCT(100));
        lv_obj_set_style_pad_right(s_ag_site[i].name, 116, 0);  // dot on the left, status on the right
        one_line(s_ag_site[i].name, f_text);
        lv_obj_align(s_ag_site[i].name, LV_ALIGN_LEFT_MID, 26, 0);
        s_ag_site[i].status = label(line, f_small, C_MUTED, "");
        lv_obj_align(s_ag_site[i].status, LV_ALIGN_RIGHT_MID, 0, 0);
    }
    agenda_refresh();
}

// ---- claude code ---------------------------------------------------------------------
static const uint32_t WAIT_COLOR[3] = {C_ACCENT, C_WARN, C_VIOLET};  // by UI_WAIT_*

// "45 min", "2 h 05", "3 d 4 h" (French: "3 j 4 h").
static void duration_text(lv_obj_t *l, int min)
{
    if (min < 60) lv_label_set_text_fmt(l, "%d min", min);
    else if (min < 24 * 60) lv_label_set_text_fmt(l, "%d h %02d", min / 60, min % 60);
    else lv_label_set_text_fmt(l, "%d %s %d h", min / 1440, STR->day_letter, min % 1440 / 60);
}

// The dot of each waiting session pulses while the tab is open.
static void claude_anim_refresh(void)
{
    if (!s_cl_row[0].dot) return;
    for (int i = 0; i < UI_CLAUDE_WAITING; i++) {
        bool pulse = ANIM && s_tab == UI_TAB_CLAUDE && i < s_claude.n_waiting;
        if (pulse == s_cl_row[i].pulsing) continue;
        s_cl_row[i].pulsing = pulse;
        lv_anim_delete(s_cl_row[i].dot, anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(s_cl_row[i].dot, LV_OPA_COVER, 0);
        if (!pulse) continue;
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_cl_row[i].dot);
        lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
        lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
        lv_anim_set_duration(&a, 700);
        lv_anim_set_playback_duration(&a, 700);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_start(&a);
    }
}

static void claude_refresh(void)
{
    const ui_claude_t *c = &s_claude;
    const int pct[2] = {c->session_pct, c->week_pct};
    const int reset[2] = {c->session_reset_min, c->week_reset_min};
    for (int i = 0; i < 2; i++) {
        lv_label_set_text(s_cl_limit[i].name, STR->cl_limits[i]);
        meter_set(&s_cl_limit[i].ring, pct[i] > 100 ? 100 : pct[i]);
        if (pct[i] < 0) {
            lv_label_set_text(s_cl_limit[i].resets, STR->cl_unknown);
            lv_label_set_text(s_cl_limit[i].when, "");
        } else {
            lv_label_set_text(s_cl_limit[i].resets, reset[i] >= 0 ? STR->resets_in : "");
            if (reset[i] >= 0) duration_text(s_cl_limit[i].when, reset[i]);
            else lv_label_set_text(s_cl_limit[i].when, "");
        }
    }
    for (int i = 0; i < UI_CLAUDE_WAITING; i++) {
        set_visible(s_cl_row[i].row, i < c->n_waiting);
        if (i >= c->n_waiting) continue;
        int r = c->waiting[i].reason;
        if (r < 0 || r > 2) r = UI_WAIT_INPUT;
        lv_label_set_text(s_cl_row[i].project, c->waiting[i].project);
        lv_label_set_text(s_cl_row[i].reason, STR->cl_reasons[r]);
        lv_obj_set_style_text_color(s_cl_row[i].reason, lv_color_hex(WAIT_COLOR[r]), 0);
        lv_obj_set_style_bg_color(s_cl_row[i].dot, lv_color_hex(WAIT_COLOR[r]), 0);
        duration_text(s_cl_row[i].since, c->waiting[i].since_min);
    }
    set_visible(s_cl_none, c->n_waiting == 0);
    claude_anim_refresh();
}

static void claude_limit_make(lv_obj_t *col, int i)
{
    lv_obj_t *c = card(col);
    lv_obj_set_width(c, LV_PCT(100));
    lv_obj_set_flex_grow(c, 1);
    s_cl_limit[i].name = caption(c, EN.cl_limits[i]);

    // A ring like the System tab's gauges: amber past 80 %, red past 92 %.
    meter_t *m = &s_cl_limit[i].ring;
    m->arc = true;
    m->color = i == 0 ? C_ACCENT : C_VIOLET;
    m->shown = -1;
    m->ind = lv_arc_create(c);
    lv_obj_set_size(m->ind, 128, 128);
    lv_obj_align(m->ind, LV_ALIGN_BOTTOM_LEFT, 0, 4);
    lv_arc_set_rotation(m->ind, 135);
    lv_arc_set_bg_angles(m->ind, 0, 270);
    lv_arc_set_range(m->ind, 0, 100);
    lv_arc_set_value(m->ind, 0);
    lv_obj_remove_style(m->ind, NULL, LV_PART_KNOB);
    lv_obj_remove_flag(m->ind, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_arc_width(m->ind, 11, LV_PART_MAIN);
    lv_obj_set_style_arc_width(m->ind, 11, LV_PART_INDICATOR);
    lv_obj_set_style_arc_color(m->ind, lv_color_hex(C_TRACK), LV_PART_MAIN);
    lv_obj_set_style_arc_color(m->ind, lv_color_hex(m->color), LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(m->ind, true, LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(m->ind, true, LV_PART_INDICATOR);
    m->value = label(m->ind, f_big, C_FAINT, "--");
    lv_obj_align(m->value, LV_ALIGN_CENTER, 0, -6);
    m->unit = label(m->ind, f_small, C_MUTED, "%");
    lv_obj_align(m->unit, LV_ALIGN_CENTER, 0, 26);
    lv_obj_add_flag(m->unit, LV_OBJ_FLAG_HIDDEN);

    // Beside it: when the limit starts over.
    lv_obj_t *side = box(c);
    lv_obj_set_size(side, 150, 128);
    lv_obj_align(side, LV_ALIGN_BOTTOM_RIGHT, 0, 4);
    s_cl_limit[i].resets = label(side, f_small, C_MUTED, "");
    lv_obj_set_width(s_cl_limit[i].resets, 150);
    lv_label_set_long_mode(s_cl_limit[i].resets, LV_LABEL_LONG_WRAP);
    lv_obj_align(s_cl_limit[i].resets, LV_ALIGN_LEFT_MID, 0, -16);
    s_cl_limit[i].when = label(side, f_title, C_TEXT, "");
    lv_obj_align(s_cl_limit[i].when, LV_ALIGN_LEFT_MID, 0, 16);
}

static void claude_make(lv_obj_t *p)
{
    s_cl_title = label(p, f_title, C_TEXT, "Claude Code");
    lv_obj_set_pos(s_cl_title, PAD + 2, 16);

    // Left: the 5-hour and weekly limits, one above the other.
    lv_obj_t *col = box(p);
    lv_obj_set_size(col, 316, 402);
    lv_obj_set_pos(col, PAD, 62);
    lv_obj_set_flex_flow(col, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(col, GAP, 0);
    claude_limit_make(col, 0);
    claude_limit_make(col, 1);

    // Right: the sessions waiting for you, oldest first.
    s_cl_wait_card = card(p);
    lv_obj_set_size(s_cl_wait_card, INNER_W - 316 - GAP, 402);
    lv_obj_set_pos(s_cl_wait_card, PAD + 316 + GAP, 62);
    s_cl_wait_title = caption(s_cl_wait_card, EN.cl_waiting);
    for (int i = 0; i < UI_CLAUDE_WAITING; i++) {
        lv_obj_t *line = box(s_cl_wait_card);
        lv_obj_set_size(line, LV_PCT(100), 60);
        lv_obj_set_pos(line, 0, 34 + i * 66);
        s_cl_row[i].row = line;
        s_cl_row[i].dot = dot(line, 12, C_WARN);
        lv_obj_align(s_cl_row[i].dot, LV_ALIGN_LEFT_MID, 2, -12);
        s_cl_row[i].project = label(line, f_text, C_TEXT, "");
        lv_obj_set_width(s_cl_row[i].project, LV_PCT(100));
        lv_obj_set_style_pad_right(s_cl_row[i].project, 100, 0);  // dot on the left, minutes on the right
        one_line(s_cl_row[i].project, f_text);
        lv_obj_set_pos(s_cl_row[i].project, 26, 2);
        s_cl_row[i].reason = label(line, f_small, C_WARN, "");
        lv_obj_set_pos(s_cl_row[i].reason, 26, 32);
        s_cl_row[i].since = label(line, f_small, C_MUTED, "");
        lv_obj_align(s_cl_row[i].since, LV_ALIGN_TOP_RIGHT, 0, 6);
    }

    // Nobody waiting: a calm tick in the middle of the card.
    s_cl_none = box(s_cl_wait_card);
    lv_obj_set_size(s_cl_none, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_align(s_cl_none, LV_ALIGN_CENTER, 0, 10);
    lv_obj_set_flex_flow(s_cl_none, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_cl_none, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(s_cl_none, 14, 0);
    lv_obj_t *badge = lv_obj_create(s_cl_none);
    lv_obj_set_size(badge, 72, 72);
    lv_obj_set_style_radius(badge, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_style_border_width(badge, 0, 0);
    lv_obj_set_style_bg_color(badge, tint(C_OK, C_CARD, 18), 0);
    lv_obj_remove_flag(badge, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_t *tick = lv_label_create(badge);
    lv_obj_set_style_text_font(tick, &lv_font_montserrat_24, 0);
    lv_obj_set_style_text_color(tick, lv_color_hex(C_OK), 0);
    lv_label_set_text(tick, LV_SYMBOL_OK);
    lv_obj_center(tick);
    s_cl_none_title = label(s_cl_none, f_text, C_TEXT, EN.cl_none);
    s_cl_none_hint = label(s_cl_none, f_small, C_MUTED, EN.cl_none_hint);
    for (int i = 0; i < 2; i++) {
        lv_obj_t *l = i ? s_cl_none_hint : s_cl_none_title;
        lv_obj_set_width(l, LV_PCT(100));
        lv_label_set_long_mode(l, LV_LABEL_LONG_WRAP);
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
    }
    claude_refresh();
}

// The banner: shown on every tab but the Claude tab while a session waits,
// unless it was tapped away or switched off in Settings.
static void banner_refresh(void)
{
    if (!s_cl_banner) return;
    const ui_claude_t *c = &s_claude;
    bool show = c->n_waiting > 0 && s_set.on[SET_CLAUDE_ALERTS] && (s_caps & CAP_CLAUDE) &&
                s_tab != UI_TAB_CLAUDE && !s_cl_dismissed;
    bool was = !lv_obj_has_flag(s_cl_banner, LV_OBJ_FLAG_HIDDEN);
    if (show) {
        // The newest one, with a count of the others.
        int i = c->n_waiting - 1, r = c->waiting[i].reason;
        if (r < 0 || r > 2) r = UI_WAIT_INPUT;
        lv_label_set_text_fmt(s_cl_banner_text, "%s %s  ·  %s", c->waiting[i].project, STR->cl_needs_you,
                              STR->cl_reasons[r]);
        lv_obj_set_style_bg_color(s_cl_banner_dot, lv_color_hex(WAIT_COLOR[r]), 0);
        lv_obj_set_style_border_color(s_cl_banner, tint(WAIT_COLOR[r], C_CARD, 55), 0);
        lv_label_set_text_fmt(s_cl_banner_more, "+%d", c->n_waiting - 1);
        set_visible(s_cl_banner_more, c->n_waiting > 1);
    }
    if (show == was) return;
    set_visible(s_cl_banner, show);
    lv_anim_delete(s_cl_banner, anim_translate_y_cb);
    lv_anim_delete(s_cl_banner_dot, anim_bg_opa_cb);
    lv_obj_set_style_translate_y(s_cl_banner, 0, 0);
    lv_obj_set_style_bg_opa(s_cl_banner_dot, LV_OPA_COVER, 0);
    if (!show || !ANIM) return;
    // Drops in from above, and its dot keeps pulsing.
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_cl_banner);
    lv_anim_set_exec_cb(&a, anim_translate_y_cb);
    lv_anim_set_values(&a, -80, 0);
    lv_anim_set_duration(&a, 380);
    lv_anim_set_path_cb(&a, lv_anim_path_overshoot);
    lv_anim_start(&a);
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_cl_banner_dot);
    lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
    lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
    lv_anim_set_duration(&a, 700);
    lv_anim_set_playback_duration(&a, 700);
    lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
    lv_anim_start(&a);
}

static void banner_cb(lv_event_t *e)
{
    s_cl_dismissed = true;
    if (tab_available(UI_TAB_CLAUDE)) tab_select(UI_TAB_CLAUDE, true);
    banner_refresh();
}

static void banner_make(void)
{
    s_cl_banner = lv_obj_create(lv_layer_top());
    lv_obj_set_size(s_cl_banner, INNER_W, 56);
    lv_obj_set_pos(s_cl_banner, RAIL_W + PAD, 8);
    lv_obj_set_style_radius(s_cl_banner, 18, 0);
    lv_obj_set_style_border_width(s_cl_banner, 2, 0);
    lv_obj_set_style_pad_hor(s_cl_banner, 18, 0);
    lv_obj_set_style_pad_ver(s_cl_banner, 0, 0);
    lv_obj_remove_flag(s_cl_banner, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_add_flag(s_cl_banner, LV_OBJ_FLAG_HIDDEN);
    button_style(s_cl_banner, C_CARD, C_PRESS);
    lv_obj_add_event_cb(s_cl_banner, banner_cb, LV_EVENT_CLICKED, NULL);
    s_cl_banner_dot = dot(s_cl_banner, 14, C_WARN);
    lv_obj_align(s_cl_banner_dot, LV_ALIGN_LEFT_MID, 0, 0);
    s_cl_banner_text = label(s_cl_banner, f_text, C_TEXT, "");
    lv_obj_set_width(s_cl_banner_text, INNER_W - 36 - 30 - 70);
    one_line(s_cl_banner_text, f_text);
    lv_obj_align(s_cl_banner_text, LV_ALIGN_LEFT_MID, 28, 0);
    s_cl_banner_more = label(s_cl_banner, f_small, C_MUTED, "");
    lv_obj_align(s_cl_banner_more, LV_ALIGN_RIGHT_MID, -28, 0);
    lv_obj_t *arrow = label(s_cl_banner, &lv_font_montserrat_24, C_MUTED, LV_SYMBOL_RIGHT);
    lv_obj_align(arrow, LV_ALIGN_RIGHT_MID, 4, 0);
}

// ---- screen sleep --------------------------------------------------------------------
#define SLEEP_AFTER_MS (5 * 60 * 1000)  // "Sleep with PC": this long after the computer went away
#define WAKE_HOLD_MS   (60 * 1000)      // a touch keeps the screen on this long

static bool night_now(void)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_year < 120) return false;  // clock not set yet
    int h = tm.tm_hour, start = CONFIG_BUREAU_NIGHT_START, end = CONFIG_BUREAU_NIGHT_END;
    return start > end ? (h >= start || h < end) : (h >= start && h < end);  // usually spans midnight
}

// Decides four times a second whether the screen should be lit.
static void sleep_cb(lv_timer_t *t)
{
    if (hub_server_pc_online()) s_offline_since = lv_tick_get();
    bool sleep = (s_set.on[SET_SLEEP_WITH_PC] && lv_tick_elaps(s_offline_since) > SLEEP_AFTER_MS) ||
                 (s_set.on[SET_NIGHT_OFF] && night_now());
    if (lv_display_get_inactive_time(NULL) < WAKE_HOLD_MS) sleep = false;       // someone just touched it
    if (s_update && !lv_obj_has_flag(s_update, LV_OBJ_FLAG_HIDDEN)) sleep = false;  // show update progress
    if (sleep == s_asleep) return;
    s_asleep = sleep;
    ui_platform_backlight(!sleep);
    set_visible(s_wake_catcher, sleep);
}

// ---- text that depends on language or time -------------------------------------------
static void rate_text(lv_obj_t *l, float kbps)
{
    if (kbps < 0) kbps = 0;
    if (kbps >= 1000) lv_label_set_text_fmt(l, "%.1f Mb/s", kbps / 1000.0f);
    else lv_label_set_text_fmt(l, "%d kb/s", (int)(kbps + 0.5f));
}

static void refresh_static_text(void)
{
    for (int i = 0; i < UI_TAB_COUNT; i++) lv_label_set_text(s_tab_text[i], STR->tabs[i]);
    if (!s_has_track) {
        lv_label_set_text(s_media_title, STR->nothing_playing);
        lv_label_set_text(s_strip_title, STR->nothing_playing);
    }
    lv_label_set_text(s_hint_text, STR->hint);
    lv_label_set_text(s_sys_title, STR->system);
    lv_label_set_text(s_chart_title, STR->history);
    lv_label_set_text(s_net_title, STR->network);
    lv_label_set_text(s_disk_title, STR->disk);
    lv_label_set_text(s_np_caption, STR->now_playing);
    lv_label_set_text(s_sc_title, STR->shortcuts);
    lv_label_set_text(s_sc_empty, STR->no_shortcuts);
    lv_label_set_text(s_set_title, STR->settings);
    lv_label_set_text(s_set_note, STR->settings_note);
    for (int i = 0; i < 5; i++) lv_label_set_text(s_set_group[i], STR->groups[i]);
    for (int i = 0; i < SET_COUNT; i++) lv_label_set_text(s_set_name[i], STR->names[i]);
    lv_label_set_text(s_shop_title, STR->shop_title);
    lv_label_set_text(s_shop_clear_text, STR->shop_clear);
    lv_label_set_text(s_shop_empty_title, STR->shop_empty);
    lv_label_set_text(s_shop_empty_hint, STR->shop_hint);
    shop_header_refresh();
    lv_label_set_text(s_tr_title, STR->transit);
    lv_label_set_text(s_tr_metro_title, STR->metro);
    lv_label_set_text(s_tr_buses_title, STR->buses);
    lv_label_set_text(s_tr_waiting, STR->waiting);
    transit_refresh();
    lv_label_set_text(s_gh_total_text, STR->contributions);
    lv_label_set_text(s_gh_streak_text, STR->streak);
    for (int i = 0; i < 3; i++) lv_label_set_text(s_gh_count_name[i], STR->gh_counts[i]);
    github_refresh();
    lv_label_set_text(s_li_title, STR->lights);
    lv_label_set_text(s_li_waiting, STR->no_lights);
    lights_refresh();
    lv_label_set_text(s_ag_events_title, STR->days_left);
    lv_label_set_text(s_ag_sites_title, STR->sites);
    agenda_refresh();
    lv_label_set_text(s_cl_wait_title, STR->cl_waiting);
    lv_label_set_text(s_cl_none_title, STR->cl_none);
    lv_label_set_text(s_cl_none_hint, STR->cl_none_hint);
    claude_refresh();
    banner_refresh();
    weather_refresh();
}

static void tick_cb(lv_timer_t *t)
{
    time_t now = time(NULL);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_year >= 120) {  // clock is set (SNTP done)
        if (s_set.on[SET_CLOCK_24H]) {
            lv_label_set_text_fmt(s_clock, "%02d:%02d", tm.tm_hour, tm.tm_min);
            lv_obj_add_flag(s_ampm, LV_OBJ_FLAG_HIDDEN);
        } else {
            // 12-hour: big digits, with a small AM / PM beside them.
            int h = tm.tm_hour % 12;
            lv_label_set_text_fmt(s_clock, "%d:%02d", h ? h : 12, tm.tm_min);
            lv_label_set_text(s_ampm, tm.tm_hour < 12 ? "AM" : "PM");
            lv_obj_remove_flag(s_ampm, LV_OBJ_FLAG_HIDDEN);
            lv_obj_align_to(s_ampm, s_clock, LV_ALIGN_OUT_RIGHT_BOTTOM, 10, -24);
        }
        if (s_fr) {
            lv_label_set_text_fmt(s_date, "%s %d %s", STR->days[tm.tm_wday], tm.tm_mday, STR->months[tm.tm_mon]);
        } else {
            lv_label_set_text_fmt(s_date, "%s, %s %d", STR->days[tm.tm_wday], STR->months[tm.tm_mon], tm.tm_mday);
        }
        int part = tm.tm_hour < 5 ? 3 : tm.tm_hour < 12 ? 0 : tm.tm_hour < 18 ? 1 : tm.tm_hour < 23 ? 2 : 3;
        lv_label_set_text(s_greeting, STR->greetings[part]);
        // A thin line under the date fills up as the minute goes by.
        lv_bar_set_value(s_seconds, tm.tm_sec, tm.tm_sec && ANIM ? LV_ANIM_ON : LV_ANIM_OFF);
    }

    bool online = hub_server_pc_online();
    uint32_t status = online ? C_OK : C_WARN;
    lv_obj_set_style_bg_color(s_status_dot, lv_color_hex(status), 0);
    lv_obj_set_style_bg_color(s_rail_dot, lv_color_hex(status), 0);
    lv_label_set_text(s_status_text, online ? STR->online : STR->offline);
    // First boot (no companion has connected yet): say what to do next.
    set_visible(s_hint, !online && !(s_caps & CAP_MEDIA));
    if (s_was_online && !online) {
        // PC went away: don't keep showing stale numbers.
        for (int i = 0; i < M_COUNT; i++) {
            meter_set(&s_tile[i], -1);
            meter_set(&s_gauge[i], -1);
        }
        lv_label_set_text(s_net_down, "--");
        lv_label_set_text(s_net_up, "--");
        ui_set_media(NULL);
        ui_set_transit(NULL);
        ui_set_github(NULL);
        ui_set_lights(NULL, 0);
        ui_set_countdowns(NULL, 0);
        ui_set_sites(NULL, 0);
        ui_set_claude(NULL);
        ui_set_album_art(NULL, 0, 0);
    }
    if (online != s_was_online || !t) {
        // While waiting for the PC, the dot in the rail breathes.
        lv_anim_delete(s_rail_dot, anim_bg_opa_cb);
        lv_obj_set_style_bg_opa(s_rail_dot, LV_OPA_COVER, 0);
        if (!online && ANIM) {
            lv_anim_t a;
            lv_anim_init(&a);
            lv_anim_set_var(&a, s_rail_dot);
            lv_anim_set_exec_cb(&a, anim_bg_opa_cb);
            lv_anim_set_values(&a, LV_OPA_COVER, LV_OPA_20);
            lv_anim_set_duration(&a, 900);
            lv_anim_set_playback_duration(&a, 900);
            lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
            lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
            lv_anim_start(&a);
        }
    }
    s_was_online = online;

    // The companion only sends `media` when something changes, so the board
    // advances the position itself between messages. `t` is NULL when this is
    // called directly (not by the 1 s timer), which must not add a second.
    if (t && s_playing && s_dur_s > 0 && s_pos_s < s_dur_s) {
        s_pos_s++;
        progress_refresh();
    }
}

// ---- building the screen ---------------------------------------------------------------
static lv_obj_t *page_make(lv_obj_t *scr)
{
    lv_obj_t *p = box(scr);
    lv_obj_set_size(p, PAGE_W, SCREEN_H);
    lv_obj_set_pos(p, RAIL_W, 0);
    lv_obj_add_flag(p, LV_OBJ_FLAG_HIDDEN);
    return p;
}

// A full-width row of cards at a given height; hidden cards collapse.
static lv_obj_t *card_row(lv_obj_t *page, int y, int h)
{
    lv_obj_t *row = box(page);
    lv_obj_set_size(row, INNER_W, h);
    lv_obj_set_pos(row, PAD, y);
    lv_obj_set_style_pad_column(row, GAP, 0);
    lv_obj_set_flex_flow(row, LV_FLEX_FLOW_ROW);
    return row;
}

// Ten content tabs and Settings must fit down the 480 px rail.
#define TAB_H 42

static void rail_make(lv_obj_t *scr)
{
    static const char *const icons[UI_TAB_COUNT] = {
        LV_SYMBOL_HOME, LV_SYMBOL_CHARGE, LV_SYMBOL_AUDIO, LV_SYMBOL_KEYBOARD, LV_SYMBOL_POWER,
        LV_SYMBOL_LIST, LV_SYMBOL_GPS, LV_SYMBOL_BELL, LV_SYMBOL_SHUFFLE, LV_SYMBOL_EDIT, LV_SYMBOL_SETTINGS,
    };
    lv_obj_t *rail = box(scr);
    lv_obj_set_size(rail, RAIL_W, SCREEN_H);
    lv_obj_set_style_bg_color(rail, lv_color_hex(C_RAIL), 0);
    lv_obj_set_style_bg_opa(rail, LV_OPA_COVER, 0);
    lv_obj_set_style_border_color(rail, lv_color_hex(C_EDGE), 0);
    lv_obj_set_style_border_width(rail, 1, 0);
    lv_obj_set_style_border_side(rail, LV_BORDER_SIDE_RIGHT, 0);

    // Highlight behind the selected tab. It is positioned by hand (and animated).
    s_tab_ind = lv_obj_create(rail);
    lv_obj_remove_flag(s_tab_ind, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_size(s_tab_ind, RAIL_W - 12, TAB_H - 2);
    lv_obj_set_style_radius(s_tab_ind, 14, 0);
    lv_obj_set_pos(s_tab_ind, 8, 8);
    lv_obj_set_style_radius(s_tab_ind, 18, 0);
    lv_obj_set_style_border_width(s_tab_ind, 0, 0);
    lv_obj_set_style_bg_color(s_tab_ind, tint(C_ACCENT, C_RAIL, 18), 0);

    // The content tabs stack from the top (hidden ones collapse); Settings is
    // pinned to the bottom.
    lv_obj_t *tabs = box(rail);
    lv_obj_set_size(tabs, RAIL_W, LV_SIZE_CONTENT);
    lv_obj_set_pos(tabs, 0, 2);
    lv_obj_set_flex_flow(tabs, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(tabs, 1, 0);

    for (int i = 0; i < UI_TAB_COUNT; i++) {
        lv_obj_t *b = box(i == UI_TAB_SETTINGS ? rail : tabs);
        lv_obj_set_size(b, RAIL_W, TAB_H);
        if (i == UI_TAB_SETTINGS) lv_obj_align(b, LV_ALIGN_BOTTOM_MID, 0, -2);
        lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_flex_flow(b, LV_FLEX_FLOW_COLUMN);
        lv_obj_set_flex_align(b, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        lv_obj_set_style_pad_row(b, -3, 0);
        lv_obj_add_event_cb(b, tab_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
        s_tab_icon[i] = lv_label_create(b);
        lv_obj_set_style_text_font(s_tab_icon[i], &lv_font_montserrat_24, 0);
        lv_label_set_text(s_tab_icon[i], icons[i]);
        s_tab_text[i] = label(b, f_tiny, C_MUTED, EN.tabs[i]);
        s_tab_btn[i] = b;
    }

    // Connection status, in the rail's top corner so it shows on every tab.
    s_rail_dot = dot(rail, 8, C_WARN);
    lv_obj_align(s_rail_dot, LV_ALIGN_TOP_RIGHT, -9, 7);
}

static void home_make(lv_obj_t *p)
{
    // Top left: greeting, clock, date.
    s_greeting = label(p, f_text, C_MUTED, "");
    lv_obj_set_pos(s_greeting, PAD + 4, 16);
    s_clock = label(p, f_clock, C_TEXT, "--:--");
    lv_obj_set_pos(s_clock, PAD, 36);
    s_ampm = label(p, f_title, C_MUTED, "");
    lv_obj_add_flag(s_ampm, LV_OBJ_FLAG_HIDDEN);
    s_date = label(p, f_text, C_MUTED, "");
    lv_obj_set_pos(s_date, PAD + 4, 150);
    s_seconds = lv_bar_create(p);
    lv_obj_set_size(s_seconds, INNER_W, 3);
    lv_obj_set_pos(s_seconds, PAD, 196);
    bar_style(s_seconds, C_ACCENT);
    lv_bar_set_range(s_seconds, 0, 59);
    lv_obj_set_style_anim_duration(s_seconds, 1000, 0);

    // Top right: connection pill.
    lv_obj_t *pill = card(p);
    lv_obj_set_size(pill, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(pill, 14, 0);
    lv_obj_set_style_pad_ver(pill, 8, 0);
    lv_obj_set_style_radius(pill, LV_RADIUS_CIRCLE, 0);
    lv_obj_set_flex_flow(pill, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(pill, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(pill, 8, 0);
    lv_obj_align(pill, LV_ALIGN_TOP_RIGHT, -PAD, 20);
    s_status_dot = dot(pill, 10, C_WARN);
    s_status_text = label(pill, f_small, C_TEXT, EN.offline);

    // Under the pill: weather. Temperature, conditions and today's high / low
    // on the left, a drawn icon on the right. Hidden until the first fetch.
    s_wx = box(p);
    lv_obj_set_size(s_wx, 300, 100);
    lv_obj_align(s_wx, LV_ALIGN_TOP_RIGHT, -PAD, 78);
    s_wx_icon = box(s_wx);
    lv_obj_set_size(s_wx_icon, 72, 72);
    lv_obj_align(s_wx_icon, LV_ALIGN_TOP_RIGHT, 0, 4);
    s_wx_temp = label(s_wx, f_big, C_TEXT, "");
    lv_obj_align(s_wx_temp, LV_ALIGN_TOP_RIGHT, -88, 0);
    s_wx_text = label(s_wx, f_small, C_MUTED, "");
    lv_obj_align(s_wx_text, LV_ALIGN_TOP_RIGHT, -88, 48);
    s_wx_range = label(s_wx, f_small, C_FAINT, "");
    lv_obj_align(s_wx_range, LV_ALIGN_TOP_RIGHT, -88, 72);
    lv_obj_add_flag(s_wx, LV_OBJ_FLAG_HIDDEN);

    // Lower half: a column, so when the load tiles are switched off the
    // now-playing strip moves up into their place.
    lv_obj_t *col = box(p);
    lv_obj_set_size(col, INNER_W, 248);
    lv_obj_set_pos(col, PAD, 216);
    lv_obj_set_flex_flow(col, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_style_pad_row(col, GAP, 0);

    s_home_row = card_row(col, 0, 116);
    for (int i = 0; i < M_COUNT; i++) tile_make(&s_tile[i], s_home_row, i);

    // Now-playing strip: equaliser, title and artist, controls. Tapping the
    // text opens the Music tab.
    s_strip = card(col);
    lv_obj_set_size(s_strip, INNER_W, 116);
    lv_obj_add_flag(s_strip, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(s_strip, tab_cb, LV_EVENT_CLICKED, (void *)(intptr_t)UI_TAB_MUSIC);
    lv_obj_t *eq = box(s_strip);
    eq_make(&s_eq_small, eq, 4, 6, 4, 6, 36);
    lv_obj_align(eq, LV_ALIGN_LEFT_MID, 4, 0);
    s_strip_title = label(s_strip, f_text, C_FAINT, EN.nothing_playing);
    lv_obj_set_width(s_strip_title, 356);
    one_line(s_strip_title, f_text);
    lv_obj_align(s_strip_title, LV_ALIGN_LEFT_MID, 58, 0);
    s_strip_artist = label(s_strip, f_small, C_MUTED, "");
    lv_obj_set_width(s_strip_artist, 356);
    one_line(s_strip_artist, f_small);
    lv_obj_align(s_strip_artist, LV_ALIGN_LEFT_MID, 58, 15);
    lv_obj_add_flag(s_strip_artist, LV_OBJ_FLAG_HIDDEN);
    lv_obj_t *controls = hbox(s_strip, 14);
    lv_obj_set_size(controls, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_align(controls, LV_ALIGN_RIGHT_MID, 0, 0);
    s_strip_play = media_controls(controls, 56, 68, &lv_font_montserrat_24);

    // Setup hint, in the strip's place while there is nothing to put there.
    s_hint = box(col);
    lv_obj_set_size(s_hint, INNER_W, 116);
    lv_obj_set_flex_flow(s_hint, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_hint, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_row(s_hint, 8, 0);
    s_hint_text = label(s_hint, f_text, C_MUTED, EN.hint);
    lv_obj_set_style_text_align(s_hint_text, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_set_style_text_line_space(s_hint_text, 4, 0);
    label(s_hint, f_small, C_FAINT, CONFIG_BUREAU_HOSTNAME ".local");
    lv_obj_add_flag(s_hint, LV_OBJ_FLAG_HIDDEN);
}

static lv_obj_t *net_line(lv_obj_t *parent, const char *symbol, int y)
{
    lv_obj_t *arrow = lv_label_create(parent);
    lv_obj_set_style_text_font(arrow, &lv_font_montserrat_14, 0);
    lv_obj_set_style_text_color(arrow, lv_color_hex(C_FAINT), 0);
    lv_label_set_text(arrow, symbol);
    lv_obj_set_pos(arrow, 0, y + 6);
    lv_obj_t *l = label(parent, f_text, C_TEXT, "--");
    lv_obj_set_pos(l, 22, y);
    return l;
}

static void system_make(lv_obj_t *p)
{
    s_sys_title = label(p, f_title, C_TEXT, EN.system);
    lv_obj_set_pos(s_sys_title, PAD + 2, 16);

    lv_obj_t *row = card_row(p, 62, 204);
    for (int i = 0; i < M_COUNT; i++) gauge_make(&s_gauge[i], row, i);

    lv_obj_t *bottom = card_row(p, 282, 182);

    // History: one line per meter, newest value on the right.
    lv_obj_t *hist = card(bottom);
    lv_obj_set_height(hist, LV_PCT(100));
    lv_obj_set_flex_grow(hist, 3);
    s_chart_title = caption(hist, EN.history);
    lv_obj_t *legend = hbox(hist, 6);
    lv_obj_set_size(legend, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_align(legend, LV_ALIGN_TOP_RIGHT, 0, 0);
    s_chart = lv_chart_create(hist);
    lv_obj_set_size(s_chart, LV_PCT(100), 116);
    lv_obj_align(s_chart, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_chart_set_type(s_chart, LV_CHART_TYPE_LINE);
    lv_chart_set_point_count(s_chart, 60);
    lv_chart_set_range(s_chart, LV_CHART_AXIS_PRIMARY_Y, 0, 100);
    lv_chart_set_div_line_count(s_chart, 3, 0);
    lv_chart_set_update_mode(s_chart, LV_CHART_UPDATE_MODE_SHIFT);
    lv_obj_set_style_bg_opa(s_chart, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_chart, 0, 0);
    lv_obj_set_style_pad_all(s_chart, 0, 0);
    lv_obj_set_style_line_color(s_chart, lv_color_hex(C_EDGE), LV_PART_MAIN);
    lv_obj_set_style_line_width(s_chart, 2, LV_PART_ITEMS);
    lv_obj_set_style_width(s_chart, 0, LV_PART_INDICATOR);  // no dots on the points
    lv_obj_set_style_height(s_chart, 0, LV_PART_INDICATOR);
    for (int i = 0; i < M_COUNT; i++) {
        s_series[i] = lv_chart_add_series(s_chart, lv_color_hex(METER_COLOR[i]), LV_CHART_AXIS_PRIMARY_Y);
        lv_chart_set_all_value(s_chart, s_series[i], LV_CHART_POINT_NONE);
        s_legend[i] = hbox(legend, 6);
        lv_obj_set_size(s_legend[i], LV_SIZE_CONTENT, LV_SIZE_CONTENT);
        lv_obj_set_style_pad_left(s_legend[i], 8, 0);
        dot(s_legend[i], 8, METER_COLOR[i]);
        label(s_legend[i], f_small, C_MUTED, METER_NAME[i]);
    }

    // Network speed and disk use.
    s_side_card = card(bottom);
    lv_obj_set_height(s_side_card, LV_PCT(100));
    lv_obj_set_flex_grow(s_side_card, 2);
    lv_obj_set_flex_flow(s_side_card, LV_FLEX_FLOW_COLUMN);
    lv_obj_set_flex_align(s_side_card, LV_FLEX_ALIGN_SPACE_BETWEEN, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_START);
    s_net_box = box(s_side_card);
    lv_obj_set_size(s_net_box, LV_PCT(100), 86);
    s_net_title = caption(s_net_box, EN.network);
    s_net_down = net_line(s_net_box, LV_SYMBOL_DOWN, 26);
    s_net_up = net_line(s_net_box, LV_SYMBOL_UP, 56);
    s_disk_box = box(s_side_card);
    lv_obj_set_size(s_disk_box, LV_PCT(100), 42);
    s_disk_title = caption(s_disk_box, EN.disk);
    s_disk_text = label(s_disk_box, f_small, C_MUTED, "");
    lv_obj_align(s_disk_text, LV_ALIGN_TOP_RIGHT, 0, 0);
    s_disk_bar = lv_bar_create(s_disk_box);
    lv_obj_set_size(s_disk_bar, LV_PCT(100), 8);
    lv_obj_align(s_disk_bar, LV_ALIGN_BOTTOM_MID, 0, 0);
    bar_style(s_disk_bar, C_CYAN);
}

static void music_make(lv_obj_t *p)
{
    // Left: a big equaliser where album art will go one day.
    lv_obj_t *art = card(p);
    lv_obj_set_size(art, 224, 224);
    lv_obj_set_pos(art, PAD, 36);
    lv_obj_t *eq = box(art);
    eq_make(&s_eq_big, eq, EQ_MAX_BARS, 16, 10, 16, 150);
    lv_obj_align(eq, LV_ALIGN_BOTTOM_MID, 0, -8);
    s_art_eq = eq;
    // The track's cover, when the companion sends one, takes the equaliser's place.
    lv_obj_set_style_pad_all(art, 0, 0);
    s_art_img = lv_image_create(art);
    lv_obj_center(s_art_img);
    lv_obj_add_flag(s_art_img, LV_OBJ_FLAG_HIDDEN);

    // Right: what is playing.
    const int x = PAD + 224 + 28, w = PAGE_W - PAD - x;
    s_np_caption = caption(p, EN.now_playing);
    lv_obj_set_pos(s_np_caption, x, 60);
    s_media_title = label(p, f_big, C_FAINT, EN.nothing_playing);
    lv_obj_set_size(s_media_title, w, lv_font_get_line_height(f_big));
    // A long title scrolls round and round; without animations it ends in "...".
    lv_label_set_long_mode(s_media_title, LV_LABEL_LONG_DOT);  // settings_apply() picks the mode
    lv_obj_set_pos(s_media_title, x, 88);
    s_media_artist = label(p, f_text, C_MUTED, "");
    lv_obj_set_width(s_media_artist, w);
    one_line(s_media_artist, f_text);
    lv_obj_set_pos(s_media_artist, x, 142);

    s_progress_row = hbox(p, 12);
    lv_obj_set_size(s_progress_row, w, 24);
    lv_obj_set_pos(s_progress_row, x, 212);
    s_elapsed = label(s_progress_row, f_small, C_MUTED, "0:00");
    s_progress = lv_bar_create(s_progress_row);
    lv_obj_set_height(s_progress, 8);
    lv_obj_set_flex_grow(s_progress, 1);
    bar_style(s_progress, C_TEXT);
    s_total = label(s_progress_row, f_small, C_MUTED, "0:00");
    lv_obj_add_flag(s_progress_row, LV_OBJ_FLAG_HIDDEN);

    lv_obj_t *controls = hbox(p, 40);
    lv_obj_set_size(controls, INNER_W, 132);
    lv_obj_set_pos(controls, PAD, 308);
    lv_obj_set_flex_align(controls, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    s_media_play = media_controls(controls, 84, 112, &lv_font_montserrat_32);
}

static void shortcuts_make(lv_obj_t *p)
{
    s_sc_title = label(p, f_title, C_TEXT, EN.shortcuts);
    lv_obj_set_pos(s_sc_title, PAD + 2, 16);

    // A 3 x 2 grid of large buttons.
    s_sc_grid = box(p);
    lv_obj_set_size(s_sc_grid, INNER_W, 402);
    lv_obj_set_pos(s_sc_grid, PAD, 62);
    static const int32_t cols[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    static const int32_t rows[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    lv_obj_set_grid_dsc_array(s_sc_grid, cols, rows);
    lv_obj_set_style_pad_gap(s_sc_grid, 14, 0);
    s_sc_empty = label(p, f_text, C_FAINT, EN.no_shortcuts);
    lv_obj_align(s_sc_empty, LV_ALIGN_CENTER, 0, 20);
}

// ---- settings --------------------------------------------------------------------------
// Shows or hides everything according to what the computer can provide
// (capabilities) and what the user switched on (settings).
static void visibility_refresh(void)
{
    static const uint32_t meter_cap[M_COUNT] = {CAP_STATS_CPU, CAP_STATS_RAM, CAP_STATS_GPU};
    for (int i = 0; i < M_COUNT; i++) {
        bool on = s_caps & meter_cap[i];
        set_visible(s_tile[i].card, on);
        set_visible(s_gauge[i].card, on);
        set_visible(s_legend[i], on);
        lv_chart_hide_series(s_chart, s_series[i], !on);
    }
    set_visible(s_home_row, s_set.on[SET_HOME_LOAD] &&
                                (s_caps & (CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU)));
    set_visible(s_strip, s_set.on[SET_HOME_MEDIA] && (s_caps & CAP_MEDIA));
    set_visible(s_net_box, s_caps & CAP_STATS_NET);
    set_visible(s_disk_box, s_caps & CAP_STATS_DISK);
    set_visible(s_side_card, s_caps & (CAP_STATS_NET | CAP_STATS_DISK));

    // Tabs with nothing to show, or switched off, disappear from the rail.
    for (int i = 0; i < UI_TAB_COUNT; i++) set_visible(s_tab_btn[i], tab_available(i));
    tab_select(s_tab, false);
}

// Puts the current settings on screen. Called at start-up and after each change.
static void settings_apply(void)
{
    visibility_refresh();
    weather_refresh();
    transit_refresh();  // which halves are shown, and its animations
    tick_cb(NULL);  // clock format, status dot

    // Animations that run on their own are started or stopped here.
    lv_label_set_long_mode(s_media_title, ANIM ? LV_LABEL_LONG_SCROLL_CIRCULAR : LV_LABEL_LONG_DOT);
    eq_refresh();
    lv_anim_delete(s_wx_icon, anim_translate_y_cb);
    lv_obj_set_style_translate_y(s_wx_icon, 0, 0);
    if (ANIM) {
        // The weather icon floats gently up and down.
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_wx_icon);
        lv_anim_set_exec_cb(&a, anim_translate_y_cb);
        lv_anim_set_values(&a, 0, -5);
        lv_anim_set_duration(&a, 2200);
        lv_anim_set_playback_duration(&a, 2200);
        lv_anim_set_repeat_count(&a, LV_ANIM_REPEAT_INFINITE);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_in_out);
        lv_anim_start(&a);
    }
}

// Tapping anywhere on a row flips its switch, saves, and applies it at once.
static void setting_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    s_set.on[i] = !s_set.on[i];
    if (s_set.on[i]) lv_obj_add_state(s_set_switch[i], LV_STATE_CHECKED);
    else lv_obj_remove_state(s_set_switch[i], LV_STATE_CHECKED);
    settings_save(&s_set);
    settings_apply();
}

static void settings_make(lv_obj_t *p)
{
    s_set_title = label(p, f_title, C_TEXT, EN.settings);
    lv_obj_set_pos(s_set_title, PAD + 2, 16);

    // Three cards of switches. The first holds Home, then Transit; the last
    // Display, then Claude Code.
    enum { HEADING = -2, NONE = -1 };
    static const int8_t cards[3][8] = {
        {SET_HOME_WEATHER, SET_HOME_LOAD, SET_HOME_MEDIA, HEADING, SET_TRANSIT_METRO, SET_TRANSIT_BUSES, NONE, NONE},
        {SET_TAB_SYSTEM, SET_TAB_MUSIC, SET_TAB_SHORTCUTS, SET_TAB_LIGHTS, SET_TAB_SHOPPING, SET_TAB_TRANSIT,
         SET_TAB_AGENDA, SET_TAB_GITHUB},
        {SET_ANIMATIONS, SET_CLOCK_24H, SET_FAHRENHEIT, SET_SLEEP_WITH_PC, SET_NIGHT_OFF, HEADING, SET_TAB_CLAUDE,
         SET_CLAUDE_ALERTS},
    };
    lv_obj_t *row = card_row(p, 62, 352);
    int heading = 3;  // the next of s_set_group to use for a group inside a card
    for (int g = 0; g < 3; g++) {
        lv_obj_t *c = card(row);
        lv_obj_set_height(c, LV_PCT(100));
        lv_obj_set_flex_grow(c, 1);
        lv_obj_set_style_pad_hor(c, 14, 0);
        s_set_group[g] = caption(c, EN.groups[g]);
        int y = 30;
        for (int k = 0; k < 8; k++) {
            int i = cards[g][k];
            if (i == NONE) continue;
            if (i == HEADING) {
                s_set_group[heading] = caption(c, EN.groups[heading]);
                lv_obj_set_pos(s_set_group[heading], 0, y + 6);
                heading++;
                y += 32;
                continue;
            }
            lv_obj_t *line = box(c);
            lv_obj_set_size(line, LV_PCT(100), 36);
            lv_obj_set_pos(line, 0, y);
            y += 36;
            lv_obj_add_flag(line, LV_OBJ_FLAG_CLICKABLE);
            lv_obj_add_event_cb(line, setting_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);
            s_set_name[i] = label(line, f_small, C_TEXT, EN.names[i]);
            lv_obj_align(s_set_name[i], LV_ALIGN_LEFT_MID, 0, 0);

            // The switch only shows the state; the whole row takes the tap.
            lv_obj_t *sw = lv_switch_create(line);
            lv_obj_set_size(sw, 46, 26);
            lv_obj_align(sw, LV_ALIGN_RIGHT_MID, 0, 0);
            lv_obj_remove_flag(sw, LV_OBJ_FLAG_CLICKABLE);
            lv_obj_set_style_bg_color(sw, lv_color_hex(C_TRACK), LV_PART_MAIN);
            lv_obj_set_style_bg_color(sw, lv_color_hex(C_ACCENT), LV_PART_INDICATOR | LV_STATE_CHECKED);
            lv_obj_set_style_bg_color(sw, lv_color_hex(C_TEXT), LV_PART_KNOB);
            lv_obj_set_style_shadow_width(sw, 0, LV_PART_KNOB);
            if (s_set.on[i]) lv_obj_add_state(sw, LV_STATE_CHECKED);
            s_set_switch[i] = sw;
        }
    }

    s_set_note = label(p, f_small, C_MUTED, EN.settings_note);
    lv_obj_set_width(s_set_note, INNER_W - 8);
    lv_obj_set_pos(s_set_note, PAD + 4, 422);
}

// ---- public API ------------------------------------------------------------------------
void ui_init(void)
{
    settings_load(&s_set);

    f_clock = ttf(inter_semi_start, inter_semi_end, 96);
    f_big = ttf(inter_semi_start, inter_semi_end, 40);
    f_title = ttf(inter_semi_start, inter_semi_end, 26);
    f_text = ttf(inter_med_start, inter_med_end, 22);
    f_small = ttf(inter_med_start, inter_med_end, 18);
    f_tiny = ttf(inter_med_start, inter_med_end, 13);

    lv_obj_t *scr = lv_screen_active();
    lv_obj_set_style_bg_color(scr, lv_color_hex(C_BG), 0);
    lv_obj_remove_flag(scr, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_add_event_cb(scr, gesture_cb, LV_EVENT_GESTURE, NULL);

    for (int i = 0; i < UI_TAB_COUNT; i++) s_pages[i] = page_make(scr);
    home_make(s_pages[UI_TAB_HOME]);
    system_make(s_pages[UI_TAB_SYSTEM]);
    music_make(s_pages[UI_TAB_MUSIC]);
    shortcuts_make(s_pages[UI_TAB_SHORTCUTS]);
    shopping_make(s_pages[UI_TAB_SHOPPING]);
    transit_make(s_pages[UI_TAB_TRANSIT]);
    lights_make(s_pages[UI_TAB_LIGHTS]);
    github_make(s_pages[UI_TAB_GITHUB]);
    agenda_make(s_pages[UI_TAB_AGENDA]);
    claude_make(s_pages[UI_TAB_CLAUDE]);
    settings_make(s_pages[UI_TAB_SETTINGS]);
    rail_make(scr);  // last, so it stays on top of a page sliding in
    banner_make();   // on the top layer, over every page

    // Until a companion says what it supports, show the basics.
    s_caps = CAP_STATS_CPU | CAP_STATS_RAM;
    settings_apply();

    lv_timer_create(tick_cb, 1000, NULL);

    // Screen sleep: an invisible sheet over everything while the screen is off,
    // so the touch that wakes it doesn't also press whatever is underneath.
    s_wake_catcher = box(lv_layer_top());
    lv_obj_set_size(s_wake_catcher, SCREEN_W, SCREEN_H);
    lv_obj_add_flag(s_wake_catcher, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    s_offline_since = lv_tick_get();
    lv_timer_create(sleep_cb, 250, NULL);
}

void ui_set_capabilities(uint32_t caps)
{
    s_caps = caps;
    visibility_refresh();
}

void ui_set_stats(const ui_stats_t *s)
{
    const float pct[M_COUNT] = {s->cpu_load, s->ram_pct, s->gpu_load};
    for (int i = 0; i < M_COUNT; i++) {
        meter_set(&s_tile[i], pct[i]);
        meter_set(&s_gauge[i], pct[i]);
        lv_chart_set_next_value(s_chart, s_series[i],
                                pct[i] < 0 ? LV_CHART_POINT_NONE : (int32_t)(pct[i] + 0.5f));
    }

    // Detail line under each gauge: temperature and/or memory in use.
    if (s->cpu_load >= 0 && s->cpu_temp >= 0) {
        lv_label_set_text_fmt(s_gauge[M_CPU].sub, "%d %s", degrees(s->cpu_temp), TEMP_UNIT);
    }
    if (s->ram_pct >= 0 && s->ram_total_mb > 0) {
        lv_label_set_text_fmt(s_gauge[M_RAM].sub, "%.1f / %d %s", s->ram_used_mb / 1024.0f,
                              (s->ram_total_mb + 512) / 1024, STR->gb);
    }
    if (s->gpu_load >= 0 && s->vram_total_mb > 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_gauge[M_GPU].sub, "%d° · %.1f/%d %s", degrees(s->gpu_temp),
                              s->vram_used_mb / 1024.0f, (s->vram_total_mb + 512) / 1024, STR->gb);
    } else if (s->gpu_load >= 0 && s->vram_total_mb > 0) {
        lv_label_set_text_fmt(s_gauge[M_GPU].sub, "%.1f / %d %s", s->vram_used_mb / 1024.0f,
                              (s->vram_total_mb + 512) / 1024, STR->gb);
    } else if (s->gpu_load >= 0 && s->gpu_temp >= 0) {
        lv_label_set_text_fmt(s_gauge[M_GPU].sub, "%d %s", degrees(s->gpu_temp), TEMP_UNIT);
    }

    rate_text(s_net_down, s->net_down_kbps);
    rate_text(s_net_up, s->net_up_kbps);
    if (s->disk_total_gb > 0) {
        lv_label_set_text_fmt(s_disk_text, "%d / %d %s", (int)(s->disk_used_gb + 0.5f),
                              (int)(s->disk_total_gb + 0.5f), STR->gb);
        lv_bar_set_value(s_disk_bar, (int)(100.0f * s->disk_used_gb / s->disk_total_gb), LV_ANIM_ON);
    }
}

void ui_set_media(const ui_media_t *m)
{
    s_has_track = m && m->title && *m->title;
    bool has_artist = s_has_track && m->artist && *m->artist;
    const char *title = s_has_track ? m->title : STR->nothing_playing;
    uint32_t color = s_has_track ? C_TEXT : C_FAINT;

    // Only touch the labels when the text changes, so a scrolling title
    // doesn't jump back to the start every second.
    if (strcmp(lv_label_get_text(s_media_title), title) != 0) {
        lv_label_set_text(s_media_title, title);
        lv_label_set_text(s_strip_title, title);
    }
    lv_obj_set_style_text_color(s_media_title, lv_color_hex(color), 0);
    lv_obj_set_style_text_color(s_strip_title, lv_color_hex(color), 0);
    lv_label_set_text(s_media_artist, has_artist ? m->artist : "");
    lv_label_set_text(s_strip_artist, has_artist ? m->artist : "");
    set_visible(s_strip_artist, has_artist);
    // On the Home strip the title is centred alone, or moves up to make room.
    lv_obj_align(s_strip_title, LV_ALIGN_LEFT_MID, 58, has_artist ? -13 : 0);

    s_pos_s = s_has_track ? m->position_s : 0;
    s_dur_s = s_has_track ? m->duration_s : 0;
    s_playing = m && m->playing;
    lv_label_set_text(s_media_play, s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
    lv_label_set_text(s_strip_play, s_playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
    progress_refresh();
    eq_refresh();
}

void ui_set_shortcuts(const ui_shortcut_t *items, int n)
{
    lv_obj_clean(s_sc_grid);
    if (n > UI_MAX_SHORTCUTS) n = UI_MAX_SHORTCUTS;
    set_visible(s_sc_empty, n <= 0);
    for (int i = 0; i < n; i++) {
        s_shortcuts[i] = items[i];  // static copy: the button keeps a pointer to the id
        uint32_t color = PALETTE[i % (sizeof(PALETTE) / sizeof(PALETTE[0]))];

        lv_obj_t *b = lv_button_create(s_sc_grid);
        lv_obj_set_grid_cell(b, LV_GRID_ALIGN_STRETCH, i % 3, 1, LV_GRID_ALIGN_STRETCH, i / 3, 1);
        lv_obj_set_style_radius(b, 20, 0);
        lv_obj_set_style_pad_all(b, 8, 0);
        lv_obj_set_style_border_color(b, lv_color_hex(C_EDGE), 0);
        lv_obj_set_style_border_width(b, 1, 0);
        button_style(b, C_CARD, C_PRESS);
        // Flashes in its own colour when tapped.
        lv_obj_set_style_bg_color(b, tint(color, C_CARD, 45), LV_STATE_PRESSED);
        lv_obj_set_flex_flow(b, LV_FLEX_FLOW_COLUMN);
        lv_obj_set_flex_align(b, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        lv_obj_set_style_pad_row(b, 14, 0);
        lv_obj_add_event_cb(b, shortcut_cb, LV_EVENT_CLICKED, s_shortcuts[i].id);

        // A coloured badge with the label's first letter stands in for an icon.
        char initial[5] = {0};
        const char *text = s_shortcuts[i].label;
        int len = 1;
        while (len < 4 && ((unsigned char)text[len] & 0xC0) == 0x80) len++;  // whole UTF-8 character
        memcpy(initial, text, text[0] ? len : 0);
        if (initial[0] >= 'a' && initial[0] <= 'z') initial[0] -= 'a' - 'A';
        lv_obj_t *badge = lv_obj_create(b);
        lv_obj_set_size(badge, 72, 72);
        lv_obj_set_style_radius(badge, LV_RADIUS_CIRCLE, 0);
        lv_obj_set_style_border_width(badge, 0, 0);
        lv_obj_set_style_bg_color(badge, tint(color, C_CARD, 22), 0);
        lv_obj_remove_flag(badge, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        lv_obj_center(label(badge, f_big, color, initial));

        lv_obj_t *l = label(b, f_text, C_TEXT, text);
        lv_obj_set_width(l, LV_PCT(100));
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        one_line(l, f_text);
    }
}

void ui_set_weather(const ui_weather_t *w)
{
    if (w) s_weather = *w;
    else s_weather.valid = false;
    weather_refresh();
}

void ui_set_lang_fr(bool fr)
{
    if (fr == s_fr) return;
    s_fr = fr;
    refresh_static_text();
    tick_cb(NULL);
}

void ui_set_countdowns(const ui_countdown_t *events, int n)
{
    if (n > UI_MAX_COUNTDOWNS) n = UI_MAX_COUNTDOWNS;
    if (!events) n = 0;
    s_n_countdowns = n;
    for (int i = 0; i < n; i++) s_countdowns[i] = events[i];
    agenda_refresh();
}

void ui_set_sites(const ui_site_t *sites, int n)
{
    if (n > UI_MAX_SITES) n = UI_MAX_SITES;
    if (!sites) n = 0;
    s_n_sites = n;
    for (int i = 0; i < n; i++) s_sites[i] = sites[i];
    agenda_refresh();
    tab_colors();
}

void ui_set_album_art(const uint8_t *rgb565, int w, int h)
{
    uint8_t *old = s_art_px;
    size_t bytes = (size_t)w * h * 2;
    uint8_t *copy = rgb565 && w > 0 && h > 0 ? lv_malloc(bytes) : NULL;
    if (copy) {
        memcpy(copy, rgb565, bytes);
        memset(&s_art_dsc, 0, sizeof(s_art_dsc));
        s_art_dsc.header.magic = LV_IMAGE_HEADER_MAGIC;
        s_art_dsc.header.cf = LV_COLOR_FORMAT_RGB565;
        s_art_dsc.header.w = w;
        s_art_dsc.header.h = h;
        s_art_dsc.header.stride = w * 2;
        s_art_dsc.data_size = bytes;
        s_art_dsc.data = copy;
        lv_image_cache_drop(&s_art_dsc);  // same address as the last cover: forget the old one
        lv_image_set_src(s_art_img, &s_art_dsc);
    }
    s_art_px = copy;
    set_visible(s_art_img, copy != NULL);
    set_visible(s_art_eq, copy == NULL);
    if (old) lv_free(old);
    eq_refresh();
}

void ui_show_update(int percent)
{
    if (!s_update) {
        // Built on first use: a plain sheet over everything.
        s_update = box(lv_layer_top());
        lv_obj_set_size(s_update, SCREEN_W, SCREEN_H);
        lv_obj_set_style_bg_color(s_update, lv_color_hex(C_BG), 0);
        lv_obj_set_style_bg_opa(s_update, LV_OPA_COVER, 0);
        lv_obj_add_flag(s_update, LV_OBJ_FLAG_CLICKABLE);  // nothing underneath can be pressed
        s_update_text = label(s_update, f_title, C_TEXT, "");
        lv_obj_align(s_update_text, LV_ALIGN_CENTER, 0, -24);
        s_update_bar = lv_bar_create(s_update);
        lv_obj_set_size(s_update_bar, 420, 10);
        lv_obj_align(s_update_bar, LV_ALIGN_CENTER, 0, 24);
        bar_style(s_update_bar, C_ACCENT);
    }
    set_visible(s_update, percent >= 0);
    if (percent < 0) return;
    if (percent > 100) percent = 100;
    lv_label_set_text_fmt(s_update_text, "%s  %d %%", STR->updating, percent);
    lv_bar_set_value(s_update_bar, percent, LV_ANIM_OFF);
}

void ui_set_github(const ui_github_t *g)
{
    if (g) s_github = *g;
    else memset(&s_github, 0, sizeof(s_github));
    github_refresh();
}

void ui_set_lights(const ui_light_t *lights, int n)
{
    if (n > UI_MAX_LIGHTS) n = UI_MAX_LIGHTS;
    if (!lights) n = 0;
    s_n_lights = n;
    for (int i = 0; i < n; i++) s_lights[i] = lights[i];
    lights_refresh();
}

void ui_set_transit(const ui_transit_t *t)
{
    if (t) s_transit = *t;
    else memset(&s_transit, 0, sizeof(s_transit));
    transit_refresh();
}

void ui_set_claude(const ui_claude_t *c)
{
    static const ui_claude_t none = {.session_pct = -1, .week_pct = -1, .session_reset_min = -1,
                                     .week_reset_min = -1};
    if (!c) c = &none;
    // A session that wasn't waiting before brings the banner back, and wakes
    // the screen (not at night).
    bool fresh = false;
    for (int i = 0; i < c->n_waiting && i < UI_CLAUDE_WAITING; i++) {
        bool known = false;
        for (int j = 0; j < s_claude.n_waiting; j++) {
            known |= strcmp(c->waiting[i].project, s_claude.waiting[j].project) == 0 &&
                     c->waiting[i].reason == s_claude.waiting[j].reason;
        }
        fresh |= !known;
    }
    s_claude = *c;
    if (s_claude.n_waiting > UI_CLAUDE_WAITING) s_claude.n_waiting = UI_CLAUDE_WAITING;
    if (fresh) {
        s_cl_dismissed = s_tab == UI_TAB_CLAUDE;
        if (s_set.on[SET_CLAUDE_ALERTS] && !(s_set.on[SET_NIGHT_OFF] && night_now())) {
            lv_display_trigger_activity(NULL);
        }
    }
    claude_refresh();
    tab_colors();
    banner_refresh();
}

void ui_shopping_changed(void)
{
    shop_rebuild();
}

void ui_show_tab(int tab)
{
    tab_select(tab, true);
}
