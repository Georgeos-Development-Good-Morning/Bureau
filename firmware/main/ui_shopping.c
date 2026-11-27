// Shopping: the list kept on the board (shopping.c), as two piles. Tap an item
// in "To buy" and it drops into "In the basket" (dimmed, struck through); tap it
// there to put it back. "Clear basket" asks first, then removes the ticked items.
// Items are added on the board (the Add button: a keyboard) or from a phone at
// http://<hostname>.local: the basket card ends with that address and a QR code that opens
// it, and the empty list shows them big.
//
// Ticking shows the tick where you tapped (the ring fills, the text is struck through) and
// moves the row a beat later; ticking the last item throws confetti. Both only with Animations.
//
// Rows are a pool: built the first time they are needed, then moved between the
// two piles and re-labelled, never rebuilt (the list holds up to 40 items).
#include <string.h>

#include "shopping.h"
#include "ui_internal.h"
#include "ui_setup.h"

#define LEFT_W   480
#define RIGHT_W  (UI_BODY_W - LEFT_W - UI_GAP)
#define ROW_PAD  16
#define CIRCLE   28
#define BUY_H    60   // a one-line row in "To buy"
#define BASKET_H 48   // a one-line row in the basket
#define PHONE_H  144  // the "add from your phone" footer under the basket
#define PHONE_QR 124  // ~14 mm on this panel, 4 px modules: a phone reads it from a hand's width away
#define PHONE_URL "http://" CONFIG_BUREAU_HOSTNAME ".local"

typedef struct {
    lv_obj_t *row, *circle, *check, *text;
    uint16_t id;
} row_t;

static row_t s_row[SHOP_MAX_ITEMS];
static int s_built;
static lv_obj_t *s_sub, *s_clear, *s_left, *s_buy, *s_buy_title, *s_done, *s_basket_card, *s_basket, *s_basket_title,
    *s_basket_hint, *s_empty;
static bool s_async;
#define TICK_HOLD_MS 320          // the tick shows in place this long before the row moves
static lv_timer_t *s_hold;        // that wait
static bool s_tapped_tick;        // the next refresh follows a tap that ticked an item off
static int s_left_before = -1;    // items to buy at the last refresh (-1: not built yet)

static void refresh(void);

static void refresh_async(void *unused)
{
    (void)unused;
    s_async = false;
    refresh();
}

// Tapping an item ticks or unticks it. It moves pile right after this event.
static void row_cb(lv_event_t *e)
{
    lv_indev_t *in = lv_indev_active();
    if (in && lv_indev_get_gesture_dir(in) != LV_DIR_NONE) return;
    row_t *r = lv_event_get_user_data(e);
    bool ticking = lv_obj_get_parent(r->row) == s_buy;
    if (!shopping_toggle(r->id)) return;
    if (ticking) {
        s_tapped_tick = true;
        if (ANIM) {
            // The tick lands here first: a filled ring with its check, the text struck through.
            uint32_t ident = TK.id[UI_ID_SHOPPING];
            lv_obj_set_style_bg_opa(r->circle, LV_OPA_COVER, 0);
            ui_bg(r->circle, ident);
            ui_show(r->check, true);
            ui_text_color(r->check, ui_ink_on(ident));
            ui_text_color(r->text, TK.text2);
            lv_obj_set_style_text_decor(r->text, LV_TEXT_DECOR_STRIKETHROUGH, 0);
        }
    }
    ui_nav_broadcast(UI_EV_SHOPPING);  // Home's tile; our own refresh runs once this event is over
}

static void hold_done(lv_timer_t *t)
{
    (void)t;
    s_hold = NULL;  // a one-shot timer deletes itself
    refresh();
}

static void clear_ok(void *user)
{
    (void)user;
    if (shopping_clear_done()) ui_nav_broadcast(UI_EV_SHOPPING);
}

static void add_cb(lv_event_t *e)
{
    (void)e;
    ui_setup_shop_open();
}

