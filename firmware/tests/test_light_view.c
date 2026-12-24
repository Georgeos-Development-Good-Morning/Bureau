// The light view (main/ui_light_view.c): how a light reads on the board and what a tap on it
// asks, from a light and its tap ledger entry. A table of light + tap -> caption / tone /
// control, then the tap rules (the group rule, All off, explaining), the header and the Edit
// sheet's rows. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_light_view.h"
#include "ui_model.h"

// ui_text.c (the reasons) reads its settings from the model: an empty one here.
ui_model_t g_ui;

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// ---- lights ----------------------------------------------------------------------------------
static ui_light_t plain(int on, int bri)
{
    ui_light_t l = {.id = "desk", .name = "Desk", .on = on, .brightness = bri, .link = UI_LINK_OK,
                    .color = -1, .kelvin = -1};
    return l;
}
static ui_light_t away(int link, bool bt)
{
    ui_light_t l = plain(-1, -1);
    l.link = link;
    l.bluetooth = bt;
    return l;
}
static ui_light_t apple(bool on_off)  // a switch whose state can't be known
{
    ui_light_t l = plain(-1, -1);
    l.can_on_off = on_off;
    return l;
}
static ui_light_t group(int on, int count, int lit, int missing)
{
    ui_light_t l = plain(on, -1);
    l.group_count = (uint8_t)count;
    l.group_on = (uint8_t)lit;
    l.group_missing = (uint8_t)missing;
    return l;
}
static ui_light_t govee(int on)  // takes colours and has scenes of its own
{
    ui_light_t l = plain(on, 60);
    l.can_color = true;
    l.n_scenes = 2;
    return l;
}

// ---- taps ------------------------------------------------------------------------------------
static const ui_tap_t NONE = {0};
static ui_tap_t tap(int state, int verb, int on, int32_t arg)
{
    ui_tap_t t = {.state = (uint8_t)state, .verb = verb, .on = on, .arg = arg};
    return t;
}
static ui_tap_t refused(int verb, const char *reason)
{
    ui_tap_t t = tap(TAP_FAILED, verb, -1, 0);
    t.refused = true;
    snprintf(t.reason, sizeof(t.reason), "%s", reason);
    return t;
}
static ui_tap_t scene_sent(const char *label)
{
    ui_tap_t t = tap(TAP_SENT, TAP_SCENE, -1, 0);
    snprintf(t.label, sizeof(t.label), "%s", label);
    return t;
}

// ---- the table -------------------------------------------------------------------------------
typedef struct {
    const char *what;
    ui_light_t l;
    ui_tap_t t;
    const char *caption;
    int tone, control;
    const char *power;  // UI_LIGHT_CTRL_POWER only
} row_t;

