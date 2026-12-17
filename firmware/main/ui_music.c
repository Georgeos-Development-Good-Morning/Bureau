// Music: a dedicated now-playing screen.
//
//   [ artwork 352 x 352 ]  NOW PLAYING ▮▮▮
//                          Title (one line at 48 px, else two at 32 px, then "...")
//                          Artist
//                          ━━━━━━━●━━━━━━━━━━━━  1:15            -2:48
//                           🔀  ⏮   ⏯   ⏭  🔁      (shuffle, repeat: only when the player offers them)
//                          🔈 ━━━━━━━━━●━━━━━━━  62      (only when the computer can set it)
//
// The whole page is tinted with the artwork's accent colour (ui_music_accent),
// which fades with the track. The position advances on the board between
// messages (ui.c) and the bar has 1000 steps, so it creeps instead of jumping.
// Play / pause swaps its icon with a quick fade and a ring that spreads from the
// button; a new track slides its title in. All of that follows the Animations
// setting and only moves small objects (no transforms, no opacity layers).
//
// Without artwork: a tinted square with a note and an equaliser. With nothing
// playing: a record, an invitation, and the play button (it resumes the last player).
//
// Seeking: when the companion says the player can (`can_seek`), the bar has a knob and
// can be dragged (a 48 px tall grab area that never starts a page swipe). While the
// finger is down the times show where it would go; on release the board sends
// `seek:<s>` and shows that position, dimmed, until the player reports it (ui.c).
// Volume: the computer's output volume, a slider under the controls, only when the
// companion can set it (`can_volume`). Sent at most 4 times a second while dragging
// and once more on release. Without either flag the page looks as before.
//
// Shuffle and repeat: plain icons at either end of the row, in the accent with a dot under them
// when on ("1" on repeat's: this track only). A tap shows the new state at once, dimmed until the
// player reports it. A player that offers neither keeps the three wider-set buttons.
//
// Lyrics (opt-in on the computer, capability `media.lyrics`): once a line has come for the
// track, the caption row goes and the track block (title at 32 px, artist) makes room for the
// line being sung (20 px, up to two lines; one with the volume row) and the next one (18 px,
// dimmed, one line), both ending in "..." when long. Only the two labels' text changes with
// each line: nothing is rebuilt, nothing scrolls. A track with no lyrics, or no capability,
// is laid out exactly as before.
#include <stdio.h>
#include <string.h>

#include "ui_actions.h"
#include "ui_internal.h"

#define ART   UI_ART  // scaled once when it arrives (ui.c), drawn 1:1
#define ART_X 16
#define ART_Y ((UI_BODY_H - ART) / 2)
#define COL_X (ART_X + ART + 40)
#define COL_W (UI_BODY_W - COL_X - 16)
#define PLAY  88
#define SKIP  64
#define SKIP_MODES 56                     // ...beside shuffle and repeat: 48 + 56 + 88 + 56 + 48, 12 apart, is COL_W
#define VOL_H  48                         // the volume row (the slider's grab area)
#define SEEK_GRAB 20                      // grab area above and below the 8 px bar
#define VOL_EVERY_MS 250                  // at most 4 volume messages a second while dragging

static lv_obj_t *s_root, *s_frame, *s_art, *s_ph, *s_ph_note, *s_ph_eq_box, *s_disc;
static lv_obj_t *s_caption_row, *s_caption, *s_title, *s_artist, *s_hint;
static lv_obj_t *s_progress, *s_bar, *s_elapsed, *s_left;
static lv_obj_t *s_volrow, *s_vol, *s_vol_icon, *s_vol_text;
static lv_obj_t *s_lyr_cur, *s_lyr_next;
static bool s_lyr_on;                   // the layout has the lyrics under the artist
static int s_lyr_y, s_lyr_lines;        // top of the lyric box and how many lines of the current one fit
static int s_ctrl_y, s_bar_y;           // where the controls and the bar are (moved up for the volume row)
static bool s_vol_on;                   // the layout has the volume row
static bool s_seek_drag, s_vol_drag;    // a finger is on the bar / the volume slider
static int s_vol_sent = -1;
static uint32_t s_vol_sent_tick;
static lv_obj_t *s_prev, *s_play, *s_next, *s_ripple;
// Shuffle and repeat: the button, the dot under it when on, repeat's "1".
typedef struct {
    lv_obj_t *btn, *dot, *one;
} mode_btn_t;
static mode_btn_t s_shuffle, s_repeat;
static bool s_modes_on;                 // the layout has shuffle and repeat
static ui_eq_t s_eq, s_mini;
static bool s_shown, s_playing_drawn;
static char s_track[2 * UI_TITLE_LEN];  // title + artist on screen, to notice a new track
static const char *s_play_sym;

static void media_cb(lv_event_t *e)
{
    ui_actions_send(UI_ACT_MEDIA, (const char *)lv_event_get_user_data(e));
}

