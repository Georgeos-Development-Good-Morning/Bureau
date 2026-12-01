// Tests for the pure part of saved settings (main/settings.h): number settings read back
// from what any firmware saved (fewer, more, out of range), and the defaults. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>

#include "settings.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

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
    CHECK(!s.on[SET_DEBUG] && SET_DEBUG == 32 && SET_COUNT == 33);  // the debug pages: off by default, second word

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
