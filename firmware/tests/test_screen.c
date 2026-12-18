// The screen state (main/ui_screen.c): do not disturb, focus sessions, sleep, Standby opening
// and the backlight level, on a clock the test turns. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>

#include "ui_screen.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

#define S   1000u
#define MIN (60u * S)

// Defaults as a new board has them (settings.h): Standby after 2 minutes, never off when idle,
// "Sleep with PC" on, "Off at night" off. The computer is signed in, nobody touched it lately.
static ui_screen_in_t base(uint32_t now)
{
    return (ui_screen_in_t){
        .now = now,
        .online = true,
        .idle_ms = 10 * MIN,
        .sleep_with_pc = true,
        .standby_on = true,
        .idle_off_min = 0,
        .standby_min = 2,
    };
}

static void test_dnd_night_toggle(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    // Day, night schedule: quiet off.
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && !s.dnd);
    // The night starts: quiet on, by itself.
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && s.dnd);
    // Home's moon button: off for the rest of this night, nothing to save.
    CHECK(ui_screen_dnd_toggle(&s, UI_DND_NIGHT) == UI_DND_NIGHT);
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && !s.dnd);
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && !s.dnd);  // and it stays off
    // The night ends: the schedule takes over again (day: off; the override is gone).
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && !s.dnd && s.dnd_override == -1);
    // The next night it is on again.
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && s.dnd);

    // A toggle in the day lasts until the night starts, which turns it back to the schedule (on).
    ui_screen_init(&s);
    ui_screen_dnd_update(&s, UI_DND_NIGHT, false);
    ui_screen_dnd_toggle(&s, UI_DND_NIGHT);
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && s.dnd);
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && s.dnd && s.dnd_override == -1);
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && !s.dnd);

    // Settings picking a mode drops the override.
    ui_screen_init(&s);
    ui_screen_dnd_update(&s, UI_DND_NIGHT, true);
    ui_screen_dnd_toggle(&s, UI_DND_NIGHT);
    ui_screen_dnd_mode_set(&s);
    CHECK(s.dnd_override == -1 && ui_screen_dnd_compute(&s, UI_DND_NIGHT, true));
}

// "Just this night" outlives a restart: what is saved says which way and until when.
static void test_dnd_hold_over_a_restart(void)
{
    const int64_t NOW = 1796860800, END = NOW + 6 * 3600;  // the night ends in 6 hours
    ui_screen_t s;
    ui_screen_init(&s);
    CHECK(ui_screen_dnd_hold(&s, END) == 0);  // no override: nothing to save
    ui_screen_dnd_update(&s, UI_DND_NIGHT, true);
    ui_screen_dnd_toggle(&s, UI_DND_NIGHT);
    int64_t off = ui_screen_dnd_hold(&s, END);
    CHECK(off != 0 && ui_screen_dnd_hold(&s, 0) == 0);  // the clock isn't set: no end to save

    // A restart later that night: still off, and the first update doesn't drop it.
    ui_screen_init(&s);
    ui_screen_dnd_restore(&s, off, NOW + 3600, true);
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && !s.dnd);
    // The night ends as always, and the next one is quiet again.
    CHECK(!ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && s.dnd_override == -1);
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, true) && s.dnd);

    // The other way: quiet by day, until the night starts.
    ui_screen_init(&s);
    ui_screen_dnd_toggle(&s, UI_DND_NIGHT);
    int64_t on = ui_screen_dnd_hold(&s, END);
    ui_screen_init(&s);
    ui_screen_dnd_restore(&s, on, NOW, false);
    CHECK(ui_screen_dnd_update(&s, UI_DND_NIGHT, false) && s.dnd);

    // Over by the time the board is back (or a saved time that makes no sense): the schedule.
    const struct { int64_t hold, now; } gone[] = {{off, END}, {off, END + 86400}, {0, NOW}, {off, NOW - 30 * 86400}, {-5, NOW}};
    for (size_t i = 0; i < sizeof(gone) / sizeof(gone[0]); i++) {
        ui_screen_init(&s);
        ui_screen_dnd_restore(&s, gone[i].hold, gone[i].now, true);
        CHECK(s.dnd_override == -1 && ui_screen_dnd_compute(&s, UI_DND_NIGHT, true));
    }
}