static void set_text(lv_obj_t *l, const char *s)
{
    if (strcmp(lv_label_get_text(l), s) != 0) lv_label_set_text(l, s);
}

static uint32_t ink(void) { return TK.dark ? 0xFFFFFF : 0x000000; }

static bool modes_offered(void) { return g_ui.media.shuffle.shown >= 0 || g_ui.media.repeat.shown >= 0; }

static void shuffle_cb(lv_event_t *e) { (void)e; ui_media_shuffle(); }
static void repeat_cb(lv_event_t *e) { (void)e; ui_media_repeat(); }

static uint32_t page_bg(void);

// One of them in its state: grey off, the accent and a dot on, between the two while pending.
static void mode_paint(mode_btn_t *b, const ui_media_mode_t *m)
{
    uint32_t bg = page_bg(), c = m->shown > 0 ? ui_music_accent() : TK.text2;
    if (m->pending) c = ui_mix(c, bg, 55);
    ui_show(b->btn, m->shown >= 0);
    ui_btn_colors(b->btn, bg, c, ui_mix(ink(), bg, 20));
    ui_show(b->dot, m->shown > 0);
    ui_bg(b->dot, c);
    ui_enable(b->btn, g_ui.online);
}

static void modes_refresh(void)
{
    mode_paint(&s_shuffle, &g_ui.media.shuffle);
    mode_paint(&s_repeat, &g_ui.media.repeat);
    ui_show(s_repeat.one, g_ui.media.repeat.shown == UI_REPEAT_ONE);
    ui_text_color(s_repeat.one, g_ui.media.repeat.pending ? ui_mix(ui_music_accent(), page_bg(), 55) : ui_music_accent());
    ui_bg(s_repeat.one, page_bg());
}

// The page takes the new track's tint at once; only the small accent objects fade (a
// full-screen redraw on every frame of the fade is too much for software rendering).
static uint32_t page_bg(void) { return ui_mix(ui_music_accent_target(), TK.bg, TK.dark ? 16 : 12); }

// Sets a large object's background only when it changes: setting it redraws the object.
static void bg_once(lv_obj_t *o, uint32_t c)
{
    if (!lv_color_eq(lv_obj_get_style_bg_color(o, LV_PART_MAIN), UI_HEX(c))) ui_bg(o, c);
}

// ---- colours --------------------------------------------------------------------------------
static void paint(void)
{
    uint32_t acc = ui_music_accent(), bg = page_bg();
    // The page, header included, sits on the track's colour.
    if (lv_obj_get_style_bg_opa(s_root, LV_PART_MAIN) != LV_OPA_COVER) lv_obj_set_style_bg_opa(s_root, LV_OPA_COVER, 0);
    bg_once(s_root, bg);
    bg_once(s_ph, ui_mix(ui_music_accent_target(), TK.surface, TK.dark ? 26 : 18));  // 352 px square
    ui_icon_color(s_ph_note, ui_mix(acc, ink(), 80));
    ui_eq_color(&s_eq, acc);
    ui_eq_color(&s_mini, acc);
    lv_obj_set_style_bg_color(s_bar, UI_HEX(ui_mix(ink(), bg, 14)), LV_PART_MAIN);
    // A seek still on its way: the bar's fill dimmed until the player confirms it.
    lv_obj_set_style_bg_color(s_bar, UI_HEX(g_ui.media.seek_pending ? ui_mix(acc, bg, 55) : acc), LV_PART_INDICATOR);
    lv_obj_set_style_bg_color(s_vol, UI_HEX(ui_mix(ink(), bg, 14)), LV_PART_MAIN);
    lv_obj_set_style_bg_color(s_vol, UI_HEX(g_ui.media.vol_pending ? ui_mix(acc, bg, 55) : acc), LV_PART_INDICATOR);
    uint32_t skip = ui_mix(ink(), bg, 9), skip_pr = ui_mix(ink(), bg, 20);
    ui_btn_colors(s_prev, skip, TK.text, skip_pr);
    ui_btn_colors(s_next, skip, TK.text, skip_pr);
    ui_btn_colors(s_play, acc, ui_ink_on(acc), ui_mix(ink(), acc, 25));
    modes_refresh();
    lv_obj_set_style_border_color(s_ripple, UI_HEX(acc), 0);
    // The record (nothing playing): a dark disc with an accent label.
    lv_obj_t *label = lv_obj_get_child(s_disc, 2);
    ui_bg(label, acc);
    ui_bg(lv_obj_get_child(label, 0), ui_mix(acc, TK.surface, TK.dark ? 26 : 18));
    ui_text_color(s_caption, g_ui.media.playing ? acc : TK.text2);
}

