// The top layer's objects, kept in the order ui_layers.c gives. See ui_layers.h for the rules.
//
// Every root on lv_layer_top() is made here (ui_layer_box) or handed over after it was made
// (ui_layer_adopt), with its layer. Whatever is made or shown last, the roots end up in the order
// of their layers, so a sheet shown again, a dialog opened over a set-up screen, or the catcher of
// a waking touch, never ends up under something it must cover.
#include <string.h>

#include "ui_internal.h"

#define MAX_ROOTS 24

static struct {
    lv_obj_t *obj;
    uint8_t layer;
} s_roots[MAX_ROOTS];
static bool s_perf;

static void gone_cb(lv_event_t *e)
{
    lv_obj_t *o = lv_event_get_target(e);
    for (int i = 0; i < MAX_ROOTS; i++) {
        if (s_roots[i].obj == o) s_roots[i].obj = NULL;
    }
}

void ui_layer_adopt(lv_obj_t *obj, int layer)
{
    for (int i = 0; i < MAX_ROOTS; i++) {
        if (s_roots[i].obj) continue;
        s_roots[i].obj = obj;
        s_roots[i].layer = (uint8_t)layer;
        // Nothing underneath can be pressed: a layer takes every touch, except a toast.
        if (ui_layers_takes_touches(layer)) lv_obj_add_flag(obj, LV_OBJ_FLAG_CLICKABLE);
        lv_obj_add_event_cb(obj, gone_cb, LV_EVENT_DELETE, NULL);
        break;
    }
    ui_layer_restack();
}

lv_obj_t *ui_layer_box(int layer)
{
    lv_obj_t *b = ui_box(lv_layer_top());
    ui_layer_adopt(b, layer);
    return b;
}

void ui_layer_restack(void)
{
    lv_obj_t *top = lv_layer_top();
    lv_obj_t *order[MAX_ROOTS];
    uint8_t rank[MAX_ROOTS];
    int n = 0;
    bool sorted = true;
    for (uint32_t i = 0; i < lv_obj_get_child_count(top) && n < MAX_ROOTS; i++) {  // bottom to top
        lv_obj_t *c = lv_obj_get_child(top, (int32_t)i);
        for (int k = 0; k < MAX_ROOTS; k++) {
            if (s_roots[k].obj != c) continue;
            int r = s_roots[k].layer;  // the layers are numbered from the bottom
            if (n && rank[n - 1] > r) sorted = false;
            order[n] = c;
            rank[n++] = (uint8_t)r;
        }
    }
    if (sorted) return;
    for (int l = 0; l < UI_LAYER_COUNT; l++) {  // each layer keeps the order its roots had
        for (int i = 0; i < n; i++) {
            if (rank[i] == l) lv_obj_move_foreground(order[i]);
        }
    }
}

ui_layers_t ui_layers_now(void)
{
    ui_layers_t open = s_perf ? UI_LAYER_BIT(UI_LAYER_PERF) : 0;
    for (int i = 0; i < MAX_ROOTS; i++) {
        if (s_roots[i].obj && !lv_obj_has_flag(s_roots[i].obj, LV_OBJ_FLAG_HIDDEN)) open |= UI_LAYER_BIT(s_roots[i].layer);
    }
    return open;
}

bool ui_layer_is_open(int layer)
{
    return (ui_layers_now() & UI_LAYER_BIT(layer)) != 0;
}

bool ui_layer_may_open(int layer, ui_open_t how)
{
    return ui_layers_may_open(ui_layers_now(), layer, how);
}

void ui_layer_going_up(int layer)
{
    ui_layers_t open = ui_layers_now() & ui_layers_closes(layer);
    if (open & UI_LAYER_BIT(UI_LAYER_STANDBY)) ui_ambient_show(false);
    if (open & UI_LAYER_BIT(UI_LAYER_DIALOG)) ui_dialogs_close();
    if (open & UI_LAYER_BIT(UI_LAYER_NEEDS_YOU)) ui_needs_you_close();
}

void ui_layer_perf(bool on)
{
    s_perf = on;
}
