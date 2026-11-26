// Sounds: a few short chimes, synthesised once at start-up into the LVGL heap (PSRAM on the
// board), so no audio files are needed. Only on boards with a speaker (BOARD_CAP_SPEAKER);
// elsewhere nothing is made and every call does nothing.
//
//   attention  two rising notes (A5, D6): a Claude Code session needs approval
//   tap        a 15 ms click (Touch clicks, off by default)
//   alarm      three beeps and a pause, one second; whoever needs an alarm repeats it
//   done       one soft note: a setting was confirmed (the volume slider's preview)
//   test       a plain 1 kHz tone for the hardware test
//
// Calm by design: nothing plays for a failed media action or shortcut, nothing under do not
// disturb, nothing when Sounds is off.
#include <math.h>
#include <string.h>

#include "board_caps.h"
#include "ui_internal.h"

#define RATE 16000  // Hz, mono: plenty for chimes, and a small buffer

typedef struct {
    int16_t *pcm;
    size_t n;
} sound_t;

static sound_t s_snd[UI_SOUND_COUNT];
static bool s_ready, s_click_hooked;

// Adds a decaying note to buf from `at` seconds: a sine with a quiet octave, a 4 ms attack
// (no click at the start) and an exponential decay `decay` per second, cut after `dur` s
// with a short release so it ends at zero.
static void note(int16_t *buf, size_t n, float at, float freq, float dur, float amp, float decay)
{
    size_t i0 = (size_t)(at * RATE), len = (size_t)(dur * RATE);
    const float two_pi = 6.2831853f;
    for (size_t i = 0; i < len && i0 + i < n; i++) {
        float t = (float)i / RATE;
        float env = expf(-t * decay);
        if (t < 0.004f) env *= t / 0.004f;
        float tail = dur - t;
        if (tail < 0.010f) env *= tail / 0.010f;
        float v = sinf(two_pi * freq * t) + 0.18f * sinf(2 * two_pi * freq * t);
        int32_t s = buf[i0 + i] + (int32_t)(amp * env * v * 32767.0f / 1.18f);
        buf[i0 + i] = (int16_t)(s > 32767 ? 32767 : s < -32768 ? -32768 : s);
    }
}

static bool make(int id, float seconds)
{
    size_t n = (size_t)(seconds * RATE);
    int16_t *pcm = lv_malloc(n * sizeof(int16_t));
    if (!pcm) return false;
    memset(pcm, 0, n * sizeof(int16_t));
    s_snd[id].pcm = pcm;
    s_snd[id].n = n;
    switch (id) {
    case UI_SOUND_ATTENTION:
        note(pcm, n, 0.00f, 880.0f, 0.30f, 0.45f, 9.0f);
        note(pcm, n, 0.16f, 1174.7f, 0.46f, 0.50f, 6.5f);
        break;
    case UI_SOUND_TAP: note(pcm, n, 0.0f, 1800.0f, 0.015f, 0.30f, 250.0f); break;
    case UI_SOUND_ALARM:
        for (int k = 0; k < 3; k++) note(pcm, n, k * 0.18f, 1046.5f, 0.11f, 0.55f, 3.0f);
        break;
    case UI_SOUND_DONE: note(pcm, n, 0.0f, 1046.5f, 0.28f, 0.32f, 12.0f); break;
    default: note(pcm, n, 0.0f, 1000.0f, 0.60f, 0.50f, 0.8f); break;
    }
    return true;
}

bool ui_sound_available(void) { return s_ready; }

void ui_sound_play(int id, int volume)
{
    if (!s_ready || id < 0 || id >= UI_SOUND_COUNT || !s_snd[id].pcm) return;
    if (board_audio_busy()) {
        if (id == UI_SOUND_TAP) return;  // a click never cuts into a chime
        board_audio_stop();
    }
    volume = volume < 0 ? 0 : volume > 100 ? 100 : volume;
    board_audio_play(s_snd[id].pcm, s_snd[id].n, RATE, volume);
}

void ui_sound_event(int id)
{
    if (!s_ready || !g_ui.set.on[SET_SOUND] || ui_dnd_active()) return;
    if (id == UI_SOUND_ATTENTION && !g_ui.set.on[SET_SOUND_CLAUDE]) return;
    if (id == UI_SOUND_TAP && !g_ui.set.on[SET_SOUND_TOUCH]) return;
    ui_sound_play(id, g_ui.set.num[SETN_VOLUME]);
}

// Touch clicks: on a tap that activates something (an object with a handler), never on the
// touch that wakes the screen or closes Standby.
static void click_cb(lv_event_t *e)
{
    lv_obj_t *obj = lv_event_get_param(e);
    if (!obj || !g_ui.set.on[SET_SOUND_TOUCH] || ui_screen_asleep() || ui_ambient_active()) return;
    if (!lv_obj_has_flag(obj, LV_OBJ_FLAG_CLICKABLE) || lv_obj_get_event_count(obj) == 0) return;
    ui_sound_event(UI_SOUND_TAP);
}

void ui_sound_init(void)
{
    if (s_ready || !ui_board_has(BOARD_CAP_SPEAKER)) return;
    static const float LEN[UI_SOUND_COUNT] = {
        [UI_SOUND_ATTENTION] = 0.64f, [UI_SOUND_TAP] = 0.016f, [UI_SOUND_ALARM] = 1.0f,
        [UI_SOUND_DONE] = 0.29f, [UI_SOUND_TEST] = 0.62f,
    };
    bool ok = true;
    for (int i = 0; i < UI_SOUND_COUNT && ok; i++) ok = make(i, LEN[i]);
    if (!ok) {
        for (int i = 0; i < UI_SOUND_COUNT; i++) {
            lv_free(s_snd[i].pcm);
            s_snd[i].pcm = NULL;
        }
        return;
    }
    s_ready = true;
    if (!s_click_hooked) {
        for (lv_indev_t *in = lv_indev_get_next(NULL); in; in = lv_indev_get_next(in)) {
            if (lv_indev_get_type(in) == LV_INDEV_TYPE_POINTER) lv_indev_add_event_cb(in, click_cb, LV_EVENT_CLICKED, NULL);
        }
        s_click_hooked = true;
    }
}
