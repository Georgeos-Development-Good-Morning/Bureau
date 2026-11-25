// Shopping: the list kept on the board (shopping.c). Tap a row to tick it;
// items are added from a phone at http://<hostname>.local.
#include "shopping.h"
#include "ui_internal.h"

#define ROW_W ((UI_BODY_W - UI_GAP) / 2)

static lv_obj_t *s_sub, *s_clear, *s_list, *s_empty;
static bool s_quiet;  // telling the other pages: don't rebuild the row being tapped

static void header_refresh(void)
{
    int total = shopping_count(), left = 0;
    for (int i = 0; i < total; i++) left += !shopping_item(i)->done;
    // "3 left": how much is still to buy.
    if (total) lv_label_set_text_fmt(s_sub, "%d %s", left, TR("left", "à acheter"));
    else lv_label_set_text(s_sub, "");
    ui_show(s_clear, left < total);
    ui_show(s_empty, total == 0);
    ui_show(s_list, total > 0);
}

// A row is: a circle (with a check mark inside), then the item's text.
static void row_style(lv_obj_t *row, bool done)
{
    lv_obj_t *circle = lv_obj_get_child(row, 0), *text = lv_obj_get_child(row, 1);
    uint32_t ident = TK.id[UI_ID_SHOPPING];
    lv_obj_set_style_bg_opa(circle, done ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_color(circle, UI_HEX(done ? ident : TK.text3), 0);
    ui_show(lv_obj_get_child(circle, 0), done);
    ui_text_color(text, done ? TK.text3 : TK.text);
    lv_obj_set_style_text_decor(text, done ? LV_TEXT_DECOR_STRIKETHROUGH : LV_TEXT_DECOR_NONE, 0);
}

// Tapping a row ticks or unticks it. Only that row is redrawn.
static void row_cb(lv_event_t *e)
{
    uint16_t id = (uint16_t)(uintptr_t)lv_event_get_user_data(e);
    if (!shopping_toggle(id)) return;
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        if (it->id == id) row_style(lv_event_get_current_target(e), it->done);
    }
    header_refresh();
    s_quiet = true;
    ui_nav_broadcast(UI_EV_SHOPPING);  // Home's tile
    s_quiet = false;
}

// Rebuilds every row. Used when items were added or removed.
static void rebuild(void)
{
    lv_obj_clean(s_list);
    uint32_t ident = TK.id[UI_ID_SHOPPING];
    for (int i = 0; i < shopping_count(); i++) {
        const shop_item_t *it = shopping_item(i);
        lv_obj_t *row = ui_box(s_list);
        lv_obj_set_size(row, ROW_W, UI_TAP_L);
        lv_obj_set_style_radius(row, UI_R_CHIP, 0);
        lv_obj_set_style_pad_hor(row, 16, 0);
        lv_obj_add_flag(row, LV_OBJ_FLAG_CLICKABLE);
        ui_press_style(row, TK.surface, TK.press);
        lv_obj_add_event_cb(row, row_cb, LV_EVENT_CLICKED, (void *)(uintptr_t)it->id);

        lv_obj_t *circle = ui_dot(row, 26, ident);
        lv_obj_align(circle, LV_ALIGN_LEFT_MID, 0, 0);
        lv_obj_set_style_border_width(circle, 2, 0);
        lv_obj_t *check = ui_label(circle, FT.icon_sm, TK.fill_tiles ? ui_ink_on(ident) : TK.surface, LV_SYMBOL_OK);
        lv_obj_center(check);

        lv_obj_t *text = ui_label(row, FT.body, TK.text, it->text);
        ui_one_line(text, ROW_W - 32 - 40);
        lv_obj_align(text, LV_ALIGN_LEFT_MID, 40, 0);
        row_style(row, it->done);
    }
    header_refresh();
}

static void clear_cb(lv_event_t *e)
{
    (void)e;
    if (shopping_clear_done()) {
        rebuild();
        s_quiet = true;
        ui_nav_broadcast(UI_EV_SHOPPING);
        s_quiet = false;
    }
}

static void build(lv_obj_t *body)
{
    // In the header: how many are left, and a button to drop what is ticked.
    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_SHOPPING);
    s_sub = ui_label(actions, FT.label, TK.text2, "");
    s_clear = ui_button(actions, TR("Clear ticked", "Retirer les cochés"), UI_BTN_SECONDARY, clear_cb, NULL);
    lv_obj_set_style_text_font(ui_btn_label(s_clear), FT.label, 0);

    // Two columns of rows; scrolls when there are more than fit.
    s_list = ui_box(body);
    lv_obj_set_size(s_list, LV_PCT(100), LV_PCT(100));
    lv_obj_add_flag(s_list, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_scroll_dir(s_list, LV_DIR_VER);
    lv_obj_set_scrollbar_mode(s_list, LV_SCROLLBAR_MODE_OFF);
    // Dragging here scrolls the list; it must not also change page.
    lv_obj_remove_flag(s_list, LV_OBJ_FLAG_GESTURE_BUBBLE);
    lv_obj_set_flex_flow(s_list, LV_FLEX_FLOW_ROW_WRAP);
    lv_obj_set_style_pad_column(s_list, UI_GAP, 0);
    lv_obj_set_style_pad_row(s_list, 10, 0);
    lv_obj_set_style_pad_bottom(s_list, UI_GAP, 0);

    // Empty list: say how to add things.
    s_empty = ui_empty(body, LV_SYMBOL_LIST, TR("Your list is empty", "La liste est vide"),
                       TR("Add items from your phone at", "Ajoutez des articles depuis votre téléphone à"));
    ui_label(s_empty, FT.title, TK.accent, "http://" CONFIG_BUREAU_HOSTNAME ".local");
    rebuild();
}

static void event(int ev)
{
    if (ev == UI_EV_SHOPPING && !s_quiet) rebuild();
}

static bool available(void) { return g_ui.set.on[SET_TAB_SHOPPING]; }  // lives on the board: no computer needed

const ui_page_t ui_page_shopping = {
    .name_en = "Shopping", .name_fr = "Courses", .glyph = UI_GLYPH_BASKET, .identity = UI_ID_SHOPPING,
    .build = build, .event = event, .available = available,
};
