// Renders one home-screen concept to a .ppm, like sim.c does for the real UI.
//   ./build/concepts out.ppm <a|b|c> [en|fr] [all|mac|idle]
// mac = no GPU, idle = nothing playing, macidle = both, busy = high load. CX_TAP="x,y" taps a point before the
// image is written (e.g. the launcher button) to show the prototypes react.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include "concepts.h"

extern const uint8_t inter_med_start[] asm("_binary_Inter_Medium_ttf_start");
extern const uint8_t inter_med_end[] asm("_binary_Inter_Medium_ttf_end");
extern const uint8_t inter_semi_start[] asm("_binary_Inter_SemiBold_ttf_start");
extern const uint8_t inter_semi_end[] asm("_binary_Inter_SemiBold_ttf_end");

// ---------------------------------------------------------------- fonts
const lv_font_t *cx_font(bool semibold, int px)
{
    static struct { bool sb; int px; lv_font_t *f; } cache[24];
    static int n;
    for (int i = 0; i < n; i++) if (cache[i].sb == semibold && cache[i].px == px) return cache[i].f;
    const uint8_t *s = semibold ? inter_semi_start : inter_med_start;
    const uint8_t *e = semibold ? inter_semi_end : inter_med_end;
    lv_font_t *f = lv_tiny_ttf_create_data_ex(s, e - s, px, LV_FONT_KERNING_NONE, 256);
    if (n < 24) cache[n++] = (typeof(cache[0])){semibold, px, f};
    return f;
}

// ---------------------------------------------------------------- primitives
lv_obj_t *cx_box(lv_obj_t *parent)
{
    lv_obj_t *b = lv_obj_create(parent);
    lv_obj_remove_style_all(b);
    lv_obj_remove_flag(b, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    return b;
}

lv_obj_t *cx_rect(lv_obj_t *parent, int x, int y, int w, int h, uint32_t color, int radius)
{
    lv_obj_t *o = cx_box(parent);
    lv_obj_set_pos(o, x, y);
    lv_obj_set_size(o, w, h);
    lv_obj_set_style_bg_opa(o, LV_OPA_COVER, 0);
    lv_obj_set_style_bg_color(o, lv_color_hex(color), 0);
    lv_obj_set_style_radius(o, radius, 0);
    return o;
}

lv_obj_t *cx_label(lv_obj_t *parent, const lv_font_t *f, uint32_t color, const char *text)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, f, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(color), 0);
    lv_label_set_text(l, text);
    return l;
}

