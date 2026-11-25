// Music: the cover (or a big equaliser when there is none), what is playing,
// its progress and the controls. Tinted with the artwork's accent colour.
#include <stdio.h>
#include <string.h>

#include "hub_server.h"
#include "ui_internal.h"

#define ART   UI_ART  // scaled once when it arrives (ui.c), drawn 1:1
#define PAD   24
#define COL_X (PAD + ART + 36)

static lv_obj_t *s_band, *s_art, *s_art_ph, *s_caption, *s_title, *s_artist;
static lv_obj_t *s_progress_row, *s_bar, *s_elapsed, *s_total;
static lv_obj_t *s_prev, *s_play, *s_next;
static ui_eq_t s_eq;
static bool s_shown;

static void media_cb(lv_event_t *e)
{
    hub_server_send_action("media", (const char *)lv_event_get_user_data(e));
}

static void paint(void)
{
    uint32_t acc = ui_music_accent();
    // The page sits on a band tinted with the track's colour.
    uint32_t band = ui_mix(acc, TK.surface, TK.dark ? 14 : 10);
    ui_bg(s_band, band);
    ui_bg(s_art_ph, ui_mix(acc, TK.surface, TK.dark ? 22 : 16));
    lv_obj_set_style_bg_color(s_bar, UI_HEX(ui_mix(TK.dark ? 0xFFFFFF : 0x000000, band, 12)), LV_PART_MAIN);
    ui_btn_colors(s_prev, ui_mix(TK.dark ? 0xFFFFFF : 0x000000, band, 10), TK.text, ui_mix(TK.dark ? 0xFFFFFF : 0x000000, band, 22));
    ui_btn_colors(s_next, ui_mix(TK.dark ? 0xFFFFFF : 0x000000, band, 10), TK.text, ui_mix(TK.dark ? 0xFFFFFF : 0x000000, band, 22));
    ui_text_color(s_caption, acc);
    lv_obj_set_style_bg_color(s_bar, UI_HEX(acc), LV_PART_INDICATOR);
    ui_btn_colors(s_play, acc, ui_ink_on(acc), ui_mix(TK.dark ? 0xFFFFFF : 0x000000, acc, 25));
    ui_eq_color(&s_eq, acc);
}

static void refresh(void)
{
    const bool track = g_ui.media.has_track;
    const char *title = track ? g_ui.media.title : TR("Nothing playing", "Rien en lecture");
    // Only touch the label when the text changes, so a scrolling title doesn't jump back.
    if (strcmp(lv_label_get_text(s_title), title) != 0) lv_label_set_text(s_title, title);
    ui_text_color(s_title, track ? TK.text : TK.text3);
    lv_label_set_text(s_artist, track ? g_ui.media.artist : TR("Play something on your computer", "Lancez une musique sur l'ordinateur"));
    bool art = track && g_ui.art.data;
    if (art) lv_image_set_src(s_art, &g_ui.art);
    ui_show(s_art, art);
    ui_show(s_art_ph, !art);

    int pos = g_ui.media.pos_s, dur = g_ui.media.dur_s;
    bool progress = track && dur > 0;
    ui_show(s_progress_row, progress);
    if (progress) {
        if (pos > dur) pos = dur;
        lv_label_set_text_fmt(s_elapsed, "%d:%02d", pos / 60, pos % 60);
        lv_label_set_text_fmt(s_total, "%d:%02d", dur / 60, dur % 60);
        lv_bar_set_value(s_bar, (int)(100LL * pos / dur), LV_ANIM_OFF);
    }
    lv_label_set_text(ui_btn_label(s_play), g_ui.media.playing ? LV_SYMBOL_PAUSE : LV_SYMBOL_PLAY);
    ui_enable(s_prev, track);
    ui_enable(s_next, track);
    ui_eq_run(&s_eq, g_ui.media.playing && s_shown && !art);
}