static void clear_cb(lv_event_t *e)
{
    (void)e;
    int done = 0;
    for (int i = 0; i < shopping_count(); i++) done += shopping_item(i)->done;
    if (!done) return;
    char text[96];
    if (done == 1) lv_snprintf(text, sizeof(text), "%s", TR("1 ticked item will be removed from the list.",
                                                         "1 article coché sera retiré de la liste."));
    else if (g_ui.fr) lv_snprintf(text, sizeof(text), "%d articles cochés seront retirés de la liste.", done);
    else lv_snprintf(text, sizeof(text), "%d ticked items will be removed from the list.", done);
    ui_dialog(TR("Clear the basket?", "Vider le panier ?"), text, TR("Clear", "Vider"), TR("Cancel", "Annuler"),
              clear_ok, NULL);
}

// ---- rows -----------------------------------------------------------------------------------
static row_t *row_get(int k)
{
    row_t *r = &s_row[k];
    if (k < s_built) return r;
    s_built = k + 1;
    r->row = ui_box(s_buy);
    lv_obj_set_width(r->row, LV_PCT(100));
    lv_obj_set_style_radius(r->row, UI_R_CHIP, 0);
    lv_obj_set_style_pad_hor(r->row, ROW_PAD, 0);
    lv_obj_add_flag(r->row, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_add_event_cb(r->row, row_cb, LV_EVENT_CLICKED, r);
    r->circle = ui_dot(r->row, CIRCLE, TK.id[UI_ID_SHOPPING]);
    lv_obj_set_style_border_width(r->circle, 2, 0);
    r->check = ui_label(r->circle, FT.icon_sm, TK.surface, LV_SYMBOL_OK);
    lv_obj_center(r->check);
    r->text = ui_label(r->row, FT.body, TK.text, "");
    lv_label_set_long_mode(r->text, LV_LABEL_LONG_DOT);
    return r;
}

// Puts a row in its pile, in the pile's style. A long name takes two lines, then "...".
static void row_set(row_t *r, const shop_item_t *it, lv_obj_t *pile, int index)
{
    bool done = it->done;
    uint32_t ident = TK.id[UI_ID_SHOPPING];
    r->id = it->id;
    if (lv_obj_get_parent(r->row) != pile) lv_obj_set_parent(r->row, pile);
    lv_obj_move_to_index(r->row, index);
    if (strcmp(lv_label_get_text(r->text), it->text) != 0) lv_label_set_text(r->text, it->text);

    const lv_font_t *f = done ? FT.label : FT.body;
    int circle = done ? 22 : CIRCLE;
    int pad = done ? UI_SP_M : ROW_PAD;
    int w = (done ? RIGHT_W - 2 * UI_SP_S : LEFT_W - 10) - 2 * pad - circle - UI_SP_M;
    int lh = lv_font_get_line_height(f);
    int lines = (int)lv_text_get_width(it->text, strlen(it->text), f, 0) > w ? 2 : 1;
    lv_obj_set_style_text_font(r->text, f, 0);
    lv_obj_set_size(r->text, w, lines * lh);
    lv_obj_set_style_pad_hor(r->row, pad, 0);
    lv_obj_set_height(r->row, (done ? BASKET_H : BUY_H) + (lines - 1) * lh);
    lv_obj_set_size(r->circle, circle, circle);
    lv_obj_align(r->circle, LV_ALIGN_LEFT_MID, 0, 0);
    lv_obj_align(r->text, LV_ALIGN_LEFT_MID, circle + UI_SP_M, 0);

    // To buy: a card with an empty ring. In the basket: flat, a filled check, dim and struck through.
    ui_press_style(r->row, done ? TK.surface : TK.surface, TK.press);
    lv_obj_set_style_bg_opa(r->row, done ? LV_OPA_TRANSP : LV_OPA_COVER, 0);
    lv_obj_set_style_bg_opa(r->circle, done ? LV_OPA_COVER : LV_OPA_TRANSP, 0);
    uint32_t check_c = done ? ui_mix(ident, TK.surface, 55) : ident;
    ui_bg(r->circle, check_c);
    lv_obj_set_style_border_color(r->circle, UI_HEX(done ? check_c : ident), 0);
    ui_show(r->check, done);
    ui_text_color(r->check, ui_ink_on(check_c));
    ui_text_color(r->text, done ? TK.text2 : TK.text);  // dimmed, still readable across the room
    lv_obj_set_style_text_decor(r->text, done ? LV_TEXT_DECOR_STRIKETHROUGH : LV_TEXT_DECOR_NONE, 0);
}

// ---- refresh --------------------------------------------------------------------------------
static void refresh(void)
{
    int total = shopping_count(), left = 0;
    for (int i = 0; i < total; i++) left += !shopping_item(i)->done;
    int ticked = total - left;

    // The two piles, in list order. Title rows sit at index 0 of each pile.
    int nb = 0, nk = 0;
    for (int i = 0; i < total; i++) {
        const shop_item_t *it = shopping_item(i);
        row_t *r = row_get(i);
        if (it->done) row_set(r, it, s_basket, 1 + nk++);
        else row_set(r, it, s_buy, 1 + nb++);
        ui_show(r->row, true);
    }
    for (int k = total; k < s_built; k++) ui_show(s_row[k].row, false);

    lv_label_set_text_fmt(s_buy_title, "%s · %d", TR("TO BUY", "À ACHETER"), left);
    lv_label_set_text_fmt(s_basket_title, "%s · %d", TR("IN THE BASKET", "DANS LE PANIER"), ticked);
    ui_show(s_done, total > 0 && left == 0);
    ui_show(s_buy_title, left > 0);
    ui_show(s_basket_hint, ticked == 0);

    // Header: what is left, and the way to empty the basket.
    if (total == 0) lv_label_set_text(s_sub, "");
    else if (g_ui.fr) lv_label_set_text_fmt(s_sub, "%d sur %d à acheter", left, total);
    else lv_label_set_text_fmt(s_sub, "%d of %d to buy", left, total);
    ui_show(s_clear, ticked > 0);
    // The last item ticked off, by a tap here (not a phone emptying the list): celebrate.
    if (s_tapped_tick && s_left_before > 0 && left == 0 && total > 0)
        ui_confetti(UI_BODY_X, UI_BODY_Y, UI_BODY_W, UI_BODY_H);
    s_tapped_tick = false;
    s_left_before = left;
    ui_show(s_empty, total == 0);
    ui_show(s_left, total > 0);
    ui_show(s_basket_card, total > 0);
}

static void build(lv_obj_t *body)
{
    s_built = 0;
    s_left_before = -1;
    s_tapped_tick = false;
    lv_obj_t *actions = ui_nav_header_actions(UI_TAB_SHOPPING);
    s_sub = ui_label(actions, FT.label, TK.text2, "");
    s_clear = ui_button(actions, TR("Clear basket", "Vider le panier"), UI_BTN_SECONDARY, clear_cb, NULL);
    lv_obj_set_style_text_font(ui_btn_label(s_clear), FT.label, 0);
    lv_obj_set_style_bg_color(s_clear, UI_HEX(TK.surface), 0);
    lv_obj_t *add = ui_button(actions, TR("Add", "Ajouter"), UI_BTN_PRIMARY, add_cb, NULL);
    lv_obj_set_style_text_font(ui_btn_label(add), FT.label, 0);

    // Left: what is still to buy, as big tap rows.
    s_left = ui_box(body);
    lv_obj_set_size(s_left, LEFT_W, UI_BODY_H);
    s_buy = ui_scroll_pile(s_left, UI_SP_S);
    lv_obj_set_size(s_buy, LEFT_W, UI_BODY_H);
    lv_obj_set_style_pad_right(s_buy, 10, 0);
    lv_obj_set_style_pad_bottom(s_buy, UI_SP_S, 0);
    s_buy_title = ui_section(s_buy, "", TK.text2);
    lv_obj_set_style_pad_left(s_buy_title, UI_SP_XS, 0);
    // Nothing left to buy: say so where the rows were.
    s_done = ui_empty(s_left, LV_SYMBOL_OK, TR("All in the basket", "Tout est dans le panier"),
                      TR("Clear the basket when you are back.", "Videz le panier à votre retour."));

    // Right: the basket, a card of small dimmed rows.
    s_basket_card = ui_card(body);
    lv_obj_set_size(s_basket_card, RIGHT_W, UI_BODY_H);
    lv_obj_set_pos(s_basket_card, LEFT_W + UI_GAP, 0);
    lv_obj_set_style_pad_all(s_basket_card, UI_SP_S, 0);
    s_basket = ui_scroll_pile(s_basket_card, 0);
    lv_obj_set_size(s_basket, LV_PCT(100), UI_BODY_H - 2 * UI_SP_S - PHONE_H);
    s_basket_title = ui_section(s_basket, "", TK.text2);
    lv_obj_set_style_pad_all(s_basket_title, UI_SP_S, 0);
    s_basket_hint = ui_label(s_basket, FT.label, TK.text3, TR("Tap an item to tick it off. It lands here.",
                                                            "Touchez un article pour le cocher. Il arrive ici."));
    lv_obj_set_width(s_basket_hint, LV_PCT(100));
    lv_obj_set_style_pad_hor(s_basket_hint, UI_SP_S, 0);
    lv_obj_add_flag(s_basket_hint, LV_OBJ_FLAG_FLOATING);
    lv_obj_align(s_basket_hint, LV_ALIGN_TOP_LEFT, 0, 40);

    // Under the basket: how items get onto the list.
    lv_obj_t *phone = ui_box(s_basket_card);
    lv_obj_set_size(phone, LV_PCT(100), PHONE_H);
    lv_obj_align(phone, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    lv_obj_set_style_border_side(phone, LV_BORDER_SIDE_TOP, 0);
    lv_obj_set_style_border_width(phone, 1, 0);
    lv_obj_set_style_border_color(phone, UI_HEX(TK.line), 0);
    lv_obj_t *qr = ui_qr(phone, PHONE_URL, PHONE_QR);
    int tx = qr ? PHONE_QR + UI_SP_M : UI_SP_S;
    if (qr) lv_obj_align(qr, LV_ALIGN_LEFT_MID, UI_SP_S, 4);
    lv_obj_t *how = ui_label(phone, FT.label, TK.text2, TR("Scan to add items", "Scannez pour ajouter"));
    lv_label_set_long_mode(how, LV_LABEL_LONG_WRAP);
    lv_obj_set_width(how, RIGHT_W - 2 * UI_SP_S - tx - UI_SP_S);
    lv_obj_align(how, LV_ALIGN_TOP_LEFT, tx, 34);
    lv_obj_t *url = ui_label(phone, FT.caption, TK.accent, CONFIG_BUREAU_HOSTNAME ".local");
    lv_obj_align_to(url, how, LV_ALIGN_OUT_BOTTOM_LEFT, 0, 4);

    // Empty list: say how to add things.
    s_empty = ui_empty(body, LV_SYMBOL_LIST, TR("Your list is empty", "La liste est vide"),
                       TR("Add items from your phone at", "Ajoutez des articles depuis votre téléphone sur"));
    ui_label(s_empty, FT.title, TK.accent, PHONE_URL);
    lv_obj_t *big_qr = ui_qr(s_empty, PHONE_URL, 140);
    if (big_qr) lv_obj_set_style_margin_top(big_qr, UI_SP_S, 0);
    lv_obj_t *type = ui_button(s_empty, TR("Or type it here", "Ou tapez-le ici"), UI_BTN_SECONDARY, add_cb, NULL);
    lv_obj_set_style_margin_top(type, UI_SP_S, 0);
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_SHOPPING:
        if (s_hold) break;  // already waiting to move the row just ticked
        if (s_tapped_tick && ANIM) {
            s_hold = lv_timer_create(hold_done, TICK_HOLD_MS, NULL);
            lv_timer_set_repeat_count(s_hold, 1);
            break;
        }
        // Often sent from inside a row's own tap: move rows once that event is over.
        if (!s_async) {
            s_async = true;
            lv_async_call(refresh_async, NULL);
        }
        break;
    case UI_EV_DESTROY:
        if (s_async) lv_async_call_cancel(refresh_async, NULL);
        s_async = false;
        if (s_hold) lv_timer_delete(s_hold);
        s_hold = NULL;
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_SHOPPING]; }  // lives on the board: no computer needed

const ui_page_t ui_page_shopping = {
    .name_en = "Shopping", .name_fr = "Courses", .glyph = UI_GLYPH_BASKET, .identity = UI_ID_SHOPPING,
    .build = build, .event = event, .available = available,
};
