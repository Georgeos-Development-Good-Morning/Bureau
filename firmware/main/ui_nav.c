// Navigation: the page registry, the frame around app pages (header with a
// back button), Home's floating dock, the "All apps" sheet, page transitions
// and left / right swipes between the dock's apps.
#include <string.h>

#include "shopping.h"
#include "ui_internal.h"
#include "ui_setup.h"

static const ui_page_t *const PAGES[UI_TAB_COUNT] = {
    [UI_TAB_HOME] = &ui_page_home,           [UI_TAB_SYSTEM] = &ui_page_system,
    [UI_TAB_MUSIC] = &ui_page_music,         [UI_TAB_SHORTCUTS] = &ui_page_shortcuts,
    [UI_TAB_LIGHTS] = &ui_page_lights,       [UI_TAB_SHOPPING] = &ui_page_shopping,
    [UI_TAB_TRANSIT] = &ui_page_transit,     [UI_TAB_AGENDA] = &ui_page_agenda,
    [UI_TAB_GITHUB] = &ui_page_github,       [UI_TAB_CLAUDE] = &ui_page_claude,
    [UI_TAB_WEATHER] = &ui_page_weather,     [UI_TAB_SETTINGS] = &ui_page_settings,
};

// The dock: Home, then the first three available apps by dock_rank, then "All apps".
#define DOCK_APPS 3
#define DOCK_BTN  52
#define DOCK_GAP  10
#define DOCK_PAD  6

static lv_obj_t *s_root[UI_TAB_COUNT], *s_title[UI_TAB_COUNT], *s_actions[UI_TAB_COUNT];
static lv_obj_t *s_dock, *s_dock_btn[DOCK_APPS + 2], *s_dock_badge[DOCK_APPS + 2], *s_dock_icon[DOCK_APPS + 2];
static lv_obj_t *s_dock_playing;  // a small dot under Music's button while something plays
static int s_dock_tab[DOCK_APPS + 2];  // tab per dock button; -1 = "All apps"
static int s_dock_held;                // the one under the finger as it went down
static lv_obj_t *s_sheet, *s_panel, *s_app[UI_TAB_COUNT], *s_app_badge[UI_TAB_COUNT], *s_app_line[UI_TAB_COUNT];
static int s_tab;
static bool s_sheet_open;
static bool s_ready[UI_TAB_COUNT];  // built (and done building): it gets `event` calls
static uint32_t s_seen[UI_TAB_COUNT];  // when each built page was last on screen (LVGL's clock)
static lv_obj_t *s_scr;

// ---- registry ---------------------------------------------------------------------------
bool ui_tab_available(int tab)
{
    if (tab < 0 || tab >= UI_TAB_COUNT) return false;
    const ui_page_t *pg = PAGES[tab];
    if (pg->setting != UI_PAGE_NO_SWITCH && !g_ui.set.on[pg->setting]) return false;
    if (pg->caps && !(g_ui.caps & pg->caps)) return false;
    return !pg->available || pg->available();
}

bool ui_tab_needs_pc(int tab) { return tab >= 0 && tab < UI_TAB_COUNT && PAGES[tab]->caps != 0; }

const char *ui_tab_name_for_setting(int setting)
{
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (PAGES[i]->setting == setting) return PAGES[i]->name;
    }
    return NULL;
}

const char *ui_tab_key(int tab) { return tab >= 0 && tab < UI_TAB_COUNT ? PAGES[tab]->key : ""; }

int ui_tab_by_key(const char *key)
{
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (key && strcmp(key, PAGES[i]->key) == 0) return i;
    }
    return -1;
}

// The pages that may take a place in the dock, best first (two with the same rank: the
// lower tab first, so neither is lost). Returns how many.
static int dock_order(int *tabs)
{
    int n = 0;
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (PAGES[i]->dock_rank <= 0) continue;
        int k = n++;
        for (; k > 0 && PAGES[tabs[k - 1]]->dock_rank > PAGES[i]->dock_rank; k--) tabs[k] = tabs[k - 1];
        tabs[k] = i;
    }
    return n;
}