// ---- motion ---------------------------------------------------------------------------------
// Play <-> pause: the icon fades out, swaps, fades back in.
static void play_icon_step(void *obj, int32_t v)
{
    lv_obj_t *l = obj;
    if (v >= 100 && strcmp(lv_label_get_text(l), s_play_sym) != 0) lv_label_set_text(l, s_play_sym);
    lv_obj_set_style_text_opa(l, (lv_opa_t)(v < 100 ? 255 * (100 - v) / 100 : 255 * (v - 100) / 100), 0);
}

// A ring spreads from the button and fades.
static void ripple_step(void *obj, int32_t v)
{
    lv_obj_t *r = obj;
    int sz = PLAY + v * 36 / 256;
    lv_obj_set_size(r, sz, sz);
    lv_obj_set_pos(r, COL_X + (COL_W - sz) / 2, s_ctrl_y + (PLAY - sz) / 2);
    lv_obj_set_style_border_opa(r, (lv_opa_t)(180 - v * 180 / 256), 0);
    if (v >= 256) ui_show(r, false);
}

static void play_state(bool playing, bool animate)
{
    const char *sym = playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY;
    lv_obj_t *l = ui_btn_label(s_play);
    s_play_sym = sym;
    lv_anim_delete(l, play_icon_step);
    lv_anim_delete(s_ripple, ripple_step);
    if (!animate || !ANIM || !s_shown) {
        set_text(l, sym);
        lv_obj_set_style_text_opa(l, LV_OPA_COVER, 0);
        ui_show(s_ripple, false);
        return;
    }
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, l);
    lv_anim_set_exec_cb(&a, play_icon_step);
    lv_anim_set_values(&a, 0, 200);
    lv_anim_set_duration(&a, 220);
    lv_anim_start(&a);
    ui_show(s_ripple, true);
    lv_anim_set_var(&a, s_ripple);
    lv_anim_set_exec_cb(&a, ripple_step);
    lv_anim_set_values(&a, 0, 256);
    lv_anim_set_duration(&a, 420);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);
}

// A new track: title and artist slide in from the right as they fade in.
static void slide_step(void *obj, int32_t v)
{
    (void)obj;
    lv_obj_set_style_translate_x(s_title, 28 * (256 - v) / 256, 0);
    lv_obj_set_style_translate_x(s_artist, 40 * (256 - v) / 256, 0);
    lv_obj_set_style_text_opa(s_title, (lv_opa_t)(v > 255 ? 255 : v), 0);
    lv_obj_set_style_text_opa(s_artist, (lv_opa_t)(v > 255 ? 255 : v), 0);
}

static void track_transition(void)
{
    lv_anim_delete(s_title, slide_step);
    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_title);
    lv_anim_set_exec_cb(&a, slide_step);
    lv_anim_set_values(&a, 0, 256);
    lv_anim_set_duration(&a, UI_DUR + 60);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);
}

// ---- content --------------------------------------------------------------------------------
static void time_text(char *buf, int n, int s, const char *sign)
{
    if (s < 0) s = 0;
    if (s >= 3600) snprintf(buf, n, "%s%d:%02d:%02d", sign, s / 3600, s / 60 % 60, s % 60);
    else snprintf(buf, n, "%s%d:%02d", sign, s / 60, s % 60);
}

// The title in the largest size that fits: one line at 48 px, else two at 32 px ending in "...".
// `max_lines` (lyrics, which need the room): 0 = as usual, else always 32 px and at most that many lines.
static int title_place(const char *title, int max_lines)
{
    bool big = !max_lines && lv_text_get_width(title, strlen(title), FT.hero, 0) <= COL_W;
    const lv_font_t *f = big ? FT.hero : FT.metric;
    lv_obj_set_style_text_font(s_title, f, 0);
    int lh = lv_font_get_line_height(f), lines = 1;
    if (!big) {
        lv_obj_set_style_text_line_space(s_title, -2, 0);
        lines = max_lines != 1 && lv_text_get_width(title, strlen(title), f, 0) > COL_W ? 2 : 1;
    }
    int h = lines * lh - (lines - 1) * 2;
    lv_obj_set_size(s_title, COL_W, h);
    return h;
}

static bool seekable(void) { return g_ui.media.has_track && g_ui.media.can_seek && g_ui.media.dur_s > 0 && g_ui.online; }

// The knob shows only where the bar can be dragged.
static void knob_show(lv_obj_t *slider, bool on)
{
    lv_obj_set_style_bg_opa(slider, on ? LV_OPA_COVER : LV_OPA_TRANSP, LV_PART_KNOB);
    lv_obj_set_style_border_opa(slider, on ? LV_OPA_COVER : LV_OPA_TRANSP, LV_PART_KNOB);
}

static void times_show(int pos, int dur, bool dragging)
{
    char buf[16];
    if (pos > dur) pos = dur;
    time_text(buf, sizeof(buf), pos, "");
    set_text(s_elapsed, buf);
    time_text(buf, sizeof(buf), dur - pos, "-");
    set_text(s_left, buf);
    // Dragging: the time it would jump to, bigger and in the accent. Pending: dimmed.
    lv_obj_set_style_text_font(s_elapsed, dragging ? FT.heading : FT.caption, 0);
    ui_text_color(s_elapsed, dragging                   ? ui_music_accent()
                             : g_ui.media.seek_pending ? TK.text3
                                                       : TK.text2);
}