static void test_table(void)
{
    const row_t rows[] = {
        // What the companion says.
        {"off, dimmable", plain(0, 40), NONE, "Off", UI_LIGHT_TONE_PLAIN, UI_LIGHT_CTRL_BAR, NULL},
        {"on, dimmable", plain(1, 80), NONE, "On · 80 %", UI_LIGHT_TONE_HI, UI_LIGHT_CTRL_BAR, NULL},
        {"on, no level", plain(1, -1), NONE, "On", UI_LIGHT_TONE_HI, UI_LIGHT_CTRL_POWER, "Turn off"},
        {"off, no level", plain(0, -1), NONE, "Off", UI_LIGHT_TONE_PLAIN, UI_LIGHT_CTRL_POWER, "Turn on"},
        {"unverifiable", apple(false), NONE, "Unverifiable", UI_LIGHT_TONE_UNKNOWN, UI_LIGHT_CTRL_POWER, "Switch"},
        {"unverifiable, on/off", apple(true), NONE, "Unverifiable", UI_LIGHT_TONE_UNKNOWN, UI_LIGHT_CTRL_ON_OFF, NULL},
        {"searching", away(UI_LINK_SEARCHING, false), NONE, "Searching…", UI_LIGHT_TONE_STALE, UI_LIGHT_CTRL_NONE, NULL},
        {"not responding", away(UI_LINK_UNREACHABLE, false), NONE, "Not responding", UI_LIGHT_TONE_STALE,
         UI_LIGHT_CTRL_NONE, NULL},
        // Groups: how the members stand, and what the button will ask.
        {"group, all on", group(1, 2, 2, 0), NONE, "On", UI_LIGHT_TONE_HI, UI_LIGHT_CTRL_POWER, "Turn off"},
        {"group, 1 of 2", group(1, 2, 1, 0), NONE, "1 of 2 on", UI_LIGHT_TONE_HI, UI_LIGHT_CTRL_POWER, "Turn on"},
        {"group, all off", group(0, 2, 0, 0), NONE, "Off", UI_LIGHT_TONE_PLAIN, UI_LIGHT_CTRL_POWER, "Turn on"},
        {"group, 1 away, others on", group(1, 3, 2, 1), NONE, "1 not responding", UI_LIGHT_TONE_STALE,
         UI_LIGHT_CTRL_POWER, "Turn off"},
        {"group, 1 away, 1 of 2 on", group(1, 3, 1, 1), NONE, "1 not responding", UI_LIGHT_TONE_STALE,
         UI_LIGHT_CTRL_POWER, "Turn on"},
        {"group, none answers", away(UI_LINK_UNREACHABLE, false), NONE, "Not responding", UI_LIGHT_TONE_STALE,
         UI_LIGHT_CTRL_NONE, NULL},
        {"group, its state unknown", group(-1, 2, 0, 0), NONE, "Unverifiable", UI_LIGHT_TONE_UNKNOWN,
         UI_LIGHT_CTRL_POWER, "Switch"},
        {"group, 1 away, none on", group(0, 3, 0, 1), NONE, "1 not responding", UI_LIGHT_TONE_STALE,
         UI_LIGHT_CTRL_POWER, "Turn on"},
        // What was asked, over what the companion says.
        {"turning on", plain(0, 40), tap(TAP_PENDING, TAP_TOGGLE, 1, 0), "Turning on…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_BAR, NULL},
        {"turning off", plain(1, 40), tap(TAP_PENDING, TAP_SET, 0, 0), "Turning off…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_BAR, NULL},
        {"sending (unknown)", apple(false), tap(TAP_PENDING, TAP_TOGGLE, -1, 0), "Sending…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_POWER, "Switch"},
        {"sending a scene", govee(1), tap(TAP_PENDING, TAP_SCENE, -1, 0), "Sending…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_BAR, NULL},
        {"switch turning on", apple(true), tap(TAP_PENDING, TAP_SET, 1, 0), "Turning on…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_ON_OFF, NULL},
        {"setting a level", plain(0, 40), tap(TAP_PENDING, TAP_BRI, 1, 75), "Setting 75 %…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_BAR, NULL},
        {"setting a colour", govee(1), tap(TAP_PENDING, TAP_RGB, -1, 0xFF7A00), "Setting colour…",
         UI_LIGHT_TONE_PENDING, UI_LIGHT_CTRL_BAR, NULL},
        {"setting a white", govee(1), tap(TAP_PENDING, TAP_CT, -1, 2700), "Setting white…", UI_LIGHT_TONE_PENDING,
         UI_LIGHT_CTRL_BAR, NULL},
        {"timed out", plain(0, 40), tap(TAP_FAILED, TAP_TOGGLE, 1, 0), "No response", UI_LIGHT_TONE_FAILED,
         UI_LIGHT_CTRL_BAR, NULL},
        {"refused with a reason", govee(1), refused(TAP_RGB, "timed out"), "Failed · timed out",
         UI_LIGHT_TONE_FAILED, UI_LIGHT_CTRL_BAR, NULL},
        {"refused, no reason", govee(1), refused(TAP_SCENE, ""), "Failed", UI_LIGHT_TONE_FAILED, UI_LIGHT_CTRL_BAR,
         NULL},
        {"sent (unknown)", apple(false), tap(TAP_SENT, TAP_TOGGLE, -1, 0), "Sent", UI_LIGHT_TONE_PLAIN,
         UI_LIGHT_CTRL_POWER, "Switch"},
        {"scene sent", govee(1), scene_sent("Sunrise"), "Sunrise · Sent", UI_LIGHT_TONE_PLAIN, UI_LIGHT_CTRL_BAR,
         NULL},
        {"group refused", group(1, 2, 2, 0), refused(TAP_SET, "1 of 2 failed"), "Failed · 1 of 2 failed",
         UI_LIGHT_TONE_FAILED, UI_LIGHT_CTRL_POWER, "Turn off"},
        // A request to a light that went away still reads as asked.
        {"pending, then searching", away(UI_LINK_SEARCHING, false), tap(TAP_PENDING, TAP_TOGGLE, 1, 0),
         "Turning on…", UI_LIGHT_TONE_PENDING, UI_LIGHT_CTRL_NONE, NULL},
    };
    for (size_t k = 0; k < sizeof(rows) / sizeof(rows[0]); k++) {
        const row_t *r = &rows[k];
        ui_light_view_t v;
        ui_light_view(&r->l, &r->t, true, &v);
        if (strcmp(v.caption, r->caption) != 0 || v.tone != r->tone || v.control != r->control ||
            (r->power && strcmp(v.power_text, r->power) != 0)) {
            fprintf(stderr, "row \"%s\": caption \"%s\" tone %d control %d power \"%s\"\n", r->what, v.caption,
                    v.tone, v.control, v.power_text);
        }
        CHECK(strcmp(v.caption, r->caption) == 0);
        CHECK(v.tone == r->tone);
        CHECK(v.control == r->control);
        if (r->power) CHECK(strcmp(v.power_text, r->power) == 0);
        // An away light, and only one, says what to do instead of offering a control.
        CHECK((v.hint != NULL) == (r->control == UI_LIGHT_CTRL_NONE));
        CHECK(v.pending == (r->t.state == TAP_PENDING));
    }
}

// ---- the rest of a light's view --------------------------------------------------------------
static void test_details(void)
{
    ui_light_view_t v;
    // Hints name the way the light is reached.
    ui_light_t l = away(UI_LINK_SEARCHING, false);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.away && !v.mark && strcmp(v.hint, "Looking for it on your network.") == 0);
    l = away(UI_LINK_SEARCHING, true);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(strcmp(v.hint, "Looking for it over Bluetooth.") == 0);
    l = away(UI_LINK_UNREACHABLE, false);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.away && v.mark && strstr(v.hint, "LAN Control") != NULL);
    l = away(UI_LINK_UNREACHABLE, true);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(strstr(v.hint, "near the computer") != NULL);
    // A light that reports its state but can't be reached for a moment is no "unknown" light.
    l = plain(1, 50);
    l.link = UI_LINK_UNREACHABLE;
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.lit && !v.unknown && !v.away && !v.mark && v.control == UI_LIGHT_CTRL_BAR);

    // Colours and scenes: offered while the computer is there and the light answers.
    l = govee(1);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.looks && ui_light_has_looks(&l, true) && ui_light_scene_count(&l) == 2);
    ui_light_view(&l, &NONE, false, &v);
    CHECK(!v.looks);
    l.link = UI_LINK_SEARCHING;
    CHECK(!ui_light_has_looks(&l, true));
    // A group's scenes belong to one lamp: never offered. With no colours it has nothing to offer.
    l = group(1, 2, 2, 0);
    l.n_scenes = 3;
    CHECK(ui_light_scene_count(&l) == 0 && !ui_light_has_looks(&l, true));
    l.can_color = true;
    CHECK(ui_light_has_looks(&l, true));
    // A scene button has no state and no looks; a plain light without colours or scenes neither.
    l = plain(-1, -1);
    l.scene = true;
    ui_light_view(&l, &NONE, true, &v);
    CHECK(!v.lit && !v.unknown && !v.away && !v.mark && !v.looks);
    l = plain(1, 50);
    CHECK(!ui_light_has_looks(&l, true));
    // On / Off never sits beside a colour button.
    l = apple(true);
    l.can_color = true;
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.control == UI_LIGHT_CTRL_ON_OFF && !v.looks);

    // The colour button breathes for a colour or a white, not for a level.
    l = govee(1);
    ui_tap_t t = tap(TAP_PENDING, TAP_RGB, -1, 0x00FF00);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.look_pending);
    t = tap(TAP_PENDING, TAP_BRI, 1, 30);
    ui_light_view(&l, &t, true, &v);
    CHECK(!v.look_pending);

    // The bar: the reported level, the asked one while pending (drawn lit), never below 1.
    l = plain(0, 40);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.level == 40 && !v.level_lit);
    t = tap(TAP_PENDING, TAP_BRI, 1, 75);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.level == 75 && v.level_lit);
    t = tap(TAP_FAILED, TAP_BRI, 1, 75);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.level == 40 && !v.level_lit);
    l = plain(1, 0);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.level == 1 && v.level_lit);

    // On / Off: the one just asked stands out while pending or sent, not after a failure.
    l = apple(true);
    ui_light_view(&l, &NONE, true, &v);
    CHECK(v.asked == -1);
    t = tap(TAP_PENDING, TAP_SET, 1, 0);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.asked == 1);
    t = tap(TAP_SENT, TAP_SET, 0, 0);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.asked == 0);
    t = tap(TAP_FAILED, TAP_SET, 0, 0);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.asked == -1);
    t = tap(TAP_PENDING, TAP_TOGGLE, -1, 0);
    ui_light_view(&l, &t, true, &v);
    CHECK(v.asked == -1);
}