lv_obj_t *cx_arc(lv_obj_t *parent, int size, int width, uint32_t track, uint32_t fg, int start, int end, int value)
{
    lv_obj_t *a = lv_arc_create(parent);
    lv_obj_set_size(a, size, size);
    lv_arc_set_bg_angles(a, start, end);
    lv_arc_set_range(a, 0, 100);
    lv_arc_set_value(a, value);
    lv_obj_remove_style(a, NULL, LV_PART_KNOB);
    lv_obj_remove_flag(a, LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_style_pad_all(a, 0, 0);
    lv_obj_set_style_arc_width(a, width, LV_PART_MAIN);
    lv_obj_set_style_arc_width(a, width, LV_PART_INDICATOR);
    lv_obj_set_style_arc_color(a, lv_color_hex(track), LV_PART_MAIN);
    lv_obj_set_style_arc_color(a, lv_color_hex(fg), LV_PART_INDICATOR);
    lv_obj_set_style_arc_rounded(a, true, LV_PART_MAIN);
    lv_obj_set_style_arc_rounded(a, true, LV_PART_INDICATOR);
    return a;
}

uint32_t cx_mix(uint32_t a, uint32_t b, int pct)
{
    uint32_t r = 0;
    for (int sh = 0; sh <= 16; sh += 8)
        r |= (((a >> sh & 255) * pct + (b >> sh & 255) * (100 - pct)) / 100) << sh;
    return r;
}

static lv_obj_t *blob(lv_obj_t *box, float k, int x, int y, int w, int h, uint32_t c)
{
    return cx_rect(box, (int)(x * k), (int)(y * k), (int)(w * k + .5f), (int)(h * k + .5f), c, LV_RADIUS_CIRCLE);
}

void cx_weather_icon(lv_obj_t *box, int size, int kind, bool day, uint32_t bg, uint32_t cloud, uint32_t accent)
{
    const uint32_t SUN = 0xFFC83D, MOON = 0xE6E9F0;
    float k = size / 72.0f;
    lv_obj_set_size(box, size, size);
    int dy = 0;
    if (kind == CX_WX_CLEAR) {
        if (day) blob(box, k, 14, 14, 44, 44, SUN);
        else { blob(box, k, 14, 14, 44, 44, MOON); blob(box, k, 30, 8, 36, 36, bg); }
        return;
    }
    if (kind == CX_WX_PARTLY) {
        if (day) blob(box, k, 34, 4, 32, 32, SUN);
        else { blob(box, k, 36, 4, 28, 28, MOON); blob(box, k, 46, 0, 24, 24, bg); }
        dy = 6;
    }
    if (kind >= CX_WX_RAIN) dy = -8;
    blob(box, k, 8, 36 + dy, 56, 22, cloud);
    blob(box, k, 14, 24 + dy, 28, 28, cloud);
    blob(box, k, 28, 14 + dy, 34, 34, cloud);
    if (kind == CX_WX_RAIN) for (int i = 0; i < 3; i++) blob(box, k, 20 + 14 * i, 55, 4, 13, accent);
    if (kind == CX_WX_SNOW) {
        blob(box, k, 19, 56, 8, 8, accent); blob(box, k, 33, 62, 8, 8, accent); blob(box, k, 47, 56, 8, 8, accent);
    }
    if (kind == CX_WX_STORM) { blob(box, k, 30, 52, 8, 16, SUN); }
}

void cx_fmt_time(char *buf, int n, int s) { snprintf(buf, n, "%d:%02d", s / 60, s % 60); }

int cx_count_objects(lv_obj_t *o)
{
    int n = 1;
    for (uint32_t i = 0; i < lv_obj_get_child_count(o); i++) n += cx_count_objects(lv_obj_get_child(o, i));
    return n;
}

// ---------------------------------------------------------------- mock art
const lv_image_dsc_t *cx_art(int size)
{
    // Same made-up sunset cover as sim.c, generated at the size asked for.
    static lv_image_dsc_t dsc[4];
    static int sizes[4], n;
    for (int i = 0; i < n; i++) if (sizes[i] == size) return &dsc[i];
    uint16_t *px = malloc(size * size * 2);
    for (int y = 0; y < size; y++) for (int x = 0; x < size; x++) {
        int Y = y * 200 / size, X = x * 200 / size;
        int r = 40 + Y * 215 / 200, g = 20 + Y * 110 / 200, b = 120 - Y * 60 / 200;
        int dx = X - 100, dy = Y - 118;
        if (dx * dx + dy * dy < 38 * 38) { r = 255; g = 215; b = 120; }
        if (Y > 150) { r = 20 + (X * 7 + Y * 13) % 24; g = 18; b = 44; }
        px[y * size + x] = (uint16_t)(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
    }
    lv_image_dsc_t *d = &dsc[n];
    memset(d, 0, sizeof *d);
    d->header.magic = LV_IMAGE_HEADER_MAGIC;
    d->header.cf = LV_COLOR_FORMAT_RGB565;
    d->header.w = size; d->header.h = size; d->header.stride = size * 2;
    d->data_size = size * size * 2; d->data = (const uint8_t *)px;
    sizes[n++] = size;
    return d;
}

const char *const CX_APP_SYM[10] = {LV_SYMBOL_HOME, LV_SYMBOL_AUDIO, LV_SYMBOL_CHARGE, LV_SYMBOL_POWER, LV_SYMBOL_GPS,
    LV_SYMBOL_BELL, LV_SYMBOL_LIST, LV_SYMBOL_SHUFFLE, LV_SYMBOL_KEYBOARD, LV_SYMBOL_SETTINGS};

// ---------------------------------------------------------------- strings + data
static const cx_str_t EN = {
    "Now playing", "Nothing playing", "Start music on your PC", "Next up", "in %d min", "at %s",
    "Next bus", "then", "min", "Lights", "Shortcuts", "System", "Weather",
    "CPU", "RAM", "GPU", "Disk", "Net", "No GPU", "H %d°  L %d°", "Connected", "All apps", "More", "On", "Off",
    {"Home", "Music", "System", "Lights", "Transit", "Agenda", "Shopping", "GitHub", "Shortcuts", "Settings"},
    "%d on", "Overview", "Media", "Home", "Nominal", "High load",
};
static const cx_str_t FR = {
    "En lecture", "Rien en lecture", "Lancez la musique sur votre PC", "À venir", "dans %d min", "à %s",
    "Prochain bus", "puis", "min", "Lumières", "Raccourcis", "Système", "Météo",
    "CPU", "RAM", "GPU", "Disque", "Réseau", "Pas de GPU", "Max %d°  Min %d°", "Connecté", "Toutes les apps", "Plus", "Allumée", "Éteinte",
    {"Accueil", "Musique", "Système", "Lumières", "Transport", "Agenda", "Courses", "GitHub", "Raccourcis", "Réglages"},
    "%d allumées", "Aperçu", "Média", "Maison", "Normal", "Charge élevée",
};

static uint32_t fb[CX_W * CX_H], ms;
static uint32_t tick(void) { return ms; }
static void flush(lv_display_t *d, const lv_area_t *a, uint8_t *px)
{
    int w = lv_area_get_width(a);
    for (int y = a->y1; y <= a->y2; y++) memcpy(&fb[y * CX_W + a->x1], px + (y - a->y1) * w * 4, w * 4);
    lv_display_flush_ready(d);
}
static int tap_x, tap_y; static bool tap_down;
static void touch(lv_indev_t *i, lv_indev_data_t *d)
{
    d->point.x = tap_x; d->point.y = tap_y;
    d->state = tap_down ? LV_INDEV_STATE_PRESSED : LV_INDEV_STATE_RELEASED;
}
static void run(int n) { for (int i = 0; i < n; i++) { ms += 10; lv_timer_handler(); } }

int main(int argc, char **argv)
{
    if (argc < 3) { fprintf(stderr, "usage: %s out.ppm a|b|c [en|fr] [all|mac|idle]\n", argv[0]); return 1; }
    lv_init(); lv_tick_set_cb(tick);
    lv_display_t *disp = lv_display_create(CX_W, CX_H);
    static uint32_t buf[CX_W * CX_H];
    lv_display_set_buffers(disp, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_PARTIAL);
    lv_display_set_flush_cb(disp, flush);
    lv_indev_t *in = lv_indev_create(); lv_indev_set_type(in, LV_INDEV_TYPE_POINTER); lv_indev_set_read_cb(in, touch);

    bool fr = argc > 3 && !strcmp(argv[3], "fr");
    const char *st = argc > 4 ? argv[4] : "all";
    cx_data_t d = {
        .fr = fr, .s = fr ? &FR : &EN, .hour = 9, .minute = 41, .second = 27,
        .greeting = fr ? "Bonjour" : "Good morning",
        .date = fr ? "mercredi 25 novembre" : "Wednesday, November 25",
        .weekday_short = fr ? "MER." : "WED", .day_month = fr ? "25 nov." : "Nov 25",
        .temp = -3, .hi = 1, .lo = -7, .wx = CX_WX_SNOW, .day = true, .wx_text = fr ? "Neige" : "Snow",
        .hourly = {-3, -2, -1, 0, 1, 0, -2, -4},
        .has_gpu = !strstr(st, "mac"), .online = true,
        .cpu = 23, .ram = 44, .gpu = 61, .disk = 43, .net_mbps = 2.3f, .cpu_temp = 54, .gpu_temp = 62,
        .ram_used_gb = 14.2f, .ram_total_gb = 32,
        .playing = !strstr(st, "idle"), .title = "Midnight City", .artist = "M83", .pos_s = 73, .dur_s = 243,
        .ev_title = fr ? "Revue de design" : "Design review", .ev_time = "10:30", .ev_in_min = 49,
        .bus_route = "24", .bus_dest = "Sherbrooke O", .bus_min = {3, 12, 25},
        .n_lights = 4,
        .lights = {{fr ? "Bureau" : "Desk", true, 80}, {fr ? "Ruban TV" : "TV strip", false, 45},
                   {fr ? "Chambre" : "Bedroom", true, -1}, {fr ? "Couloir" : "Hallway", false, -1}},
        .n_sc = 4,
        .sc = {{"GitHub", LV_SYMBOL_UPLOAD, 0x9F7AEA}, {"VS Code", LV_SYMBOL_EDIT, 0x3B9EFF},
               {fr ? "Micro" : "Mic", LV_SYMBOL_AUDIO, 0xFF5D73}, {fr ? "Verrou" : "Lock", LV_SYMBOL_EYE_CLOSE, 0x3DD68C}},
    };
    if (strstr(st, "busy")) { d.cpu = 96; d.cpu_temp = 88; d.ram = 84; d.ram_used_gb = 26.9f; }
    if (getenv("CX_TIME")) sscanf(getenv("CX_TIME"), "%d:%d", &d.hour, &d.minute);  // worst case: 23:58
    for (int i = 0; i < CX_HIST; i++) {
        d.cpu_hist[i] = fminf(99, fmaxf(3, d.cpu + 14 * sinf(i / 4.0f) + 6 * sinf(i * 1.7f)));
        d.gpu_hist[i] = fminf(98, fmaxf(5, d.gpu + 12 * sinf(i / 6.0f + 1) + 4 * sinf(i * 2.3f)));
        d.ram_hist[i] = d.ram - 3 + i / 14.0f;
    }
    d.cpu_hist[CX_HIST - 1] = d.cpu; d.gpu_hist[CX_HIST - 1] = d.gpu;

    lv_obj_t *scr = lv_screen_active();
    switch (argv[2][0]) {
    case 'a': concept_a_build(scr, &d); break;
    case 'b': concept_b_build(scr, &d); break;
    default:  concept_c_build(scr, &d); break;
    }
    run(100);
    if (getenv("CX_TAP") && sscanf(getenv("CX_TAP"), "%d,%d", &tap_x, &tap_y) == 2) {
        tap_down = true; run(10); tap_down = false; run(60);
    }
    printf("objects: %d (screen) + %d (top layer)\n", cx_count_objects(scr) - 1, cx_count_objects(lv_layer_top()) - 1);
    FILE *f = fopen(argv[1], "wb");
    fprintf(f, "P6\n%d %d\n255\n", CX_W, CX_H);
    for (int i = 0; i < CX_W * CX_H; i++) { uint32_t c = fb[i]; fputc(c >> 16 & 255, f); fputc(c >> 8 & 255, f); fputc(c & 255, f); }
    fclose(f);
    return 0;
}