const char *ui_tab_name(int tab)
{
    if (tab < 0 || tab >= UI_TAB_COUNT) return "";
    return PAGES[tab]->name;
}

int ui_nav_tab(void) { return s_tab; }

static void dock_media(void);
static void sheet_lines(void);

void ui_nav_broadcast(int ev)
{
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (PAGES[i]->model) PAGES[i]->model(ev);
        if (s_ready[i] && PAGES[i]->event) PAGES[i]->event(ev);
    }
    ui_ambient_event(ev);
    ui_setup_event(ev);
    ui_selftest_event(ev);
    ui_needs_you_event(ev);
    if (s_sheet_open && ev != UI_EV_ACCENT && ev != UI_EV_ART && ev != UI_EV_DESTROY) sheet_lines();
    if (ev == UI_EV_MEDIA || ev == UI_EV_ACCENT) dock_media();
    if (ev == UI_EV_DESTROY) {
        // Every object is about to go: no page gets events until it is built again.
        s_dock = s_dock_playing = s_sheet = NULL;
        memset(s_ready, 0, sizeof(s_ready));
        memset(s_root, 0, sizeof(s_root));
    }
}

lv_obj_t *ui_nav_header_actions(int tab) { return tab >= 0 && tab < UI_TAB_COUNT ? s_actions[tab] : NULL; }
bool ui_nav_built(int tab) { return tab >= 0 && tab < UI_TAB_COUNT && s_ready[tab]; }
lv_obj_t *ui_nav_root(int tab) { return ui_nav_built(tab) ? s_root[tab] : NULL; }
lv_obj_t *ui_nav_header_title(int tab) { return tab >= 0 && tab < UI_TAB_COUNT ? s_title[tab] : NULL; }

// ---- showing a page -----------------------------------------------------------------------
static int dock_index(int tab)
{
    for (int i = 0; i < DOCK_APPS + 1; i++) {
        if (s_dock_tab[i] == tab) return i;
    }
    return -1;
}

void ui_nav_show(int tab)
{
    if (!ui_tab_available(tab)) tab = UI_TAB_HOME;
    ui_nav_ensure(tab);
    if (!s_ready[tab]) tab = UI_TAB_HOME;  // nothing to build on (not expected)
    int old = s_tab;
    bool was_shown = s_root[tab] && !lv_obj_has_flag(s_root[tab], LV_OBJ_FLAG_HIDDEN);
    if (tab != UI_TAB_HOME || old != UI_TAB_HOME) ui_nav_launcher(false);
    s_tab = tab;
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (!s_root[i]) continue;
        lv_anim_delete(s_root[i], ui_anim_translate_x_cb);
        lv_obj_set_style_translate_x(s_root[i], 0, 0);
        ui_show(s_root[i], i == tab);
    }
    if (old != tab && s_ready[old] && PAGES[old]->event) PAGES[old]->event(UI_EV_HIDE);
    if (!was_shown && PAGES[tab]->event) PAGES[tab]->event(UI_EV_SHOW);
    // No slide: moving the whole page redraws all 800x480 pixels in software every frame, which
    // only managed a few frames in 240 ms on the board and looked choppy (2026-11-27). An instant
    // switch looks crisp.
}

void ui_open_tab_cb(lv_event_t *e)
{
    // A swipe that started on a tile is not a tap on it.
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;
    ui_nav_show((int)(intptr_t)lv_event_get_user_data(e));
}

// Left / right moves along the dock's apps (Home first). From a page that is
// not in the dock, a swipe to the right goes back Home. Up on Home opens the
// sheet; down closes it.
static void gesture_cb(lv_event_t *e)
{
    (void)e;
    lv_indev_t *in = lv_indev_active();
    lv_dir_t dir = lv_indev_get_gesture_dir(in);
    if (s_sheet_open) {
        if (dir == LV_DIR_BOTTOM) ui_nav_launcher(false);
        lv_indev_wait_release(in);
        return;
    }
    if (dir == LV_DIR_TOP && s_tab == UI_TAB_HOME) {
        ui_nav_launcher(true);
        lv_indev_wait_release(in);
        return;
    }
    if (dir != LV_DIR_LEFT && dir != LV_DIR_RIGHT) return;
    int i = dock_index(s_tab);
    int step = dir == LV_DIR_LEFT ? 1 : -1;
    if (i < 0) {
        if (step < 0) ui_nav_show(UI_TAB_HOME);
    } else {
        int j = i + step;
        if (j >= 0 && j < DOCK_APPS + 1 && s_dock_tab[j] >= 0) ui_nav_show(s_dock_tab[j]);
    }
    lv_indev_wait_release(in);  // the swipe must not also tap what it started on
}