// ---- what a tap asks -------------------------------------------------------------------------
static void test_taps(void)
{
    ui_light_t l = plain(0, 40);
    ui_light_tap_t a = ui_light_tap(&l);
    CHECK(a.what == UI_LIGHT_TAP_ASK && a.verb == TAP_TOGGLE && a.on == 1);
    l = plain(1, 40);
    a = ui_light_tap(&l);
    CHECK(a.what == UI_LIGHT_TAP_ASK && a.verb == TAP_TOGGLE && a.on == 0);
    l = apple(false);  // a toggle that can't say which way it goes
    a = ui_light_tap(&l);
    CHECK(a.what == UI_LIGHT_TAP_ASK && a.verb == TAP_TOGGLE && a.on == -1);
    l = apple(true);  // the buttons decide
    CHECK(ui_light_tap(&l).what == UI_LIGHT_TAP_CHOOSE);
    l = away(UI_LINK_SEARCHING, false);
    CHECK(ui_light_tap(&l).what == UI_LIGHT_TAP_EXPLAIN);
    l = away(UI_LINK_UNREACHABLE, false);
    l.can_on_off = true;  // away wins over the buttons: they aren't shown
    CHECK(ui_light_tap(&l).what == UI_LIGHT_TAP_EXPLAIN);

    // A group is never toggled: "off" when every member that answers is on, else "on".
    struct {
        ui_light_t l;
        int on;
    } groups[] = {
        {group(1, 2, 2, 0), 0},  // all on
        {group(1, 2, 1, 0), 1},  // 1 of 2: on
        {group(0, 2, 0, 0), 1},  // all off
        {group(1, 3, 2, 1), 0},  // all that answer are on
        {group(1, 3, 1, 1), 1},
        {group(-1, 2, 0, 2), 1},  // none answers (none on): "on"
    };
    for (size_t k = 0; k < sizeof(groups) / sizeof(groups[0]); k++) {
        int verb = TAP_TOGGLE, on = -1;
        ui_light_group_rule(&groups[k].l, &verb, &on);
        CHECK(verb == TAP_SET && on == groups[k].on);
    }
    // Anything but a toggle, and any plain light, is left as asked.
    ui_light_t g = group(1, 2, 2, 0);
    int verb = TAP_BRI, on = 1;
    ui_light_group_rule(&g, &verb, &on);
    CHECK(verb == TAP_BRI && on == 1);
    verb = TAP_SET, on = 1;
    ui_light_group_rule(&g, &verb, &on);
    CHECK(verb == TAP_SET && on == 1);
    l = plain(1, 40);
    verb = TAP_TOGGLE, on = 0;
    ui_light_group_rule(&l, &verb, &on);
    CHECK(verb == TAP_TOGGLE && on == 0);

    // All off: "off" where the companion takes it, a toggle only for a light known to be on.
    verb = -1;
    l = plain(1, 40);
    CHECK(ui_light_all_off(&l, false, &verb) && verb == TAP_TOGGLE);
    CHECK(!ui_light_all_off(&l, true, &verb));  // being asked something already
    l = plain(0, 40);
    CHECK(!ui_light_all_off(&l, false, &verb));
    l = apple(false);
    CHECK(!ui_light_all_off(&l, false, &verb));  // a toggle could turn it on
    l = apple(true);
    CHECK(ui_light_all_off(&l, false, &verb) && verb == TAP_SET);
    l = plain(0, 40);
    l.can_on_off = true;
    CHECK(!ui_light_all_off(&l, false, &verb));
    l.on = 1;
    CHECK(ui_light_all_off(&l, false, &verb) && verb == TAP_SET);
    l = away(UI_LINK_UNREACHABLE, false);
    l.can_on_off = true;
    CHECK(!ui_light_all_off(&l, false, &verb));
    g = group(1, 2, 1, 0);
    CHECK(ui_light_all_off(&g, false, &verb) && verb == TAP_SET);
    g = group(0, 2, 0, 0);
    CHECK(!ui_light_all_off(&g, false, &verb));
    l = plain(1, -1);
    l.scene = true;
    CHECK(!ui_light_all_off(&l, false, &verb));

    // Why an away light sends nothing.
    char buf[96];
    bool searching = false;
    l = plain(0, 40);
    CHECK(!ui_light_explain(&l, buf, sizeof(buf), &searching));
    l = apple(false);
    CHECK(!ui_light_explain(&l, buf, sizeof(buf), &searching));
    l = away(UI_LINK_SEARCHING, false);
    CHECK(ui_light_explain(&l, buf, sizeof(buf), &searching) && searching &&
          strcmp(buf, "Still looking for Desk") == 0);
    l = away(UI_LINK_UNREACHABLE, false);
    CHECK(ui_light_explain(&l, buf, sizeof(buf), &searching) && !searching && strcmp(buf, "Desk isn't responding") == 0);
}