static void build(lv_obj_t *body)
{
    s_shown = false;
    s_band = ui_rect(body, 0, 0, UI_BODY_W, UI_BODY_H, TK.surface, UI_R_TILE);
    const int art_y = (UI_BODY_H - ART) / 2;
    // The cover, or a big equaliser in its place.
    s_art_ph = ui_rect(s_band, PAD, art_y, ART, ART, TK.surface2, UI_R_CARD);
    lv_obj_t *eq = ui_box(s_art_ph);
    ui_eq_make(&s_eq, eq, UI_EQ_MAX, 18, 12, 18, 170, TK.id[UI_ID_MUSIC]);
    lv_obj_align(eq, LV_ALIGN_BOTTOM_MID, 0, -40);
    // Rounded corners: a clipping frame (only redrawn when the cover changes).
    lv_obj_t *frame = ui_box(s_band);
    lv_obj_set_pos(frame, PAD, art_y);
    lv_obj_set_size(frame, ART, ART);
    lv_obj_set_style_radius(frame, UI_R_CARD, 0);
    lv_obj_set_style_clip_corner(frame, true, 0);
    s_art = lv_image_create(frame);
    lv_obj_set_size(s_art, ART, ART);
    lv_obj_add_flag(s_art, LV_OBJ_FLAG_HIDDEN);

    const int w = UI_BODY_W - COL_X - PAD;
    const int y0 = art_y + 14;
    s_caption = ui_section(s_band, TR("NOW PLAYING", "EN LECTURE"), TK.accent);
    lv_obj_set_pos(s_caption, COL_X, y0);
    s_title = ui_label(s_band, FT.hero, TK.text, "");
    lv_obj_set_pos(s_title, COL_X - 2, y0 + 22);
    lv_obj_set_size(s_title, w, lv_font_get_line_height(FT.hero));
    // A long title scrolls round and round; without animations it ends in "...".
    lv_label_set_long_mode(s_title, ANIM ? LV_LABEL_LONG_SCROLL_CIRCULAR : LV_LABEL_LONG_DOT);
    s_artist = ui_label(s_band, FT.title, TK.text2, "");
    lv_obj_set_pos(s_artist, COL_X, y0 + 84);
    ui_one_line(s_artist, w);

    s_progress_row = ui_box(s_band);
    lv_obj_set_size(s_progress_row, w, 40);
    lv_obj_set_pos(s_progress_row, COL_X, y0 + 132);
    s_bar = ui_bar(s_progress_row, TK.accent, TK.surface2);
    lv_obj_set_size(s_bar, w, 6);
    lv_obj_set_style_anim_duration(s_bar, 0, 0);
    s_elapsed = ui_label(s_progress_row, FT.caption, TK.text2, "0:00");
    lv_obj_align(s_elapsed, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    s_total = ui_label(s_progress_row, FT.caption, TK.text2, "0:00");
    lv_obj_align(s_total, LV_ALIGN_BOTTOM_RIGHT, 0, 0);

    lv_obj_t *controls = ui_box(s_band);
    lv_obj_set_size(controls, w, 88);
    lv_obj_set_pos(controls, COL_X, art_y + ART - 88);
    lv_obj_set_flex_flow(controls, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(controls, LV_FLEX_ALIGN_START, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(controls, 24, 0);
    s_prev = ui_icon_btn(controls, LV_SYMBOL_PREV, 68, UI_BTN_SECONDARY, media_cb, "prev");
    s_play = ui_icon_btn(controls, LV_SYMBOL_PLAY, 88, UI_BTN_PRIMARY, media_cb, "play_pause");
    s_next = ui_icon_btn(controls, LV_SYMBOL_NEXT, 68, UI_BTN_SECONDARY, media_cb, "next");
    lv_obj_set_style_text_font(ui_btn_label(s_play), FT.icon_lg, 0);
    paint();
    refresh();
}

static void event(int ev)
{
    switch (ev) {
    case UI_EV_MEDIA:
    case UI_EV_ART: refresh(); break;
    case UI_EV_ACCENT: paint(); break;
    case UI_EV_TICK:
        if (g_ui.media.playing) refresh();
        break;
    case UI_EV_SHOW:
    case UI_EV_HIDE:
        s_shown = ev == UI_EV_SHOW;
        refresh();
        break;
    case UI_EV_LAYOUT:
        lv_label_set_long_mode(s_title, ANIM ? LV_LABEL_LONG_SCROLL_CIRCULAR : LV_LABEL_LONG_DOT);
        refresh();
        break;
    default: break;
    }
}

static bool available(void) { return g_ui.set.on[SET_TAB_MUSIC] && (g_ui.caps & CAP_MEDIA); }

const ui_page_t ui_page_music = {
    .name_en = "Music", .name_fr = "Musique", .glyph = UI_GLYPH_MUSIC, .identity = UI_ID_MUSIC,
    .build = build, .event = event, .available = available,
};
