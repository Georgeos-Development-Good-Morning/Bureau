// What a finger went down on, by its id (main/ui_held.c).
#include <stdio.h>
#include <stdlib.h>

#include "ui_held.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

typedef struct {
    int before;
    char id[8];
    char after[5];
} item_t;

int main(void)
{
    ui_held_t h = {0};
    item_t list[] = {{1, "a", ""}, {2, "b", ""}, {3, "c", ""}};
    CHECK(UI_HELD_IN(&h, list, 3) == -1);  // nothing held yet

    UI_HOLD_AT(&h, list, 3, 1);
    CHECK(UI_HELD_IN(&h, list, 3) == 1);
    // Reordered before the finger lifts: the same item, at its new place.
    item_t moved[] = {{2, "b", ""}, {3, "c", ""}, {1, "a", ""}};
    CHECK(UI_HELD_IN(&h, moved, 3) == 0);
    // Gone, or past the end of a shorter list: nobody takes its place.
    item_t gone[] = {{1, "a", ""}, {3, "c", ""}};
    CHECK(UI_HELD_IN(&h, gone, 2) == -1);
    CHECK(UI_HELD_IN(&h, list, 1) == -1 && UI_HELD_IN(&h, list, 0) == -1);

    // No such place, no id, or an item without one: nothing is held, and no empty id matches.
    item_t blank[] = {{1, "", ""}};
    UI_HOLD_AT(&h, list, 3, 3);
    CHECK(UI_HELD_IN(&h, list, 3) == -1);
    UI_HOLD_AT(&h, list, 3, -1);
    CHECK(UI_HELD_IN(&h, list, 3) == -1);
    UI_HOLD_AT(&h, blank, 1, 0);
    CHECK(UI_HELD_IN(&h, blank, 1) == -1);
    ui_hold(&h, "a");
    ui_hold(&h, NULL);
    CHECK(UI_HELD_IN(&h, list, 3) == -1);

    printf("test_held: %d checks passed\n", checks);
    return 0;
}