static void progress_refresh(void)
{
    int pos = g_ui.media.pos_s, dur = g_ui.media.dur_s;
    bool on = g_ui.media.has_track && dur > 0;
    ui_show(s_progress, on);
    bool seek = on && seekable();
    if (seek) lv_obj_add_flag(s_bar, LV_OBJ_FLAG_CLICKABLE);
    else lv_obj_remove_flag(s_bar, LV_OBJ_FLAG_CLICKABLE);
    knob_show(s_bar, seek);
    if (!seek && s_seek_drag) {
        s_seek_drag = false;  // the track went away under the finger: drop the drag
        lv_indev_t *in = lv_indev_active();
        if (in) lv_indev_reset(in, s_bar);
    }
    if (!on || s_seek_drag) return;  // the finger decides what the bar shows
    if (pos > dur) pos = dur;
    times_show(pos, dur, false);
    lv_slider_set_value(s_bar, (int)(1000LL * pos / dur), LV_ANIM_OFF);
    lv_obj_set_style_bg_color(s_bar, UI_HEX(g_ui.media.seek_pending ? ui_mix(ui_music_accent(), page_bg(), 55)
                                                                    : ui_music_accent()),
                              LV_PART_INDICATOR);
}

static int bar_seconds(void) { return (int)(((int64_t)lv_slider_get_value(s_bar) * g_ui.media.dur_s + 500) / 1000); }

static void seek_cb(lv_event_t *e)
{
    lv_event_code_t code = lv_event_get_code(e);
    if (!seekable()) return;
    if (code == LV_EVENT_PRESSED || code == LV_EVENT_VALUE_CHANGED) {
        s_seek_drag = true;
        times_show(bar_seconds(), g_ui.media.dur_s, true);
    } else if (code == LV_EVENT_RELEASED && s_seek_drag) {
        s_seek_drag = false;
        ui_media_seek(bar_seconds());  // sends seek:<s>, shows it pending, refreshes the page
    } else if (code == LV_EVENT_PRESS_LOST) {
        s_seek_drag = false;
        progress_refresh();
    }
}

// ---- volume ---------------------------------------------------------------------------------
static void vol_text(int v)
{
    if (v < 0) {
        set_text(s_vol_text, UI_DASH);
        ui_text_color(s_vol_text, TK.text3);
    } else {
        char buf[12];
        snprintf(buf, sizeof(buf), "%d", v);
        set_text(s_vol_text, buf);
        ui_text_color(s_vol_text, s_vol_drag ? ui_music_accent() : g_ui.media.vol_pending ? TK.text3 : TK.text2);
    }
    set_text(s_vol_icon, v == 0 ? LV_SYMBOL_MUTE : v > 0 && v < 50 ? LV_SYMBOL_VOLUME_MID : LV_SYMBOL_VOLUME_MAX);
}

static void volume_refresh(void)
{
    if (!s_vol_on) return;
    bool can = g_ui.online && g_ui.media.volume >= 0;
    if (can) lv_obj_add_flag(s_vol, LV_OBJ_FLAG_CLICKABLE);
    else lv_obj_remove_flag(s_vol, LV_OBJ_FLAG_CLICKABLE);
    knob_show(s_vol, can);
    if (s_vol_drag) return;
    lv_slider_set_value(s_vol, g_ui.media.volume > 0 ? g_ui.media.volume : 0, LV_ANIM_OFF);
    lv_obj_set_style_bg_color(s_vol, UI_HEX(g_ui.media.vol_pending ? ui_mix(ui_music_accent(), page_bg(), 55)
                                                                   : ui_music_accent()),
                              LV_PART_INDICATOR);
    vol_text(g_ui.media.volume);
}

static void vol_send(int v)
{
    s_vol_sent = v;
    s_vol_sent_tick = lv_tick_get();
    ui_media_volume(v);
}

static void vol_cb(lv_event_t *e)
{
    lv_event_code_t code = lv_event_get_code(e);
    if (!g_ui.media.can_volume || !g_ui.online) return;
    int v = (int)lv_slider_get_value(s_vol);
    if (code == LV_EVENT_PRESSED) {
        s_vol_drag = true;
        s_vol_sent = g_ui.media.volume;
    } else if (code == LV_EVENT_VALUE_CHANGED) {
        s_vol_drag = true;
        // While dragging: at most one message every VOL_EVERY_MS, so the computer follows the finger.
        if (v != s_vol_sent && lv_tick_elaps(s_vol_sent_tick) >= VOL_EVERY_MS) vol_send(v);
    } else if (code == LV_EVENT_RELEASED || code == LV_EVENT_PRESS_LOST) {
        if (s_vol_drag && v != s_vol_sent) vol_send(v);
        s_vol_drag = false;
        volume_refresh();
        return;
    } else {
        return;
    }
    vol_text(v);
}