// ---- the header ------------------------------------------------------------------------------
static void test_tally(void)
{
    char buf[80];
    ui_light_t ls[6] = {plain(1, 40), plain(0, 40), away(UI_LINK_UNREACHABLE, false), away(UI_LINK_SEARCHING, false),
                        apple(false), plain(-1, -1)};
    ls[5].scene = true;
    ui_lights_tally_t t = ui_lights_tally(ls, 6);
    CHECK(t.lights == 5 && t.scenes == 1 && t.on == 1 && t.known == 2 && t.lost == 1);  // the switch that never says is not counted
    ui_lights_tally_text(&t, buf, sizeof(buf));
    CHECK(strcmp(buf, "1 of 2 on · 1 not responding") == 0);
    t = ui_lights_tally(ls, 2);
    ui_lights_tally_text(&t, buf, sizeof(buf));
    CHECK(strcmp(buf, "1 of 2 on") == 0);
    t = ui_lights_tally(ls + 2, 1);  // every light away: only how many aren't responding
    ui_lights_tally_text(&t, buf, sizeof(buf));
    CHECK(strcmp(buf, "1 not responding") == 0);
    t = ui_lights_tally(ls + 3, 1);  // being looked for: nothing to say yet
    ui_lights_tally_text(&t, buf, sizeof(buf));
    CHECK(strcmp(buf, "") == 0);
    t = ui_lights_tally(ls, 0);
    ui_lights_tally_text(&t, buf, sizeof(buf));
    CHECK(t.lights == 0 && strcmp(buf, "") == 0);
}

