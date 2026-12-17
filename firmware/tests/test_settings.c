// Tests for the pure part of saved settings (main/settings.h): number settings read back
// from what any firmware saved (fewer, more, out of range), and the defaults. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "settings.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static bool settings_defaults_probe(int i)
{
    settings_t d;
    settings_defaults(&d);
    return d.on[i];
}

int main(void)
{
    settings_t s;
    settings_defaults(&s);
    // Defaults: full brightness, a dim night, sounds on, no touch clicks.
    CHECK(s.num[SETN_BRIGHTNESS] == 100 && s.num[SETN_NIGHT_BRIGHTNESS] == 20 && s.num[SETN_VOLUME] == 60);
    CHECK(s.on[SET_SOUND] && s.on[SET_SOUND_CLAUDE] && !s.on[SET_SOUND_TOUCH]);
    CHECK(SET_COUNT <= 64 && SET_SOUND == 26);  // appended after the 26 older bits, in order
    CHECK(s.on[SET_CLAUDE_ALERTS] && SET_CLAUDE_ALERTS == 29);  // on by default, appended
    CHECK(s.on[SET_TAB_WEATHER] && SET_TAB_WEATHER == 30);  // on by default, appended
    CHECK(s.on[SET_CONFIRM_UPDATES] && SET_CONFIRM_UPDATES == 31);  // firmware needs a tap by default
    CHECK(!s.on[SET_DEBUG] && SET_DEBUG == 32);  // the debug pages: off by default, second word
    CHECK(!s.on[SET_AZERTY] && SET_AZERTY == 33);  // the on-screen keyboards: QWERTY by default
    CHECK(s.on[SET_CLAUDE_FULL] && SET_CLAUDE_FULL == 34 && SET_COUNT == 35);
    CHECK(SETTINGS_INFO[SET_CLAUDE_FULL].parent == SET_CLAUDE_ALERTS);

    // Every switch has a row in SETTINGS_INFO, and the rows are consistent: a parent comes
    // earlier, a switch without a name is a page's (the dock lists them), sections are known.
    for (int i = 0; i < SET_COUNT; i++) {
        const settings_info_t *r = &SETTINGS_INFO[i];
        CHECK(r->parent < i && r->parent >= -1);
        CHECK(r->section <= SETS_COMPUTER);
        if (!r->name) CHECK(r->hint == NULL);
        CHECK(settings_defaults_probe(i) == r->on);
    }
    // Positions the saved bits depend on: never move.
    CHECK(SET_HOME_WEATHER == 0 && SET_TAB_SHORTCUTS == 5 && SET_THEME_FROST == 19 && SET_DND == 23);
    CHECK(SETTINGS_INFO[SET_NIGHT_OFF].hint && strstr(SETTINGS_INFO[SET_NIGHT_OFF].hint, "23:00 to 7:00"));
    // The morning summary's hours: 6 to 10 until chosen, appended, and never an empty window.
    CHECK(SETN_STANDBY_MIN == 4 && SETN_MORNING_START == 5 && SETN_MORNING_END == 6 && SETN_COUNT == 7);
    CHECK(s.dnd_hold == 0);
    CHECK(s.num[SETN_MORNING_START] == 6 && s.num[SETN_MORNING_END] == 10);
    CHECK(SETTINGS_NUM_RANGE[SETN_MORNING_START].max < SETTINGS_NUM_RANGE[SETN_MORNING_END].min);
    CHECK(SETTINGS_INFO[SET_CLAUDE_ALERTS].parent == SET_TAB_CLAUDE && SETTINGS_INFO[SET_SOUND_TOUCH].parent == SET_SOUND);

    // Saving and reading back: pack, then unpack, is the identity.
    settings_t a, b;
    settings_defaults(&a);
    a.on[SET_DEBUG] = true;
    a.on[SET_HOME_WEATHER] = false;
    a.on[SET_FAHRENHEIT] = true;
    uint64_t bits = settings_pack(&a);
    CHECK((bits >> SET_DEBUG & 1) && !(bits & 1) && (bits >> SET_FAHRENHEIT & 1));
    settings_defaults(&b);
    settings_unpack(&b, bits, SET_COUNT);
    CHECK(memcmp(a.on, b.on, sizeof(a.on)) == 0);

    // What storage held becomes a count and the bits.
    settings_saved_t sv = {.have_lo = true, .have_count = true, .have_hi = true,
                           .lo = (uint32_t)bits, .hi = (uint32_t)(bits >> 32), .count = SET_COUNT};
    uint64_t got;
    CHECK(settings_migrate(&sv, &got) == SET_COUNT && got == bits);
    // Nothing saved yet, or the count lost: nothing to apply, defaults stay.
    settings_saved_t none = {0};
    CHECK(settings_migrate(&none, &got) == 0 && got == 0);
    settings_saved_t nocount = {.have_lo = true, .lo = 0xFFFFFFFFu};
    CHECK(settings_migrate(&nocount, &got) == 0);
    // The second word lost: only the first 32 are believed.
    sv.have_hi = false;
    CHECK(settings_migrate(&sv, &got) == 32 && got == (uint64_t)(uint32_t)bits);

    // From an older firmware with fewer switches (the 26 first ones): the later switches keep
    // their defaults, here "Confirm updates" on and "Debug" off, whatever the bits above said.
    settings_t old;
    settings_defaults(&old);
    old.on[SET_THEME_FROST] = false;
    uint64_t old_bits = 0;
    for (int i = 0; i < 26; i++) old_bits |= (uint64_t)((i % 3) == 0) << i;  // some pattern
    settings_saved_t o = {.have_lo = true, .have_count = true, .lo = (uint32_t)old_bits, .count = 26};
    int n = settings_migrate(&o, &got);
    CHECK(n == 26);
    settings_unpack(&old, got, n);
    for (int i = 0; i < 26; i++) CHECK(old.on[i] == ((i % 3) == 0));
    CHECK(old.on[SET_SOUND] == SETTINGS_INFO[SET_SOUND].on && old.on[SET_CLAUDE_ALERTS] && old.on[SET_TAB_WEATHER]);
    CHECK(old.on[SET_CONFIRM_UPDATES] && !old.on[SET_DEBUG]);
    // From a firmware with 32 (no second word): the switch added since keeps its default.
    settings_t f32;
    settings_defaults(&f32);
    settings_saved_t t = {.have_lo = true, .have_count = true, .lo = 0xFFFFFFFFu, .count = 32};
    n = settings_migrate(&t, &got);
    settings_unpack(&f32, got, n);
    CHECK(n == 32 && !f32.on[SET_DEBUG] && f32.on[SET_CONFIRM_UPDATES]);
    // From a newer firmware with more: the extra bits are ignored.
    settings_t nw;
    settings_defaults(&nw);
    settings_unpack(&nw, ~(uint64_t)0, 64);
    CHECK(nw.on[SET_DEBUG] && nw.on[SET_COUNT - 1]);

    // Nothing saved (a firmware from before number settings): defaults stay.
    settings_nums_apply(&s, NULL, 0);
    CHECK(s.num[SETN_BRIGHTNESS] == 100 && s.num[SETN_VOLUME] == 60);

    // An older firmware saved only the first one: the rest keep their defaults.
    const uint8_t one[] = {55};
    settings_nums_apply(&s, one, sizeof(one));
    CHECK(s.num[SETN_BRIGHTNESS] == 55 && s.num[SETN_NIGHT_BRIGHTNESS] == 20 && s.num[SETN_VOLUME] == 60);

    // Out of range (a corrupt blob, or a range narrowed later): clamped, never 0 % brightness.
    const uint8_t bad[] = {0, 255, 101};
    settings_nums_apply(&s, bad, sizeof(bad));
    CHECK(s.num[SETN_BRIGHTNESS] == 10 && s.num[SETN_NIGHT_BRIGHTNESS] == 100 && s.num[SETN_VOLUME] == 100);
    const uint8_t mute[] = {10, 10, 0};
    settings_nums_apply(&s, mute, sizeof(mute));
    CHECK(s.num[SETN_BRIGHTNESS] == 10 && s.num[SETN_NIGHT_BRIGHTNESS] == 10 && s.num[SETN_VOLUME] == 0);

    // A newer firmware saved more: the extra bytes are ignored.
    uint8_t more[32];
    for (int i = 0; i < 32; i++) more[i] = 70;
    settings_nums_apply(&s, more, sizeof(more));
    CHECK(s.num[SETN_BRIGHTNESS] == 70 && s.num[SETN_NIGHT_BRIGHTNESS] == 70 && s.num[SETN_VOLUME] == 70);

    CHECK(settings_num_clamp(-1, 50) == 0 && settings_num_clamp(SETN_COUNT, 50) == 0);
    CHECK(settings_num_clamp(SETN_BRIGHTNESS, -5) == 10 && settings_num_clamp(SETN_VOLUME, 1000) == 100);
    for (int k = 0; k < SETN_COUNT; k++) {
        const settings_num_range_t *r = &SETTINGS_NUM_RANGE[k];
        CHECK(r->min <= r->def && r->def <= r->max && r->max > r->min);
    }
    printf("settings tests passed (%d checks)\n", checks);
    return 0;
}