// ---- frame ---------------------------------------------------------------------------------
static void back_cb(lv_event_t *e)
{
    (void)e;
    if (s_tab >= 0 && s_tab < UI_TAB_COUNT && PAGES[s_tab]->back && PAGES[s_tab]->back()) return;
    ui_nav_show(UI_TAB_HOME);
}

static lv_obj_t *page_frame(lv_obj_t *scr, int tab)
{
    lv_obj_t *root = ui_box(scr);
    lv_obj_set_size(root, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_add_flag(root, LV_OBJ_FLAG_HIDDEN);
    s_root[tab] = root;
    if (tab == UI_TAB_HOME) return root;

    // Header: back to Home, the page's name, then the page's own actions on the right.
    lv_obj_t *back = ui_icon_btn(root, LV_SYMBOL_LEFT, UI_TAP, UI_BTN_SECONDARY, back_cb, NULL);
    lv_obj_set_pos(back, UI_MARGIN, (UI_HEADER_H - UI_TAP) / 2);
    lv_obj_set_ext_click_area(back, 8);
    lv_obj_set_style_bg_color(back, UI_HEX(TK.surface), 0);
    lv_obj_t *icon = ui_icon(root, PAGES[tab]->glyph, 26, TK.id[PAGES[tab]->identity]);
    lv_obj_set_pos(icon, UI_MARGIN + UI_TAP + 16, (UI_HEADER_H - 26) / 2);
    s_title[tab] = ui_label(root, FT.title, TK.text, ui_tab_name(tab));
    lv_obj_align(s_title[tab], LV_ALIGN_TOP_LEFT, UI_MARGIN + UI_TAP + 16 + 26 + 12,
                 (UI_HEADER_H - lv_font_get_line_height(FT.title)) / 2);
    s_actions[tab] = ui_hbox(root, UI_SP_M);
    lv_obj_align(s_actions[tab], LV_ALIGN_TOP_RIGHT, -UI_MARGIN, 0);
    lv_obj_set_height(s_actions[tab], UI_HEADER_H);

    lv_obj_t *body = ui_box(root);
    lv_obj_set_pos(body, UI_BODY_X, UI_BODY_Y);
    lv_obj_set_size(body, UI_BODY_W, UI_BODY_H);
    return body;
}

// ---- dock ----------------------------------------------------------------------------------
// The "All apps" glyph: four rounded squares.
static void grid_glyph(lv_obj_t *parent, uint32_t color)
{
    lv_obj_t *g = ui_box(parent);
    lv_obj_set_size(g, 20, 20);
    lv_obj_center(g);
    for (int k = 0; k < 4; k++) ui_rect(g, (k % 2) * 12, (k / 2) * 12, 8, 8, color, 3);
}

// A button opens the app it showed when the finger went down: the dock refills when the computer
// comes, goes or offers something else.
static void dock_down_cb(lv_event_t *e) { s_dock_held = s_dock_tab[(int)(intptr_t)lv_event_get_user_data(e)]; }

static void dock_cb(lv_event_t *e)
{
    (void)e;
    if (s_dock_held < 0) ui_nav_launcher(!s_sheet_open);
    else ui_nav_show(s_dock_held);
}

static lv_obj_t *badge(lv_obj_t *parent, int size)
{
    lv_obj_t *b = ui_dot(parent, size, TK.hot);
    lv_obj_set_style_border_width(b, 3, 0);
    lv_obj_set_style_border_color(b, UI_HEX(TK.surface), 0);
    lv_obj_add_flag(b, LV_OBJ_FLAG_HIDDEN | LV_OBJ_FLAG_IGNORE_LAYOUT);
    lv_obj_align(b, LV_ALIGN_TOP_RIGHT, 2, -2);
    return b;
}

static void dock_build(lv_obj_t *home)
{
    int n = DOCK_APPS + 2;
    int w = n * DOCK_BTN + (n - 1) * DOCK_GAP + 2 * DOCK_PAD;
    s_dock = ui_rect(home, (UI_SCREEN_W - w) / 2, UI_HOME_DOCK_Y, w, DOCK_BTN + 2 * DOCK_PAD, TK.surface, UI_R_FULL);
    for (int i = 0; i < n; i++) {
        lv_obj_t *b = ui_box(s_dock);
        lv_obj_set_size(b, DOCK_BTN, DOCK_BTN);
        lv_obj_set_pos(b, DOCK_PAD + i * (DOCK_BTN + DOCK_GAP), DOCK_PAD);
        lv_obj_set_style_radius(b, UI_R_FULL, 0);
        lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_set_ext_click_area(b, DOCK_GAP / 2);
        lv_obj_add_event_cb(b, dock_down_cb, LV_EVENT_PRESSED, (void *)(intptr_t)i);
        lv_obj_add_event_cb(b, dock_cb, LV_EVENT_CLICKED, NULL);
        s_dock_btn[i] = b;
        s_dock_tab[i] = i == 0 ? UI_TAB_HOME : i == n - 1 ? -1 : UI_TAB_SETTINGS;
    }
    s_dock_playing = ui_dot(s_dock, 6, TK.id[UI_ID_MUSIC]);
    lv_obj_add_flag(s_dock_playing, LV_OBJ_FLAG_HIDDEN);
}

// Fills the dock's middle buttons with the first available apps, and paints it.
static void dock_refresh(void)
{
    int n = DOCK_APPS + 2, k = 1;
    int order[UI_TAB_COUNT];
    int n_order = dock_order(order);
    for (int p = 0; p < n_order && k <= DOCK_APPS; p++) {
        int tab = order[p];
        // While the computer is away, the dock only offers what still works.
        if (ui_tab_available(tab) && (g_ui.online || !ui_tab_needs_pc(tab))) s_dock_tab[k++] = tab;
    }
    for (; k <= DOCK_APPS; k++) s_dock_tab[k] = -2;  // unused
    for (int i = 0; i < n; i++) {
        lv_obj_t *b = s_dock_btn[i];
        int tab = s_dock_tab[i];
        ui_show(b, tab != -2);
        lv_obj_clean(b);
        bool sel = tab == UI_TAB_HOME;
        uint32_t sel_bg = TK.fill_tiles ? TK.id[UI_ID_HOME] : TK.surface2;
        ui_press_style(b, sel ? sel_bg : TK.surface, TK.press);
        uint32_t fg = tab < 0 ? TK.text2 : sel ? (TK.fill_tiles ? ui_ink_on(sel_bg) : TK.text) : TK.id[PAGES[tab]->identity];
        s_dock_icon[i] = NULL;
        if (tab == -1) grid_glyph(b, fg);
        else if (tab >= 0) lv_obj_center(s_dock_icon[i] = ui_icon(b, PAGES[tab]->glyph, 26, fg));
        s_dock_badge[i] = badge(b, 14);
    }
    // Shrink the dock to the buttons it shows.
    int shown = 0;
    for (int i = 0; i < n; i++) {
        if (s_dock_tab[i] == -2) continue;
        lv_obj_set_x(s_dock_btn[i], DOCK_PAD + shown * (DOCK_BTN + DOCK_GAP));
        shown++;
    }
    int w = shown * DOCK_BTN + (shown - 1) * DOCK_GAP + 2 * DOCK_PAD;
    lv_obj_set_width(s_dock, w);
    lv_obj_set_x(s_dock, (UI_SCREEN_W - w) / 2);
    dock_media();
}

// While music plays, Music's dock icon takes the track's colour and a small dot sits under it.
static void dock_media(void)
{
    if (!s_dock) return;
    int i = dock_index(UI_TAB_MUSIC);
    bool playing = g_ui.media.playing && g_ui.media.has_track;
    ui_show(s_dock_playing, playing && i >= 0);
    if (i < 0 || !s_dock_icon[i]) return;
    uint32_t acc = ui_music_accent();
    ui_icon_color(s_dock_icon[i], playing ? acc : TK.id[UI_ID_MUSIC]);
    if (playing) {
        ui_bg(s_dock_playing, acc);
        // The style's x: the button may not have been laid out yet (just built or moved).
        lv_obj_set_pos(s_dock_playing, (int32_t)lv_obj_get_style_x(s_dock_btn[i], 0) + (DOCK_BTN - 6) / 2,
                       DOCK_PAD + DOCK_BTN - 2);
    }
}

// ---- "All apps" sheet ----------------------------------------------------------------------
#define SHEET_Y   96
#define APP_W     136  // widest an app gets; narrower when a row needs a sixth column
#define APP_H     130
#define APP_ICON  64
#define APPS_X    UI_SP_XXL  // the grid's side margin
#define APPS_Y    84         // the grid's top, under the title
// Rows that fit in the visible part of the panel.
#define APP_ROWS  ((UI_SCREEN_H - SHEET_Y - APPS_Y - UI_SP_L + UI_SP_S) / (APP_H + UI_SP_S))
// Every app at once still gets a column wide enough for its icon.
_Static_assert((UI_SCREEN_W - 2 * APPS_X + UI_SP_S) / ((UI_TAB_COUNT - 1 + APP_ROWS - 1) / APP_ROWS) - UI_SP_S >= APP_ICON,
               "All apps sheet: too many apps for the panel");

static void app_cb(lv_event_t *e)
{
    int tab = (int)(intptr_t)lv_event_get_user_data(e);
    ui_nav_launcher(false);
    ui_nav_show(tab);
}

static void scrim_cb(lv_event_t *e)
{
    if (lv_event_get_target(e) == lv_event_get_current_target(e)) ui_nav_launcher(false);
}

static void close_cb(lv_event_t *e)
{
    (void)e;
    ui_nav_launcher(false);
}

static void sheet_build(lv_obj_t *scr)
{
    s_sheet = ui_box(scr);
    lv_obj_set_size(s_sheet, UI_SCREEN_W, UI_SCREEN_H);
    lv_obj_set_style_bg_color(s_sheet, UI_HEX(TK.scrim), 0);
    lv_obj_set_style_bg_opa(s_sheet, TK.scrim_opa, 0);
    lv_obj_add_flag(s_sheet, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
    lv_obj_add_event_cb(s_sheet, scrim_cb, LV_EVENT_CLICKED, NULL);

    s_panel = ui_rect(s_sheet, 0, SHEET_Y, UI_SCREEN_W, UI_SCREEN_H - SHEET_Y + 40, TK.surface, 32);
    lv_obj_add_flag(s_panel, LV_OBJ_FLAG_CLICKABLE);  // taps on the sheet don't close it
    ui_rect(s_panel, (UI_SCREEN_W - 48) / 2, 10, 48, 5, TK.surface2, 3);  // grab handle
    lv_obj_t *title = ui_label(s_panel, FT.title, TK.text, "All apps");
    lv_obj_set_pos(title, 32, 30);
    lv_obj_t *x = ui_icon_btn(s_panel, LV_SYMBOL_CLOSE, UI_TAP, UI_BTN_SECONDARY, close_cb, NULL);
    lv_obj_set_pos(x, UI_SCREEN_W - 24 - UI_TAP, 20);

    for (int tab = 1; tab < UI_TAB_COUNT; tab++) {
        const ui_page_t *pg = PAGES[tab];
        uint32_t ident = TK.id[pg->identity];
        lv_obj_t *item = ui_box(s_panel);
        lv_obj_set_size(item, APP_W, APP_H);
        lv_obj_set_style_radius(item, UI_R_CARD, 0);
        lv_obj_add_flag(item, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(item, TK.surface, TK.press);
        lv_obj_add_event_cb(item, app_cb, LV_EVENT_CLICKED, (void *)(intptr_t)tab);
        uint32_t icon_bg = TK.fill_tiles ? ident : ui_mix(ident, TK.dark ? TK.surface : 0xFFFFFF, TK.dark ? 16 : 13);
        uint32_t icon_fg = TK.fill_tiles ? ui_ink_on(ident) : ident;
        lv_obj_t *ic = ui_rect(item, 0, 6, APP_ICON, APP_ICON, icon_bg, 22);
        lv_obj_align(ic, LV_ALIGN_TOP_MID, 0, 6);  // the item's width follows the column count
        lv_obj_center(ui_icon(ic, pg->glyph, 34, icon_fg));
        s_app_badge[tab] = badge(ic, 18);
        lv_obj_t *l = ui_label(item, FT.label, TK.text, ui_tab_name(tab));
        lv_obj_set_width(l, lv_pct(100));
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        lv_label_set_long_mode(l, LV_LABEL_LONG_DOT);
        lv_obj_set_pos(l, 0, APP_ICON + 12);
        // What it would say if you opened it ("7 to buy"), filled in while the sheet is open.
        s_app_line[tab] = ui_label(item, FT.caption, TK.text2, "");
        ui_one_line(s_app_line[tab], lv_pct(100));
        lv_obj_set_style_text_align(s_app_line[tab], LV_TEXT_ALIGN_CENTER, 0);
        lv_obj_set_pos(s_app_line[tab], 0, APP_ICON + 12 + lv_font_get_line_height(FT.label));
        s_app[tab] = item;
    }
}

// Lays the available apps out in rows of five, or more columns when that many rows don't fit.
static void sheet_refresh(void)
{
    int n = 0;
    for (int tab = 1; tab < UI_TAB_COUNT; tab++) n += ui_tab_available(tab);
    int cols = (n + APP_ROWS - 1) / APP_ROWS;
    if (cols < 5) cols = 5;
    int span = UI_SCREEN_W - 2 * APPS_X;
    int w = (span - (cols - 1) * UI_SP_S) / cols;
    if (w > APP_W) w = APP_W;
    int gap = (span - cols * w) / (cols - 1);
    int k = 0;
    for (int tab = 1; tab < UI_TAB_COUNT; tab++) {
        bool on = ui_tab_available(tab);
        ui_show(s_app[tab], on);
        if (!on) continue;
        // Computer away: its apps stay listed but read as asleep.
        lv_obj_set_style_opa(s_app[tab], !g_ui.online && ui_tab_needs_pc(tab) ? LV_OPA_40 : LV_OPA_COVER, 0);
        int col = k % cols, row = k / cols;
        lv_obj_set_width(s_app[tab], w);
        lv_obj_set_pos(s_app[tab], APPS_X + col * (w + gap), APPS_Y + row * (APP_H + UI_SP_S));
        k++;
    }
}

// Each app's line, from what the board knows now; blank when it has nothing to say.
static void sheet_lines(void)
{
    if (!s_sheet) return;
    int to_buy = 0;
    for (int i = 0; i < shopping_count(); i++) to_buy += !shopping_item(i)->done;
    for (int tab = 1; tab < UI_TAB_COUNT; tab++) {
        if (!ui_tab_available(tab)) continue;
        char buf[UI_TITLE_LEN];
        bool warn = ui_app_line(tab, to_buy, buf, sizeof(buf)) && !ui_dnd_active();
        if (strcmp(lv_label_get_text(s_app_line[tab]), buf) != 0) lv_label_set_text(s_app_line[tab], buf);
        ui_text_color(s_app_line[tab], warn ? TK.hot : TK.text2);
    }
}

void ui_nav_launcher(bool open)
{
    if (!s_sheet || open == s_sheet_open) return;
    s_sheet_open = open;
    if (open) sheet_lines();
    ui_show(s_sheet, open);
    lv_anim_delete(s_panel, ui_anim_translate_y_cb);
    lv_obj_set_style_translate_y(s_panel, 0, 0);
    if (open && ANIM) {
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_panel);
        lv_anim_set_exec_cb(&a, ui_anim_translate_y_cb);
        lv_anim_set_values(&a, UI_SCREEN_H - SHEET_Y, 0);
        lv_anim_set_duration(&a, UI_DUR + 40);
        lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
        lv_anim_start(&a);
    }
}

void ui_nav_badges(void)
{
    if (!s_dock) return;
    // A dot on the app's icon in the sheet, and on its dock button, or on
    // "All apps" when the app isn't in the dock.
    // Do not disturb keeps the dots, in a quiet grey.
    uint32_t c = ui_dnd_active() ? TK.text3 : TK.hot;
    for (int k = 0; k < DOCK_APPS + 2; k++) ui_show(s_dock_badge[k], false);
    for (int tab = 1; tab < UI_TAB_COUNT; tab++) {
        bool on = ui_attention(tab);
        ui_show(s_app_badge[tab], on);
        if (!on) continue;
        ui_bg(s_app_badge[tab], c);
        int i = dock_index(tab);
        lv_obj_t *b = s_dock_badge[i >= 0 ? i : DOCK_APPS + 1];
        ui_show(b, true);
        ui_bg(b, c);
    }
}

// ---- building ------------------------------------------------------------------------------
void ui_nav_ensure(int tab)
{
    if (!s_scr || tab < 0 || tab >= UI_TAB_COUNT || s_ready[tab]) return;
    lv_obj_t *body = page_frame(s_scr, tab);
    // Under the "All apps" sheet, which must stay on top of every page.
    if (s_sheet) lv_obj_move_to_index(s_root[tab], (int32_t)lv_obj_get_index(s_sheet));
    PAGES[tab]->build(body);
    if (tab == UI_TAB_HOME) dock_build(body);
    s_ready[tab] = true;
    s_seen[tab] = lv_tick_get();
}

// Frees a page nobody opened for UI_PAGE_KEEP_MS; opening it builds it again (as the first time).
// Home stays: every visit ends there. One page a second at most, so freeing is never felt.
void ui_nav_evict(void)
{
    if (s_tab >= 0 && s_tab < UI_TAB_COUNT) s_seen[s_tab] = lv_tick_get();
    for (int i = 0; i < UI_TAB_COUNT; i++) {
        if (i == UI_TAB_HOME || i == s_tab || !s_ready[i] || lv_tick_elaps(s_seen[i]) < UI_PAGE_KEEP_MS) continue;
        if (PAGES[i]->event) PAGES[i]->event(UI_EV_DESTROY);
        s_ready[i] = false;
        lv_obj_delete(s_root[i]);
        s_root[i] = s_title[i] = s_actions[i] = NULL;
        return;
    }
}

void ui_nav_build(lv_obj_t *scr)
{
    s_dock = NULL;
    s_sheet = NULL;
    memset(s_root, 0, sizeof(s_root));
    memset(s_title, 0, sizeof(s_title));
    memset(s_actions, 0, sizeof(s_actions));
    memset(s_ready, 0, sizeof(s_ready));
    memset(s_app_badge, 0, sizeof(s_app_badge));
    s_sheet_open = false;
    s_scr = scr;
    ui_nav_ensure(UI_TAB_HOME);  // the other pages wait until they are first opened
    sheet_build(scr);
    // A rebuild keeps the screen object (only its children go): one handler is enough.
    static lv_obj_t *s_gesture_scr;
    if (s_gesture_scr != scr) lv_obj_add_event_cb(scr, gesture_cb, LV_EVENT_GESTURE, NULL);
    s_gesture_scr = scr;
    ui_setup_rebuilt();  // a Wi-Fi or pairing step that was open before a rebuild comes back
    ui_selftest_rebuilt();
}

void ui_nav_layout(void)
{
    if (!s_dock) return;
    dock_refresh();
    sheet_refresh();
    ui_nav_badges();
    if (!ui_tab_available(s_tab)) ui_nav_show(UI_TAB_HOME);
}