// ---- the Edit sheet --------------------------------------------------------------------------
static void test_entries(void)
{
    ui_light_entry_t shown = {.id = "desk", .name = "Desk"}, hidden = {.id = "hall", .name = "Hall", .hidden = true};
    ui_vis_tap_t none = {0}, hiding = {.state = TAP_PENDING, .want_hidden = true},
                 showing = {.state = TAP_PENDING, .want_hidden = false}, timeout = {.state = TAP_FAILED},
                 refused = {.state = TAP_FAILED, .refused = true};
    ui_light_entry_view_t e;
    ui_light_entry_view(&shown, &none, "", &e);
    CHECK(e.shown && !e.pending && e.detail[0] == 0 && e.tone == UI_LIGHT_TONE_PLAIN);
    ui_light_entry_view(&hidden, &none, "", &e);
    CHECK(!e.shown);
    // A pending request counts as answered for what is shown.
    ui_light_entry_view(&shown, &hiding, "", &e);
    CHECK(!e.shown && e.pending && strcmp(e.detail, "Hiding…") == 0 && e.tone == UI_LIGHT_TONE_PENDING);
    CHECK(!ui_light_entry_shown(&shown, &hiding) && ui_light_entry_shown(&hidden, &showing));
    ui_light_entry_view(&hidden, &showing, "", &e);
    CHECK(e.shown && strcmp(e.detail, "Showing…") == 0);
    // Failures show what the companion last said, with why.
    ui_light_entry_view(&hidden, &timeout, "board full", &e);
    CHECK(!e.shown && strcmp(e.detail, "No response") == 0 && e.tone == UI_LIGHT_TONE_FAILED);
    ui_light_entry_view(&hidden, &refused, "board full", &e);
    CHECK(strcmp(e.detail, "Board full") == 0 && e.tone == UI_LIGHT_TONE_FAILED);
    ui_light_entry_view(&hidden, &refused, "", &e);
    CHECK(strcmp(e.detail, "Failed") == 0);
    ui_light_entry_view(&hidden, &refused, NULL, &e);
    CHECK(strcmp(e.detail, "Failed") == 0);
}

int main(void)
{
    test_table();
    test_details();
    test_taps();
    test_tally();
    test_entries();
    printf("light view tests passed (%d checks)\n", checks);
    return 0;
}