static void test_dnd_modes(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    CHECK(!ui_screen_dnd_compute(&s, UI_DND_OFF, true));
    CHECK(ui_screen_dnd_compute(&s, UI_DND_ON, false));
    // Outside the night schedule the moon button switches between Off and On (saved).
    ui_screen_dnd_update(&s, UI_DND_OFF, false);
    CHECK(ui_screen_dnd_toggle(&s, UI_DND_OFF) == UI_DND_ON);
    ui_screen_dnd_update(&s, UI_DND_ON, false);
    CHECK(ui_screen_dnd_toggle(&s, UI_DND_ON) == UI_DND_OFF);
    // The override only counts under the night schedule.
    s.dnd_override = 1;
    CHECK(!ui_screen_dnd_compute(&s, UI_DND_OFF, false));
}

static void test_focus(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    CHECK(ui_screen_focus_left_s(&s, 0) == -1 && !ui_screen_focus_due(&s, 0));
    // A session is quiet whatever the mode, and only while it runs.
    uint32_t t0 = 5 * S;
    ui_screen_focus_start(&s, t0, 25);
    CHECK(ui_screen_dnd_update(&s, UI_DND_OFF, false) && s.dnd);
    CHECK(ui_screen_focus_left_s(&s, t0) == 25 * 60);
    CHECK(ui_screen_focus_left_s(&s, t0 + 1) == 25 * 60);           // rounded up
    CHECK(ui_screen_focus_left_s(&s, t0 + 25 * MIN - 1) == 1);
    CHECK(!ui_screen_focus_due(&s, t0 + 25 * MIN - 1));
    CHECK(ui_screen_focus_due(&s, t0 + 25 * MIN) && ui_screen_focus_left_s(&s, t0 + 25 * MIN) == 0);
    CHECK(ui_screen_focus_due(&s, t0 + 26 * MIN));                  // a late tick still ends it
    ui_screen_focus_end(&s);
    CHECK(!ui_screen_focus_due(&s, t0 + 26 * MIN) && ui_screen_focus_left_s(&s, t0 + 26 * MIN) == -1);
    CHECK(ui_screen_dnd_update(&s, UI_DND_OFF, false) && !s.dnd);
    // With quiet on anyway, the session ending changes nothing.
    ui_screen_focus_start(&s, 0, 1);
    ui_screen_dnd_update(&s, UI_DND_ON, false);
    ui_screen_focus_end(&s);
    CHECK(!ui_screen_dnd_update(&s, UI_DND_ON, false) && s.dnd);

    // Minutes are clamped to 1-180.
    ui_screen_focus_start(&s, 0, 0);
    CHECK(ui_screen_focus_left_s(&s, 0) == 60);
    ui_screen_focus_start(&s, 0, 999);
    CHECK(ui_screen_focus_left_s(&s, 0) == UI_FOCUS_MAX_MIN * 60);
    // The clock wraps.
    ui_screen_focus_start(&s, 0xFFFFFFFFu - 10 * S, 1);
    CHECK(ui_screen_focus_left_s(&s, 0xFFFFFFFFu) == 50 && !ui_screen_focus_due(&s, 20 * S));
    CHECK(ui_screen_focus_due(&s, 50 * S));

    // Finishing during Standby: it ends quietly; elsewhere, a celebration.
    CHECK(!ui_screen_focus_celebrates(true));
    CHECK(ui_screen_focus_celebrates(false));
}

