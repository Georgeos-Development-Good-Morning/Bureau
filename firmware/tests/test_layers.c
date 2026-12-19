// The top layer's rules (main/ui_layers.c): the order, who closes whom, what may come by itself.
#include <stdio.h>
#include <stdlib.h>

#include "ui_layers.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define B UI_LAYER_BIT

static void test_order(void)
{
    // Lowest to highest, as the screen shows them.
    static const int ORDER[] = {UI_LAYER_STANDBY, UI_LAYER_DIALOG, UI_LAYER_SETUP, UI_LAYER_NEEDS_YOU,
                                UI_LAYER_UPDATE, UI_LAYER_ASK, UI_LAYER_TOAST, UI_LAYER_WAKE};
    CHECK(sizeof(ORDER) / sizeof(ORDER[0]) == UI_LAYER_COUNT);
    for (int i = 0; i < UI_LAYER_COUNT; i++) CHECK(ui_layers_rank(ORDER[i]) == i);
    // The progress outranks everything that can be up while it runs but the question, a toast and
    // the waking touch, and it takes every touch itself: nothing under it can be pressed.
    CHECK(ui_layers_rank(UI_LAYER_UPDATE) > ui_layers_rank(UI_LAYER_SETUP));
    CHECK(ui_layers_rank(UI_LAYER_UPDATE) > ui_layers_rank(UI_LAYER_DIALOG));
    CHECK(ui_layers_rank(UI_LAYER_UPDATE) > ui_layers_rank(UI_LAYER_NEEDS_YOU));
    CHECK(ui_layers_takes_touches(UI_LAYER_UPDATE) && ui_layers_takes_touches(UI_LAYER_STANDBY));
    CHECK(!ui_layers_takes_touches(UI_LAYER_TOAST));
}

static void test_asked_always_opens(void)
{
    ui_layers_t everything = (ui_layers_t)(B(UI_LAYER_COUNT) - 1) | B(UI_LAYER_PERF);
    for (int l = 0; l < UI_LAYER_COUNT; l++) CHECK(ui_layers_may_open(everything, l, UI_OPEN_ASKED));
}

static void test_needs_you_waits_for_whatever_has_the_screen(void)
{
    CHECK(ui_layers_may_open(0, UI_LAYER_NEEDS_YOU, UI_OPEN_OFFER));
    static const int BLOCKERS[] = {UI_LAYER_STANDBY, UI_LAYER_DIALOG, UI_LAYER_SETUP, UI_LAYER_UPDATE, UI_LAYER_ASK,
                                   UI_LAYER_PERF};
    for (size_t i = 0; i < sizeof(BLOCKERS) / sizeof(BLOCKERS[0]); i++) {
        CHECK(!ui_layers_may_open(B(BLOCKERS[i]), UI_LAYER_NEEDS_YOU, UI_OPEN_OFFER));
    }
    // A toast, the waking touch and itself don't stop it.
    CHECK(ui_layers_may_open(B(UI_LAYER_TOAST) | B(UI_LAYER_WAKE) | B(UI_LAYER_NEEDS_YOU), UI_LAYER_NEEDS_YOU, UI_OPEN_OFFER));
}

static void test_setup_by_itself(void)
{
    // Pairing, offered once Wi-Fi works, waits for Standby to end; the Wi-Fi offer takes the screen from it.
    CHECK(!ui_layers_may_open(B(UI_LAYER_STANDBY), UI_LAYER_SETUP, UI_OPEN_OFFER));
    CHECK(ui_layers_may_open(B(UI_LAYER_STANDBY), UI_LAYER_SETUP, UI_OPEN_URGENT));
    // Neither comes over another set-up screen, the progress or the question.
    for (int how = UI_OPEN_OFFER; how <= UI_OPEN_URGENT; how++) {
        CHECK(!ui_layers_may_open(B(UI_LAYER_SETUP), UI_LAYER_SETUP, (ui_open_t)how));
        CHECK(!ui_layers_may_open(B(UI_LAYER_UPDATE), UI_LAYER_SETUP, (ui_open_t)how));
        CHECK(!ui_layers_may_open(B(UI_LAYER_ASK), UI_LAYER_SETUP, (ui_open_t)how));
        CHECK(ui_layers_may_open(B(UI_LAYER_NEEDS_YOU) | B(UI_LAYER_DIALOG), UI_LAYER_SETUP, (ui_open_t)how));
    }
}

static void test_who_closes_whom(void)
{
    CHECK(ui_layers_closes(UI_LAYER_UPDATE) == (B(UI_LAYER_STANDBY) | B(UI_LAYER_NEEDS_YOU)));
    CHECK(ui_layers_closes(UI_LAYER_ASK) == (B(UI_LAYER_STANDBY) | B(UI_LAYER_NEEDS_YOU)));
    CHECK(ui_layers_closes(UI_LAYER_SETUP) == (B(UI_LAYER_STANDBY) | B(UI_LAYER_NEEDS_YOU)));
    CHECK(ui_layers_closes(UI_LAYER_STANDBY) == (B(UI_LAYER_NEEDS_YOU) | B(UI_LAYER_DIALOG)));
    CHECK(ui_layers_closes(UI_LAYER_DIALOG) == 0 && ui_layers_closes(UI_LAYER_TOAST) == 0);
    CHECK(ui_layers_closes(UI_LAYER_NEEDS_YOU) == 0 && ui_layers_closes(UI_LAYER_WAKE) == 0);
    // Nothing closes the progress, the question or a set-up screen by coming up.
    for (int l = 0; l < UI_LAYER_COUNT; l++) {
        CHECK(!(ui_layers_closes(l) & (B(UI_LAYER_UPDATE) | B(UI_LAYER_ASK) | B(UI_LAYER_SETUP))));
    }
}

static void test_standby_hold(void)
{
    CHECK(!ui_layers_holds_standby(0));
    CHECK(ui_layers_holds_standby(B(UI_LAYER_SETUP)) && ui_layers_holds_standby(B(UI_LAYER_PERF)));
    // A dialog, a toast, "Needs you" don't hold it: Standby closes them (or waits, for the progress).
    CHECK(!ui_layers_holds_standby(B(UI_LAYER_DIALOG) | B(UI_LAYER_TOAST) | B(UI_LAYER_NEEDS_YOU)));
    // Standby by itself is blocked by what holds it, and by the progress and the question.
    CHECK(ui_layers_may_open(0, UI_LAYER_STANDBY, UI_OPEN_OFFER));
    CHECK(!ui_layers_may_open(B(UI_LAYER_SETUP), UI_LAYER_STANDBY, UI_OPEN_OFFER));
    CHECK(!ui_layers_may_open(B(UI_LAYER_PERF), UI_LAYER_STANDBY, UI_OPEN_OFFER));
    CHECK(!ui_layers_may_open(B(UI_LAYER_UPDATE), UI_LAYER_STANDBY, UI_OPEN_OFFER));
    CHECK(!ui_layers_may_open(B(UI_LAYER_ASK), UI_LAYER_STANDBY, UI_OPEN_OFFER));
}

int main(void)
{
    test_order();
    test_asked_always_opens();
    test_needs_you_waits_for_whatever_has_the_screen();
    test_setup_by_itself();
    test_who_closes_whom();
    test_standby_hold();
    printf("test_layers: %d checks passed\n", checks);
    return 0;
}