// Moves the bar and the controls up when the volume row is shown under them, and the skip buttons
// in when shuffle and repeat sit at the ends.
static void layout(void)
{
    s_vol_on = g_ui.media.can_volume;
    s_modes_on = modes_offered();
    s_ctrl_y = s_vol_on ? ART_Y + ART - VOL_H - 12 - PLAY : ART_Y + ART - PLAY;
    s_bar_y = s_ctrl_y - (s_vol_on ? 60 : 64);
    int cx = COL_X + COL_W / 2;
    lv_obj_set_y(s_progress, s_bar_y - SEEK_GRAB);
    int skip = s_modes_on ? SKIP_MODES : SKIP, gap = s_modes_on ? 12 : 32;
    lv_obj_set_size(s_prev, skip, skip);
    lv_obj_set_size(s_next, skip, skip);
    lv_obj_set_ext_click_area(s_prev, s_modes_on ? 6 : 10);
    lv_obj_set_ext_click_area(s_next, s_modes_on ? 6 : 10);
    lv_obj_set_pos(s_prev, cx - PLAY / 2 - gap - skip, s_ctrl_y + (PLAY - skip) / 2);
    lv_obj_set_pos(s_play, cx - PLAY / 2, s_ctrl_y);
    lv_obj_set_pos(s_next, cx + PLAY / 2 + gap, s_ctrl_y + (PLAY - skip) / 2);
    lv_obj_set_pos(s_shuffle.btn, COL_X, s_ctrl_y + (PLAY - UI_TAP) / 2);
    lv_obj_set_pos(s_repeat.btn, COL_X + COL_W - UI_TAP, s_ctrl_y + (PLAY - UI_TAP) / 2);
    lv_obj_set_pos(s_ripple, COL_X + (COL_W - PLAY) / 2, s_ctrl_y);
    ui_show(s_volrow, s_vol_on);
    if (!s_vol_on && s_vol_drag) {
        s_vol_drag = false;
        lv_indev_t *in = lv_indev_active();
        if (in) lv_indev_reset(in, s_vol);
    }
}

// The lyric lines: text only. The current line hugs the next one (its box is as tall as its
// lines), so a one-line lyric leaves the spare room above it, not between the two.
static void lyrics_refresh(void)
{
    ui_show(s_lyr_cur, s_lyr_on);
    ui_show(s_lyr_next, s_lyr_on);
    if (!s_lyr_on) return;
    const char *cur = g_ui.lyrics.line;
    set_text(s_lyr_cur, cur);
    set_text(s_lyr_next, g_ui.lyrics.next);
    int lh = lv_font_get_line_height(FT.heading);
    int lines = s_lyr_lines > 1 && lv_text_get_width(cur, strlen(cur), FT.heading, 0) > COL_W ? 2 : 1;
    lv_obj_set_size(s_lyr_cur, COL_W, lines * lh);
    lv_obj_set_y(s_lyr_cur, s_lyr_y + (s_lyr_lines - lines) * lh);
}

static void image_opa_cb(void *obj, int32_t v) { lv_obj_set_style_image_opa(obj, (lv_opa_t)v, 0); }

static void art_refresh(bool animate)
{
    const bool track = g_ui.media.has_track;
    bool art = track && g_art.art.data;
    if (art) lv_image_set_src(s_art, &g_art.art);
    ui_show(s_frame, art);
    ui_show(s_ph, track && !art);
    ui_show(s_disc, !track);
    lv_anim_delete(s_art, image_opa_cb);
    lv_obj_set_style_image_opa(s_art, LV_OPA_COVER, 0);
    if (art && animate && ANIM && s_shown) {
        // A new cover fades in over the tint (image opacity: no layer).
        lv_anim_t a;
        lv_anim_init(&a);
        lv_anim_set_var(&a, s_art);
        lv_anim_set_exec_cb(&a, image_opa_cb);
        lv_anim_set_values(&a, 0, 255);
        lv_anim_set_duration(&a, UI_DUR);
        lv_anim_start(&a);
    }
    ui_eq_run(&s_eq, g_ui.media.playing && s_shown && track && !art);
}