// A 25-minute session, nobody touches the board, Standby opens after its 2 minutes, and the
// session runs out under it: quiet goes off, with no celebration, and Standby stays open.
static void test_focus_ends_during_standby(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 0);
    uint32_t t0 = 1000 * S;
    ui_screen_focus_start(&s, t0, 25);
    CHECK(ui_screen_dnd_update(&s, UI_DND_OFF, false) && s.dnd);
    ui_screen_in_t in = base(t0 + 2 * MIN + S);
    in.idle_ms = 2 * MIN + S;
    CHECK(ui_screen_sleep(&s, &in).open_standby);
    CHECK(!ui_screen_alert_wakes(&s, false, false));            // quiet while it runs
    in.standby_shown = true;
    in.now = t0 + 25 * MIN;
    in.idle_ms = 25 * MIN;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(!d.asleep && !d.open_standby);                        // Standby is up, the screen lit
    CHECK(ui_screen_focus_due(&s, in.now));
    ui_screen_focus_end(&s);
    CHECK(ui_screen_dnd_update(&s, UI_DND_OFF, false) && !s.dnd);
    CHECK(!ui_screen_focus_celebrates(in.standby_shown));
    CHECK(ui_screen_alert_wakes(&s, false, false));
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 80);
}

static void test_wake_hold_and_idle_off(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 0);
    ui_screen_in_t in = base(1000 * S);
    in.idle_off_min = 10;
    in.standby_on = false;
    // Ten minutes and a bit without a touch: dark.
    in.idle_ms = 10 * MIN + 1;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(d.asleep && d.changed && s.asleep);
    d = ui_screen_sleep(&s, &in);
    CHECK(d.asleep && !d.changed);                     // once
    // Exactly at the limit: still lit.
    ui_screen_init(&s);
    in.idle_ms = 10 * MIN;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    // A touch wakes it, and it stays lit for the wake hold whatever the rules say.
    in.idle_ms = 11 * MIN;
    ui_screen_sleep(&s, &in);
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 0);
    in.idle_ms = 0;
    d = ui_screen_sleep(&s, &in);
    CHECK(!d.asleep && d.changed);
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 80);
    in.off_at_night = true;
    in.night = true;
    in.idle_ms = UI_SCREEN_WAKE_HOLD_MS - 1;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.idle_ms = UI_SCREEN_WAKE_HOLD_MS;
    CHECK(ui_screen_sleep(&s, &in).asleep);            // the hold is over: off at night again
    // Something full-screen (performance mode, set-up) keeps idle-off away, not the night.
    ui_screen_init(&s);
    in = base(1000 * S);
    in.idle_off_min = 10;
    in.idle_ms = 60 * MIN;
    in.held = true;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.off_at_night = in.night = true;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    // Idle-off at 0 means never.
    ui_screen_init(&s);
    in = base(1000 * S);
    in.idle_ms = 0xFFFFFFF0u;
    in.standby_on = false;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
}

static void test_update_and_allow(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 0);
    ui_screen_in_t in = base(1000 * S);
    in.idle_off_min = 1;
    in.idle_ms = 30 * MIN;
    // An update in progress beats idle-off (and Standby).
    in.updating = true;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(!d.asleep && !d.open_standby);
    // ... and off at night, and the computer being away (it is the one sending it).
    in.off_at_night = in.night = true;
    in.online = false;
    in.now += 30 * MIN;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 20);     // lit at the night level
    // Done: the rules apply again.
    in.updating = false;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 0);

    // The "Allow?" question wakes a dark screen and keeps it lit; Standby does not cover it.
    in.asking = true;
    d = ui_screen_sleep(&s, &in);
    CHECK(!d.asleep && d.changed && !d.open_standby);
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 20);
    in.asking = false;
    d = ui_screen_sleep(&s, &in);
    CHECK(d.asleep && d.changed);
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 0);
}

