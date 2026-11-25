// Settings: theme, then switches grouped in cards. Saved on the board, so they
// survive a restart and do not depend on the computer. Scrolls vertically.
#include "ui_internal.h"

#define COL_W ((UI_BODY_W - 10 - UI_GAP) / 2)
#define ROW_H 52

static lv_obj_t *s_switch[SET_COUNT];

static const char *name_of(int i)
{
    switch (i) {
    case SET_HOME_WEATHER: return TR("Weather", "Météo");
    case SET_HOME_LOAD: return TR("PC load", "Charge du PC");
    case SET_HOME_MEDIA: return TR("Now playing", "Lecture en cours");
    case SET_TAB_SYSTEM: return TR("System", "Système");
    case SET_TAB_MUSIC: return TR("Music", "Musique");
    case SET_TAB_SHORTCUTS: return TR("Shortcuts", "Raccourcis");
    case SET_ANIMATIONS: return TR("Animations", "Animations");
    case SET_CLOCK_24H: return TR("24-hour clock", "Format 24 h");
    case SET_FAHRENHEIT: return TR("Fahrenheit", "Fahrenheit");
    case SET_TAB_SHOPPING: return TR("Shopping", "Courses");
    case SET_TAB_TRANSIT: return TR("Transit", "Transport");
    case SET_TRANSIT_METRO: return TR("Metro lines", "Lignes de métro");
    case SET_TRANSIT_BUSES: return TR("Next buses", "Prochains bus");
    case SET_TAB_LIGHTS: return TR("Lights", "Lumières");
    case SET_TAB_GITHUB: return "GitHub";
    case SET_TAB_AGENDA: return TR("Agenda", "Agenda");
    case SET_SLEEP_WITH_PC: return TR("Sleep with PC", "Veille avec le PC");
    case SET_NIGHT_OFF: return TR("Off at night", "Éteint la nuit");
    default: return "";
    }
}

// Tapping anywhere on a row flips its switch, saves, and applies it at once.
static void row_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    g_ui.set.on[i] = !g_ui.set.on[i];
    ui_toggle_set(s_switch[i], g_ui.set.on[i]);
    ui_settings_changed();
}

static void theme_cb(lv_event_t *e)
{
    ui_settings_set_theme((int)(intptr_t)lv_event_get_user_data(e));
}

static lv_obj_t *group(lv_obj_t *col, const char *title)
{
    lv_obj_t *c = ui_card(col);
    lv_obj_set_size(c, LV_PCT(100), LV_SIZE_CONTENT);
    lv_obj_set_style_pad_hor(c, UI_SP_S, 0);
    lv_obj_set_style_pad_ver(c, UI_SP_M, 0);
    lv_obj_set_flex_flow(c, LV_FLEX_FLOW_COLUMN);
    lv_obj_t *t = ui_section(c, title, TK.text2);
    lv_obj_set_style_margin_left(t, UI_SP_M, 0);
    lv_obj_set_style_margin_bottom(t, UI_SP_XS, 0);
    return c;
}

static void row(lv_obj_t *card, int i)
{
    lv_obj_t *r = ui_list_row(card, name_of(i), row_cb, (void *)(intptr_t)i);
    lv_obj_set_height(r, ROW_H);
    s_switch[i] = ui_toggle(r, g_ui.set.on[i]);
    lv_obj_align(s_switch[i], LV_ALIGN_RIGHT_MID, 0, 0);
}

static lv_obj_t *column(lv_obj_t *parent)
{
    lv_obj_t *c = ui_vbox(parent, UI_GAP);
    lv_obj_set_width(c, COL_W);
    return c;
}

static void build(lv_obj_t *body)
{
    lv_obj_t *scroll = ui_box(body);
    lv_obj_set_size(scroll, LV_PCT(100), LV_PCT(100));
    lv_obj_add_flag(scroll, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_scroll_dir(scroll, LV_DIR_VER);
    // A visible scroll bar says there is more below.
    lv_obj_set_scrollbar_mode(scroll, LV_SCROLLBAR_MODE_ON);
    lv_obj_set_style_width(scroll, 4, LV_PART_SCROLLBAR);
    lv_obj_set_style_radius(scroll, 2, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_opa(scroll, LV_OPA_COVER, LV_PART_SCROLLBAR);
    lv_obj_set_style_bg_color(scroll, UI_HEX(TK.text3), LV_PART_SCROLLBAR);
    lv_obj_set_style_pad_right(scroll, 10, 0);
    lv_obj_set_flex_flow(scroll, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_style_pad_column(scroll, UI_GAP, 0);
    lv_obj_set_style_pad_row(scroll, UI_GAP, 0);

    lv_obj_t *left = column(scroll), *right = column(scroll);

    lv_obj_t *look = group(left, TR("APPEARANCE", "APPARENCE"));
    lv_obj_t *seg_box = ui_box(look);
    lv_obj_set_size(seg_box, LV_PCT(100), UI_TAP + 8);
    lv_obj_set_style_pad_hor(seg_box, UI_SP_S, 0);
    lv_obj_set_style_pad_top(seg_box, UI_SP_XS, 0);
    static const char *const THEMES[UI_THEME_COUNT] = {"Midnight", "Aurora", "Frost"};
    ui_segmented(seg_box, THEMES, UI_THEME_COUNT, ui_settings_theme(), theme_cb);
    row(look, SET_ANIMATIONS);
    row(look, SET_CLOCK_24H);
    row(look, SET_FAHRENHEIT);

    lv_obj_t *home = group(left, TR("HOME", "ACCUEIL"));
    row(home, SET_HOME_WEATHER);
    row(home, SET_HOME_LOAD);
    row(home, SET_HOME_MEDIA);

    lv_obj_t *screen = group(left, TR("SCREEN", "ÉCRAN"));
    row(screen, SET_SLEEP_WITH_PC);
    row(screen, SET_NIGHT_OFF);

    lv_obj_t *apps = group(right, TR("APPS", "APPS"));
    static const int APPS[] = {SET_TAB_SYSTEM, SET_TAB_MUSIC, SET_TAB_SHORTCUTS, SET_TAB_LIGHTS,
                               SET_TAB_SHOPPING, SET_TAB_TRANSIT, SET_TAB_AGENDA, SET_TAB_GITHUB};
    for (size_t k = 0; k < sizeof(APPS) / sizeof(APPS[0]); k++) row(apps, APPS[k]);

    lv_obj_t *transit = group(right, TR("TRANSIT", "TRANSPORT"));
    row(transit, SET_TRANSIT_METRO);
    row(transit, SET_TRANSIT_BUSES);

    lv_obj_t *note = ui_label(scroll, FT.caption, TK.text3,
                              TR("Language and shortcuts are set in the Bureau app on your computer.",
                                 "La langue et les raccourcis se règlent dans l'application Bureau sur votre ordinateur."));
    lv_obj_set_width(note, LV_PCT(100));
    lv_obj_set_style_pad_hor(note, UI_SP_S, 0);
    lv_obj_set_style_pad_bottom(note, UI_SP_L, 0);
}

static void event(int ev)
{
    if (ev != UI_EV_LAYOUT) return;
    for (int i = 0; i < SET_COUNT; i++) {
        if (s_switch[i]) ui_toggle_set(s_switch[i], g_ui.set.on[i]);
    }
}

const ui_page_t ui_page_settings = {
    .name_en = "Settings", .name_fr = "Réglages", .glyph = UI_GLYPH_GEAR, .identity = UI_ID_SETTINGS,
    .build = build, .event = event,
};