static void refresh(bool animate)
{
    const bool track = g_ui.media.has_track, playing = g_ui.media.playing;
    char key[sizeof(s_track)];
    snprintf(key, sizeof(key), "%s\n%s", track ? g_ui.media.title : "", track ? g_ui.media.artist : "");
    bool new_track = strcmp(key, s_track) != 0;
    bool was_track = s_track[0] != 0 && s_track[0] != '\n';
    snprintf(s_track, sizeof(s_track), "%s", key);
    // Lyrics: only for a track that has some, and only when the computer said it sends them.
    const bool lyr = track && (g_ui.caps & CAP_LYRICS) && g_ui.lyrics.active;
    bool moved = g_ui.media.can_volume != s_vol_on || lyr != s_lyr_on;
    s_lyr_on = lyr;
    if (g_ui.media.can_volume != s_vol_on || modes_offered() != s_modes_on) layout();

    if (new_track || moved) {
        const char *title = track ? g_ui.media.title : "Nothing playing";
        s_lyr_lines = s_vol_on ? 1 : 2;  // what the room above the bar allows
        int th = title_place(title, lyr ? s_lyr_lines : 0);
        set_text(s_title, title);
        set_text(s_artist, track ? g_ui.media.artist : "");
        bool artist = track && g_ui.media.artist[0];
        ui_show(s_artist, artist);
        ui_show(s_hint, !track);
        // Caption, title and artist (or the hint) sit together, centred in the room above the bar.
        lv_obj_update_layout(s_hint);
        int cap = track && !lyr ? 30 : 0;
        int below = track ? (artist ? 4 + lv_font_get_line_height(FT.title) : 0) : 10 + lv_obj_get_height(s_hint);
        const int lyr_gap = 8, lyr_next = lv_font_get_line_height(FT.label);
        int block = cap + th + below + (lyr ? lyr_gap + s_lyr_lines * lv_font_get_line_height(FT.heading) + 2 + lyr_next : 0);
        int top = track ? ART_Y : ART_Y + 16, room = (track ? s_bar_y - 12 : s_ctrl_y - 24) - top;
        int y = top + (room - block) / 2;
        if (y < top) y = top;
        lv_obj_set_y(s_caption_row, y);
        lv_obj_set_pos(s_title, COL_X - 2, y + cap);
        lv_obj_set_pos(s_artist, COL_X, y + cap + th + 4);
        lv_obj_set_pos(s_hint, COL_X, y + cap + th + 10);
        if (lyr) {
            s_lyr_y = y + cap + th + below + lyr_gap;
            lv_obj_set_pos(s_lyr_cur, COL_X, s_lyr_y);
            lv_obj_set_pos(s_lyr_next, COL_X, s_lyr_y + s_lyr_lines * lv_font_get_line_height(FT.heading) + 2);
        }
        if (new_track && animate && track && was_track && ANIM && s_shown) track_transition();
        if (new_track) art_refresh(false);
    }
    ui_text_color(s_title, TK.text);
    ui_show(s_caption_row, track && !lyr);
    set_text(s_caption, playing ? "NOW PLAYING" : "PAUSED");
    ui_text_color(s_caption, playing ? ui_music_accent() : TK.text2);
    ui_show(s_mini.bars[0] ? lv_obj_get_parent(s_mini.bars[0]) : NULL, playing);
    lv_obj_set_x(s_caption, playing ? 26 : 0);
    ui_eq_run(&s_mini, playing && s_shown);
    ui_eq_run(&s_eq, playing && s_shown && track && !g_art.art.data);

    lyrics_refresh();
    progress_refresh();
    volume_refresh();
    modes_refresh();
    if (playing != s_playing_drawn || !s_play_sym) play_state(playing, animate && s_play_sym != NULL);
    s_playing_drawn = playing;
    ui_enable(s_prev, track);
    ui_enable(s_next, track);
}

// ---- building -------------------------------------------------------------------------------
static void mode_build(mode_btn_t *b, lv_obj_t *body, const char *symbol, lv_event_cb_t cb)
{
    b->btn = ui_icon_btn(body, symbol, UI_TAP, UI_BTN_SECONDARY, cb, NULL);
    b->dot = ui_dot(b->btn, 5, TK.accent);
    lv_obj_align(b->dot, LV_ALIGN_BOTTOM_MID, 0, -3);
    b->one = ui_label(b->btn, FT.caption, TK.accent, "1");
    lv_obj_set_style_bg_opa(b->one, LV_OPA_COVER, 0);  // cut out of the arrows it sits on
    lv_obj_set_style_pad_hor(b->one, 2, 0);
    lv_obj_align(b->one, LV_ALIGN_CENTER, 11, -9);
    ui_show(b->one, false);
}