static void test_sleep_with_pc(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 100 * S);
    ui_screen_in_t in = base(100 * S);
    in.standby_on = false;
    in.online = false;
    // Away from the start: the full five minutes first.
    in.now = 100 * S + UI_SCREEN_SLEEP_AFTER_MS;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.now += 1;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 0);
    // It comes back: lit at once.
    in.online = true;
    in.now += 5 * S;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(!d.asleep && d.changed);
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 80);
    // It goes away again: five minutes from the last time it was seen.
    uint32_t seen = in.now;
    in.online = false;
    in.now = seen + UI_SCREEN_SLEEP_AFTER_MS;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.now = seen + UI_SCREEN_SLEEP_AFTER_MS + 1;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    // With the setting off the computer does not matter.
    ui_screen_init(&s);
    ui_screen_start(&s, 0);
    in.sleep_with_pc = false;
    in.now = 60 * MIN;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    // Across the clock's wrap.
    ui_screen_init(&s);
    ui_screen_start(&s, 0xFFFFFFFFu - 1000);
    in.sleep_with_pc = true;
    in.now = UI_SCREEN_SLEEP_AFTER_MS - 2000;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.now = UI_SCREEN_SLEEP_AFTER_MS;
    CHECK(ui_screen_sleep(&s, &in).asleep);
}

static void test_follows_the_monitor(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 100 * S);
    ui_screen_in_t in = base(100 * S);
    in.standby_on = false;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    // The monitor goes off: dark at once, and it stays dark when the computer then goes to sleep.
    in.pc_display_off = true;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(d.asleep && d.changed && !d.wake);
    in.online = false;
    in.now += S;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    // A touch still lights it for a minute.
    in.idle_ms = 0;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.now += UI_SCREEN_WAKE_HOLD_MS;
    in.idle_ms = UI_SCREEN_WAKE_HOLD_MS;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    // The monitor comes on: awake, once, and counted as a touch so "Screen off" starts over.
    in.online = true;
    in.pc_display_off = false;
    in.idle_off_min = 5;
    in.idle_ms = 30 * MIN;
    d = ui_screen_sleep(&s, &in);
    CHECK(d.wake && !d.asleep && d.changed);
    in.idle_ms = 250;  // what the caller's trigger leaves
    in.now += 250;
    d = ui_screen_sleep(&s, &in);
    CHECK(!d.wake && !d.asleep && !d.changed);
    // Not in the hours the screen is off, nor with the setting off.
    in.pc_display_off = true;
    in.idle_ms = 30 * MIN;
    CHECK(ui_screen_sleep(&s, &in).asleep);
    in.off_at_night = in.night = true;
    in.pc_display_off = false;
    d = ui_screen_sleep(&s, &in);
    CHECK(!d.wake && d.asleep);
    ui_screen_init(&s);
    in = base(100 * S);
    in.sleep_with_pc = false;
    in.pc_display_off = true;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.pc_display_off = false;
    CHECK(!ui_screen_sleep(&s, &in).wake);
    // An update or the "Allow?" question stays lit.
    in.sleep_with_pc = in.pc_display_off = in.updating = true;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
    in.updating = false;
    in.asking = true;
    CHECK(!ui_screen_sleep(&s, &in).asleep);
}

#define DAY (24u * 60u * MIN)
// Nobody touches the board and the computer stays away for over 49.7 days: LVGL's idle time and
// the clock both come round, which used to light the screen for a minute (and five).
static void test_dark_past_the_clocks_wrap(void)
{
    for (int with_pc = 0; with_pc < 2; with_pc++) {
        ui_screen_t s;
        ui_screen_init(&s);
        const uint32_t t0 = 7 * DAY + 123;  // the last touch, and the last of the computer
        ui_screen_start(&s, t0);
        ui_screen_in_t in = base(t0);
        in.standby_on = false;
        in.online = false;
        in.sleep_with_pc = with_pc;
        in.idle_off_min = with_pc ? 0 : 10;
        bool dark = false;
        for (uint64_t ms = 0; ms < 110ull * DAY; ms += 20 * S) {
            in.now = (uint32_t)(t0 + ms);
            in.idle_ms = (uint32_t)(ms + ms / S % 4);  // read just after `now`: up to 3 ms more
            bool asleep = ui_screen_sleep(&s, &in).asleep;
            CHECK(asleep || !dark);
            dark = asleep;
        }
        CHECK(dark);
        // A touch still wakes it, and the rules start over from there.
        in.now += 5 * S;
        in.idle_ms = 0;
        CHECK(!ui_screen_sleep(&s, &in).asleep);
        in.now += 11 * MIN;
        in.idle_ms = 11 * MIN;
        CHECK(ui_screen_sleep(&s, &in).asleep);
    }
}

