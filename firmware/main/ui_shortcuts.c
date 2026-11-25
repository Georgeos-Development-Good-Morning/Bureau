// Shortcuts: up to six big buttons that run something on the computer.
#include <ctype.h>
#include <string.h>

#include "hub_server.h"
#include "ui_internal.h"

static lv_obj_t *s_grid, *s_empty;

static void shortcut_cb(lv_event_t *e)
{
    int i = (int)(intptr_t)lv_event_get_user_data(e);
    if (i < g_ui.n_shortcuts) hub_server_send_action("shortcut", g_ui.shortcuts[i].id);
}

// Known shortcuts get a drawn icon; the rest a monogram.
static int glyph_for(const ui_shortcut_t *sc)
{
    static const struct {
        const char *word;
        int glyph;
    } MAP[] = {
        {"github", UI_GLYPH_BRANCH}, {"git", UI_GLYPH_BRANCH},     {"vscode", UI_GLYPH_CODE},  {"code", UI_GLYPH_CODE},
        {"lock", UI_GLYPH_LOCK},     {"mute", UI_GLYPH_MIC},       {"mic", UI_GLYPH_MIC},      {"terminal", UI_GLYPH_TERMINAL},
        {"shell", UI_GLYPH_TERMINAL}, {"browser", UI_GLYPH_GLOBE}, {"chrome", UI_GLYPH_GLOBE}, {"firefox", UI_GLYPH_GLOBE},
        {"safari", UI_GLYPH_GLOBE},  {"web", UI_GLYPH_GLOBE},      {"claude", UI_GLYPH_SPARKLE}, {"music", UI_GLYPH_MUSIC},
        {"deploy", UI_GLYPH_UP},
    };
    char id[UI_ID_LEN + 1];
    size_t n = strlen(sc->id);
    for (size_t i = 0; i <= n && i < sizeof(id); i++) id[i] = (char)tolower((unsigned char)sc->id[i]);
    id[sizeof(id) - 1] = 0;
    for (size_t i = 0; i < sizeof(MAP) / sizeof(MAP[0]); i++) {
        if (strstr(id, MAP[i].word)) return MAP[i].glyph;
    }
    return -1;
}

static void refresh(void)
{
    static const int IDS[] = {UI_ID_WEATHER, UI_ID_MUSIC, UI_ID_TRANSIT, UI_ID_LIGHTS, UI_ID_AGENDA, UI_ID_SHOPPING};
    lv_obj_clean(s_grid);
    int n = g_ui.n_shortcuts;
    ui_show(s_empty, n <= 0);
    for (int i = 0; i < n; i++) {
        uint32_t color = TK.id[IDS[i % 6]];
        lv_obj_t *b = ui_box(s_grid);
        lv_obj_set_grid_cell(b, LV_GRID_ALIGN_STRETCH, i % 3, 1, LV_GRID_ALIGN_STRETCH, i / 3, 1);
        lv_obj_set_style_radius(b, UI_R_CARD, 0);
        lv_obj_set_style_pad_all(b, UI_SP_S, 0);
        lv_obj_add_flag(b, LV_OBJ_FLAG_CLICKABLE);
        // Flashes in its own colour when tapped.
        ui_press_style(b, TK.surface, TK.fill_tiles ? color : ui_mix(color, TK.surface, 30));
        lv_obj_set_flex_flow(b, LV_FLEX_FLOW_COLUMN);
        lv_obj_set_flex_align(b, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
        lv_obj_set_style_pad_row(b, 14, 0);
        lv_obj_add_event_cb(b, shortcut_cb, LV_EVENT_CLICKED, (void *)(intptr_t)i);

        // A coloured badge with the label's first letter stands in for an icon.
        char initial[5] = {0};
        const char *text = g_ui.shortcuts[i].label;
        int len = 1;
        while (len < 4 && ((unsigned char)text[len] & 0xC0) == 0x80) len++;  // whole UTF-8 character
        memcpy(initial, text, text[0] ? len : 0);
        if (initial[0] >= 'a' && initial[0] <= 'z') initial[0] -= 'a' - 'A';
        uint32_t badge_bg = TK.fill_tiles ? color : ui_mix(color, TK.dark ? TK.surface : 0xFFFFFF, TK.dark ? 18 : 14);
        lv_obj_t *badge = ui_rect(b, 0, 0, 76, 76, badge_bg, 24);
        uint32_t fg = TK.fill_tiles ? ui_ink_on(color) : color;
        int glyph = glyph_for(&g_ui.shortcuts[i]);
        if (glyph >= 0) lv_obj_center(ui_icon(badge, glyph, 36, fg));
        else lv_obj_center(ui_label(badge, FT.hero, fg, initial));

        lv_obj_t *l = ui_label(b, FT.heading, TK.text, text);
        lv_obj_set_width(l, LV_PCT(100));
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        ui_one_line(l, LV_PCT(100));
    }
}

static void build(lv_obj_t *body)
{
    // A 3 x 2 grid of large buttons.
    s_grid = ui_box(body);
    lv_obj_set_size(s_grid, LV_PCT(100), LV_PCT(100));
    static const int32_t cols[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    static const int32_t rows[] = {LV_GRID_FR(1), LV_GRID_FR(1), LV_GRID_TEMPLATE_LAST};
    lv_obj_set_grid_dsc_array(s_grid, cols, rows);
    lv_obj_set_style_pad_gap(s_grid, UI_GAP, 0);
    s_empty = ui_empty(body, LV_SYMBOL_KEYBOARD, TR("No shortcuts set up", "Aucun raccourci configuré"),
                       TR("Add them in the Bureau app on your computer.", "Ajoutez-les dans l'app Bureau sur votre ordinateur."));
    refresh();
}

static void event(int ev)
{
    if (ev == UI_EV_SHORTCUTS) refresh();
}

static bool available(void) { return g_ui.set.on[SET_TAB_SHORTCUTS] && (g_ui.caps & CAP_SHORTCUTS); }

const ui_page_t ui_page_shortcuts = {
    .name_en = "Shortcuts", .name_fr = "Raccourcis", .glyph = UI_GLYPH_KEYBOARD, .identity = UI_ID_SHORTCUTS,
    .build = build, .event = event, .available = available,
};