// Nothing playing: a record, from circles.
static lv_obj_t *disc_build(lv_obj_t *body)
{
    uint32_t vinyl = TK.dark ? ui_mix(0x000000, TK.surface, 55) : ui_mix(0x000000, TK.surface, 82);
    lv_obj_t *d = ui_rect(body, ART_X + 16, ART_Y + 16, ART - 32, ART - 32, vinyl, UI_R_FULL);
    for (int i = 0; i < 2; i++) {
        int sz = (ART - 32) - 48 - i * 44;
        lv_obj_t *g = ui_rect(d, 0, 0, sz, sz, vinyl, UI_R_FULL);
        lv_obj_set_style_bg_opa(g, LV_OPA_TRANSP, 0);
        lv_obj_set_style_border_width(g, 2, 0);
        lv_obj_set_style_border_color(g, UI_HEX(ui_mix(TK.dark ? 0xFFFFFF : 0x000000, vinyl, TK.dark ? 7 : 10)), 0);
        lv_obj_center(g);
    }
    lv_obj_t *label = ui_rect(d, 0, 0, 104, 104, TK.accent, UI_R_FULL);
    lv_obj_center(label);
    lv_obj_t *hole = ui_dot(label, 16, TK.surface);
    lv_obj_center(hole);
    return d;
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_playing_drawn = false;
    s_track[0] = 0;
    s_play_sym = NULL;
    s_seek_drag = s_vol_drag = false;
    s_vol_sent = -1;
    s_root = lv_obj_get_parent(body);

    // Artwork, clipped to rounded corners (redrawn only when it changes).
    s_frame = ui_box(body);
    lv_obj_set_pos(s_frame, ART_X, ART_Y);
    lv_obj_set_size(s_frame, ART, ART);
    lv_obj_set_style_radius(s_frame, UI_R_ART, 0);
    lv_obj_set_style_clip_corner(s_frame, true, 0);
    s_art = lv_image_create(s_frame);
    lv_obj_set_size(s_art, ART, ART);

    // No artwork: a tinted square with a note and an equaliser.
    s_ph = ui_rect(body, ART_X, ART_Y, ART, ART, TK.surface2, 28);
    s_ph_note = ui_icon(s_ph, UI_GLYPH_MUSIC, 72, TK.text2);
    lv_obj_align(s_ph_note, LV_ALIGN_TOP_MID, 0, 56);
    s_ph_eq_box = ui_box(s_ph);
    ui_eq_make(&s_eq, s_ph_eq_box, UI_EQ_MAX, 16, 12, 12, 120, TK.id[UI_ID_MUSIC]);
    lv_obj_align(s_ph_eq_box, LV_ALIGN_BOTTOM_MID, 0, -48);
    s_disc = disc_build(body);

    // What is playing.
    s_caption_row = ui_box(body);
    lv_obj_set_pos(s_caption_row, COL_X, ART_Y + 8);
    lv_obj_set_size(s_caption_row, COL_W, 22);
    lv_obj_t *mini = ui_box(s_caption_row);
    ui_eq_make(&s_mini, mini, 3, 4, 3, 4, 16, TK.id[UI_ID_MUSIC]);
    lv_obj_align(mini, LV_ALIGN_LEFT_MID, 0, -1);
    s_caption = ui_section(s_caption_row, "", TK.accent);
    lv_obj_align(s_caption, LV_ALIGN_LEFT_MID, 26, 0);

    s_title = ui_label(body, FT.hero, TK.text, "");
    lv_label_set_long_mode(s_title, LV_LABEL_LONG_DOT);
    s_artist = ui_label(body, FT.title, TK.text2, "");
    ui_one_line(s_artist, COL_W);
    s_hint = ui_label(body, FT.body, TK.text2,
                      "Play something on your computer and it shows up here, artwork and all.");
    lv_obj_set_width(s_hint, COL_W);

    // Lyrics (see the top): positioned by refresh() when a track has some.
    s_lyr_on = false;
    s_lyr_cur = ui_label(body, FT.heading, TK.text, "");
    lv_label_set_long_mode(s_lyr_cur, LV_LABEL_LONG_DOT);
    lv_obj_set_size(s_lyr_cur, COL_W, lv_font_get_line_height(FT.heading));
    s_lyr_next = ui_label(body, FT.label, TK.text3, "");
    ui_one_line(s_lyr_next, COL_W);
    ui_show(s_lyr_cur, false);
    ui_show(s_lyr_next, false);

    // Progress: the bar is a slider, draggable only when the player can seek. Its box is
    // tall enough for the slider's whole grab area (taps outside a parent don't reach it).
    s_progress = ui_box(body);
    lv_obj_set_pos(s_progress, COL_X, 0);
    lv_obj_set_size(s_progress, COL_W, SEEK_GRAB + 40);
    s_bar = ui_slider(s_progress, TK.accent, 0, 1000);
    lv_obj_set_width(s_bar, COL_W);
    lv_obj_set_pos(s_bar, 0, SEEK_GRAB);
    lv_obj_set_style_anim_duration(s_bar, 0, 0);
    static const lv_event_code_t SLIDER_EVENTS[] = {LV_EVENT_PRESSED, LV_EVENT_VALUE_CHANGED, LV_EVENT_RELEASED,
                                                    LV_EVENT_PRESS_LOST};
    for (size_t i = 0; i < sizeof(SLIDER_EVENTS) / sizeof(SLIDER_EVENTS[0]); i++) {
        lv_obj_add_event_cb(s_bar, seek_cb, SLIDER_EVENTS[i], NULL);
    }
    s_elapsed = ui_label(s_progress, FT.caption, TK.text2, "0:00");
    lv_obj_align(s_elapsed, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    s_left = ui_label(s_progress, FT.caption, TK.text2, "0:00");
    lv_obj_align(s_left, LV_ALIGN_BOTTOM_RIGHT, 0, 0);

    // Volume: icon, slider, level. Only when the computer can set it.
    s_volrow = ui_box(body);
    lv_obj_set_pos(s_volrow, COL_X, ART_Y + ART - VOL_H);
    lv_obj_set_size(s_volrow, COL_W, VOL_H);
    s_vol_icon = ui_label(s_volrow, FT.icon, TK.text2, LV_SYMBOL_VOLUME_MAX);
    lv_obj_align(s_vol_icon, LV_ALIGN_LEFT_MID, 0, 0);
    s_vol = ui_slider(s_volrow, TK.accent, 0, 100);
    lv_obj_set_width(s_vol, COL_W - 40 - 56);
    lv_obj_align(s_vol, LV_ALIGN_LEFT_MID, 40, 0);
    lv_obj_set_style_anim_duration(s_vol, 0, 0);
    for (size_t i = 0; i < sizeof(SLIDER_EVENTS) / sizeof(SLIDER_EVENTS[0]); i++) {
        lv_obj_add_event_cb(s_vol, vol_cb, SLIDER_EVENTS[i], NULL);
    }
    s_vol_text = ui_label(s_volrow, FT.label, TK.text2, UI_DASH);
    lv_obj_align(s_vol_text, LV_ALIGN_RIGHT_MID, 0, 0);

    // Controls, centred under the column; the ring spreads from behind play.
    s_ripple = ui_dot(body, PLAY, TK.accent);
    lv_obj_set_style_bg_opa(s_ripple, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(s_ripple, 3, 0);
    ui_show(s_ripple, false);
    s_prev = ui_icon_btn(body, LV_SYMBOL_PREV, SKIP, UI_BTN_SECONDARY, media_cb, "prev");
    s_play = ui_icon_btn(body, LV_SYMBOL_PLAY, PLAY, UI_BTN_PRIMARY, media_cb, "play_pause");
    lv_obj_set_style_text_font(ui_btn_label(s_play), FT.icon_lg, 0);
    s_next = ui_icon_btn(body, LV_SYMBOL_NEXT, SKIP, UI_BTN_SECONDARY, media_cb, "next");
    mode_build(&s_shuffle, body, LV_SYMBOL_SHUFFLE, shuffle_cb);
    mode_build(&s_repeat, body, LV_SYMBOL_LOOP, repeat_cb);
    layout();

    paint();
    refresh(false);
}

// A media control the player didn't take (seek, volume, play / pause...): say so once,
// whether it came from here or from Home's tile, built or not: the action ledger's answer to one
// the board sent (its wait outlasts the companion's own 10 s limit, so "timed out" still shows).
static void model(int ev)
{
    if (ev != UI_EV_RESULT) return;
    const ui_act_t *a = ui_actions_answer();
    // Do not disturb: no pop-up (the controls already went back to what the player reports).
    if (!a || a->kind != UI_ACT_MEDIA || a->state != ACT_REFUSED || ui_dnd_active()) return;
    const char *what = strncmp(a->id, "seek:", 5) == 0     ? "Couldn't seek"
                       : strncmp(a->id, "volume:", 7) == 0 ? "Volume not changed"
                       : strncmp(a->id, "shuffle:", 8) == 0 ? "Shuffle not changed"
                       : strncmp(a->id, "repeat:", 7) == 0 ? "Repeat not changed"
                                                           : "The player didn't respond";
    char msg[112];
    const char *why = ui_reason_text(a->reason);
    if (why[0]) snprintf(msg, sizeof(msg), "%s · %s", what, why);
    else snprintf(msg, sizeof(msg), "%s", what);
    ui_toast(msg, TK.warn);
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_MEDIA: refresh(true); break;
    case UI_EV_ART: art_refresh(true); break;
    case UI_EV_ACCENT:
        paint();
        progress_refresh();
        volume_refresh();
        break;
    case UI_EV_TICK:
        if (g_ui.media.playing && s_shown) progress_refresh();
        break;
    case UI_EV_ONLINE:
    case UI_EV_RESULT:  // the toast is the model's; what was refused springs back here
        progress_refresh();
        volume_refresh();
        modes_refresh();
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        refresh(false);
        art_refresh(false);
        break;
    case UI_EV_LAYOUT: refresh(false); break;
    case UI_EV_DESTROY:
        s_shown = false;
        s_eq.on = s_mini.on = false;
        s_seek_drag = s_vol_drag = false;
        break;
    default: break;
    }
}

const ui_page_t ui_page_music = {
    .name = "Music", .key = "music", .glyph = UI_GLYPH_MUSIC, .identity = UI_ID_MUSIC,
    .setting = SET_TAB_MUSIC, .caps = CAP_MEDIA, .dock_rank = 1,
    .build = build, .event = event, .model = model,
};