static void test_standby(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    ui_screen_start(&s, 0);
    ui_screen_in_t in = base(10 * S);
    in.idle_ms = 2 * MIN;
    CHECK(!ui_screen_sleep(&s, &in).open_standby);     // not before its minutes are up
    in.idle_ms = 2 * MIN + 1;
    CHECK(ui_screen_sleep(&s, &in).open_standby);
    in.standby_shown = true;
    CHECK(!ui_screen_sleep(&s, &in).open_standby);     // already open
    in.standby_shown = false;
    in.standby_on = false;
    CHECK(!ui_screen_sleep(&s, &in).open_standby);     // switched off in Settings
    in.standby_on = true;
    in.held = true;
    CHECK(!ui_screen_sleep(&s, &in).open_standby);     // performance mode, set-up, the self-test
    in.held = false;
    // The screen going dark wins over Standby, and a dark screen does not open it.
    in.idle_off_min = 2;
    ui_screen_decision_t d = ui_screen_sleep(&s, &in);
    CHECK(d.asleep && !d.open_standby);
    in.idle_off_min = 0;
    d = ui_screen_sleep(&s, &in);                      // waking up (the rule went away)...
    CHECK(!d.asleep && d.changed && !d.open_standby);  // ...is not where Standby opens
    CHECK(ui_screen_sleep(&s, &in).open_standby);      // the next time round it is
}

static void test_backlight_and_alerts(void)
{
    ui_screen_t s;
    ui_screen_init(&s);
    CHECK(ui_screen_backlight(&s, -1, false, 80, 20) == 80);   // day
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 20);    // night
    CHECK(ui_screen_backlight(&s, 55, true, 80, 20) == 55);    // a slider being dragged
    s.asleep = true;
    CHECK(ui_screen_backlight(&s, 55, false, 80, 20) == 0);    // dark wins over the slider
    // After an idle-off and a touch: lit again at the level of the hour.
    ui_screen_start(&s, 0);
    ui_screen_in_t in = base(10 * S);
    in.idle_ms = 0;
    ui_screen_sleep(&s, &in);
    CHECK(ui_screen_backlight(&s, -1, true, 80, 20) == 20);

    // A Claude question lights the screen, but not under do not disturb or "Off at night".
    ui_screen_init(&s);
    CHECK(ui_screen_alert_wakes(&s, false, false));
    CHECK(ui_screen_alert_wakes(&s, true, false));             // off at night, but it is day
    CHECK(!ui_screen_alert_wakes(&s, true, true));
    ui_screen_dnd_update(&s, UI_DND_ON, false);
    CHECK(!ui_screen_alert_wakes(&s, false, false));
}

int main(void)
{
    test_dnd_night_toggle();
    test_dnd_hold_over_a_restart();
    test_dnd_modes();
    test_focus();
    test_focus_ends_during_standby();
    test_wake_hold_and_idle_off();
    test_update_and_allow();
    test_sleep_with_pc();
    test_follows_the_monitor();
    test_dark_past_the_clocks_wrap();
    test_standby();
    test_backlight_and_alerts();
    printf("screen: %d checks passed\n", checks);
    return 0;
}
