// The three themes and the type scale. See ui_theme.h.
#include "ui_theme.h"

extern const uint8_t inter_med_start[] asm("_binary_Inter_Medium_ttf_start");
extern const uint8_t inter_med_end[] asm("_binary_Inter_Medium_ttf_end");
extern const uint8_t inter_semi_start[] asm("_binary_Inter_SemiBold_ttf_start");
extern const uint8_t inter_semi_end[] asm("_binary_Inter_SemiBold_ttf_end");

ui_theme_t TK;
ui_fonts_t FT;
static int s_theme = -1;

// Midnight: quiet near-black, dark tiles, colour only where it means something.
static const ui_theme_t MIDNIGHT = {
    .name = "Midnight", .dark = true, .fill_tiles = false,
    .bg = 0x090B0F, .surface = 0x15181E, .surface2 = 0x23272F, .press = 0x2E333D, .line = 0x23272F,
    .text = 0xF2F3F5, .text2 = 0x9BA2AE, .text3 = 0x5C636E,
    .accent = 0x6EA2FF, .accent_press = 0x9CC0FF, .on_accent = 0x08101E,
    .ok = 0x3DD68C, .warn = 0xF5A524, .hot = 0xF2555A, .info = 0x6EA2FF, .stale = 0x5C636E,
    .metric = {0x4FD1C5, 0xA48BFF, 0x6EA2FF},
    .sun = 0xFFC83D, .moon = 0xDDE2EA, .cloud = 0xAEB7C5, .rain = 0x6EA2FF,
    .toggle_off = 0x23272F, .slider_off = 0x23272F, .knob = 0xF2F3F5, .knob_line = 0x23272F,
    .scrim = 0x000000, .scrim_opa = LV_OPA_60,
    .id = {
        [UI_ID_HOME] = 0xF2F3F5, [UI_ID_CLOCK] = 0xF2F3F5, [UI_ID_WEATHER] = 0x67B7FF,
        [UI_ID_MUSIC] = 0xA48BFF, [UI_ID_SYSTEM] = 0x4FD1C5, [UI_ID_SHORTCUTS] = 0x8EC5FF,
        [UI_ID_LIGHTS] = 0xFFC24B, [UI_ID_SHOPPING] = 0xFF8FC7, [UI_ID_TRANSIT] = 0x5FDB9E,
        [UI_ID_AGENDA] = 0xFF7A66, [UI_ID_GITHUB] = 0x9BE15D, [UI_ID_SETTINGS] = 0xA9AFBB,
        [UI_ID_CONNECT] = 0xF5A524, [UI_ID_CLAUDE] = 0xE8916A,
    },
};

// Aurora: Concept B's bento board, every tile in its own colour.
static const ui_theme_t AURORA = {
    .name = "Aurora", .dark = true, .fill_tiles = true,
    .bg = 0x0E0F1D, .surface = 0x1E1F38, .surface2 = 0x2C2E50, .press = 0x3A3C64, .line = 0x2C2E50,
    .text = 0xFFFFFF, .text2 = 0xA6A8CC, .text3 = 0x666991,
    .accent = 0x8C72FF, .accent_press = 0xAE9BFF, .on_accent = 0xFFFFFF,
    .ok = 0x56E39A, .warn = 0xFFB23F, .hot = 0xFF5C6C, .info = 0x4CC6FF, .stale = 0x666991,
    .metric = {0xFF5C8D, 0x56E39A, 0x4CC6FF},
    .sun = 0xFFD45C, .moon = 0xFFFFFF, .cloud = 0xFFFFFF, .rain = 0xFFFFFF,
    .toggle_off = 0x2C2E50, .slider_off = 0x2C2E50, .knob = 0xFFFFFF, .knob_line = 0x2C2E50,
    .scrim = 0x05060F, .scrim_opa = LV_OPA_60,
    .id = {
        [UI_ID_HOME] = 0xF7F0E4, [UI_ID_CLOCK] = 0xF7F0E4, [UI_ID_WEATHER] = 0x5AA5FB,
        [UI_ID_MUSIC] = 0x6B4CFF, [UI_ID_SYSTEM] = 0x4CC6FF, [UI_ID_SHORTCUTS] = 0x8FA8FF,
        [UI_ID_LIGHTS] = 0xFFBB45, [UI_ID_SHOPPING] = 0xFF8FC7, [UI_ID_TRANSIT] = 0x62E3A6,
        [UI_ID_AGENDA] = 0xFF6F5B, [UI_ID_GITHUB] = 0x9BE15D, [UI_ID_SETTINGS] = 0xA4A7C4,
        [UI_ID_CONNECT] = 0xFFB23F, [UI_ID_CLAUDE] = 0xD9774E,
    },
};

// Frost: light, paper-white cards on a cool grey.
static const ui_theme_t FROST = {
    .name = "Frost", .dark = false, .fill_tiles = false,
    .bg = 0xE9ECF1, .surface = 0xFFFFFF, .surface2 = 0xE6E9EF, .press = 0xD5DAE3, .line = 0xE1E5EB,
    .text = 0x12151B, .text2 = 0x5B6370, .text3 = 0x9AA1AC,
    .accent = 0x2F6BEA, .accent_press = 0x1F55C7, .on_accent = 0xFFFFFF,
    .ok = 0x168C57, .warn = 0xC77A00, .hot = 0xD93B40, .info = 0x2F6BEA, .stale = 0x9AA1AC,
    .metric = {0x0E9C93, 0x7B5CF0, 0x2F6BEA},
    .sun = 0xF5A800, .moon = 0x8D97AA, .cloud = 0xA9B3C3, .rain = 0x2F6BEA,
    .toggle_off = 0xCDD3DC, .slider_off = 0xD5DAE3, .knob = 0xFFFFFF, .knob_line = 0xC5CBD5,
    .scrim = 0x1A1F2B, .scrim_opa = LV_OPA_40,
    .id = {
        [UI_ID_HOME] = 0x12151B, [UI_ID_CLOCK] = 0x12151B, [UI_ID_WEATHER] = 0x1F7FD6,
        [UI_ID_MUSIC] = 0x7351E8, [UI_ID_SYSTEM] = 0x0E9C93, [UI_ID_SHORTCUTS] = 0x2F6BEA,
        [UI_ID_LIGHTS] = 0xC98300, [UI_ID_SHOPPING] = 0xCC3F86, [UI_ID_TRANSIT] = 0x168C57,
        [UI_ID_AGENDA] = 0xDE4E37, [UI_ID_GITHUB] = 0x3E8E1F, [UI_ID_SETTINGS] = 0x5B6370,
        [UI_ID_CONNECT] = 0xC77A00, [UI_ID_CLAUDE] = 0xB9562F,
    },
};

static const ui_theme_t *const THEMES[UI_THEME_COUNT] = {&MIDNIGHT, &AURORA, &FROST};

static lv_font_t *ttf(bool semibold, int px)
{
    // No kerning: stb_truetype's pair lookups make redraws much slower.
    const uint8_t *start = semibold ? inter_semi_start : inter_med_start;
    const uint8_t *end = semibold ? inter_semi_end : inter_med_end;
    return lv_tiny_ttf_create_data_ex(start, end - start, px, LV_FONT_KERNING_NONE, 256);
}

void ui_theme_init(int theme)
{
    if (!FT.display) {
        FT.display = ttf(true, 96);
        FT.hero = ttf(true, 48);
        FT.metric = ttf(true, 32);
        FT.title = ttf(true, 24);
        FT.heading = ttf(true, 20);
        FT.body = ttf(false, 20);
        FT.label = ttf(false, 18);
        FT.caption = ttf(false, 16);
        FT.icon_sm = &lv_font_montserrat_14;
        FT.icon = &lv_font_montserrat_24;
        FT.icon_lg = &lv_font_montserrat_32;
    }
    ui_theme_load(theme);
}

void ui_theme_load(int theme)
{
    if (theme < 0 || theme >= UI_THEME_COUNT) theme = UI_THEME_MIDNIGHT;
    s_theme = theme;
    TK = *THEMES[theme];
}

int ui_theme_current(void) { return s_theme < 0 ? UI_THEME_MIDNIGHT : s_theme; }

const char *ui_theme_name(int theme)
{
    return theme >= 0 && theme < UI_THEME_COUNT ? THEMES[theme]->name : "";
}

uint32_t ui_mix(uint32_t a, uint32_t b, int pct_a)
{
    if (pct_a <= 0) return b;
    if (pct_a >= 100) return a;
    uint32_t out = 0;
    for (int sh = 0; sh <= 16; sh += 8) {
        int ca = (a >> sh) & 0xFF, cb = (b >> sh) & 0xFF;
        out |= (uint32_t)((ca * pct_a + cb * (100 - pct_a) + 50) / 100) << sh;
    }
    return out;
}

// HSL with integers: hue 0-1535 (six sectors of 256; -1 for a grey), saturation and lightness 0-255.
static void rgb_hsl(uint32_t c, int *h, int *s, int *l)
{
    int r = (c >> 16) & 0xFF, g = (c >> 8) & 0xFF, b = c & 0xFF;
    int mx = r > g ? (r > b ? r : b) : (g > b ? g : b), mn = r < g ? (r < b ? r : b) : (g < b ? g : b);
    int d = mx - mn;
    *l = (mx + mn) / 2;
    if (d == 0) {
        *h = -1;
        *s = 0;
        return;
    }
    *s = d * 255 / (mx + mn <= 255 ? mx + mn : 510 - mx - mn);
    int hh = mx == r ? (g - b) * 256 / d : mx == g ? 512 + (b - r) * 256 / d : 1024 + (r - g) * 256 / d;
    *h = hh < 0 ? hh + 1536 : hh;
}

static uint32_t hsl_rgb(int h, int s, int l)
{
    int c = (255 - (2 * l > 255 ? 2 * l - 255 : 255 - 2 * l)) * s / 255;  // chroma
    int hp = h % 512, x = c * (256 - (hp > 256 ? hp - 256 : 256 - hp)) / 256, m = l - c / 2;
    int r, g, b;
    switch (h / 256) {
    case 0: r = c, g = x, b = 0; break;
    case 1: r = x, g = c, b = 0; break;
    case 2: r = 0, g = c, b = x; break;
    case 3: r = 0, g = x, b = c; break;
    case 4: r = x, g = 0, b = c; break;
    default: r = c, g = 0, b = x; break;
    }
    r += m, g += m, b += m;
    r = r < 0 ? 0 : r > 255 ? 255 : r;
    g = g < 0 ? 0 : g > 255 ? 255 : g;
    b = b < 0 ? 0 : b > 255 ? 255 : b;
    return (uint32_t)(r << 16 | g << 8 | b);
}

uint32_t ui_mix_hue(uint32_t from, uint32_t to, int t)
{
    if (t <= 0) return from;
    if (t >= 256) return to;
    int h1, s1, l1, h2, s2, l2;
    rgb_hsl(from, &h1, &s1, &l1);
    rgb_hsl(to, &h2, &s2, &l2);
    if (h1 < 0 && h2 < 0) return ui_mix(to, from, t * 100 / 256);  // grey to grey
    if (h1 < 0) h1 = h2;
    if (h2 < 0) h2 = h1;
    int dh = h2 - h1;
    if (dh > 768) dh -= 1536;
    if (dh < -768) dh += 1536;
    int h = (h1 + dh * t / 256 + 1536) % 1536;
    return hsl_rgb(h, s1 + (s2 - s1) * t / 256, l1 + (l2 - l1) * t / 256);
}

int ui_luma(uint32_t c)
{
    return (int)((((c >> 16) & 0xFF) * 299 + ((c >> 8) & 0xFF) * 587 + (c & 0xFF) * 114) / 1000);
}

uint32_t ui_ink_on(uint32_t fill)
{
    return ui_luma(fill) > 150 ? 0x17162A : 0xFFFFFF;
}

uint32_t ui_load_color(float pct, uint32_t normal)
{
    return pct >= UI_LOAD_HOT ? TK.hot : pct >= UI_LOAD_WARN ? TK.warn : normal;
}

uint32_t ui_readable_accent(uint32_t c)
{
    // On dark surfaces a colour must be bright enough to read as text or a
    // thin bar; on light ones, dark enough. Mix towards white / black until it is.
    for (int i = 0; i < 8; i++) {
        int l = ui_luma(c);
        if (TK.dark ? l >= 120 : l <= 120) break;
        c = ui_mix(TK.dark ? 0xFFFFFF : 0x000000, c, 18);
    }
    if (TK.dark && ui_luma(c) > 225) c = ui_mix(0x000000, c, 10);  // not quite white: keep some colour
    return c;
}

ui_pal_t ui_pal(int id)
{
    uint32_t ident = id >= 0 && id < UI_ID_COUNT ? TK.id[id] : TK.accent;
    ui_pal_t p;
    if (TK.fill_tiles) {
        // Aurora: the tile is the identity colour; type in ink or white.
        p.bg = p.bg2 = ident;
        p.fg = ui_ink_on(ident);
        bool light_fill = p.fg != 0xFFFFFF;
        p.fg2 = ui_mix(p.fg, ident, light_fill ? 66 : 74);
        p.hi = p.fg;
        p.track = ui_mix(light_fill ? 0x000000 : 0xFFFFFF, ident, light_fill ? 14 : 16);
        p.btn = ui_mix(light_fill ? 0x000000 : 0xFFFFFF, ident, light_fill ? 10 : 14);
        p.btn_fg = p.fg;
        p.press = ui_mix(0x000000, ident, 14);
        if (id == UI_ID_SYSTEM || id == UI_ID_CONNECT) {
            // These tiles carry several colours of their own (rings, a warning): they stay dark.
            p.bg = p.bg2 = TK.surface;
            p.fg = TK.text;
            p.fg2 = TK.text2;
            p.hi = ident;
            p.track = TK.surface2;
            p.btn = TK.surface2;
            p.press = TK.press;
        }
        if (id == UI_ID_WEATHER) p.bg2 = ui_mix(0x2050D8, ident, 55);  // a sky
    } else {
        p.bg = p.bg2 = TK.surface;
        p.fg = TK.text;
        p.fg2 = TK.text2;
        p.hi = ident;
        p.track = TK.surface2;
        p.btn = TK.surface2;
        p.btn_fg = TK.text;
        p.press = TK.press;
    }
    return p;
}

uint32_t ui_temp_color(float c)
{
    if (c < 0) return TK.text3;
    return c >= 90 ? TK.hot : c >= 80 ? TK.warn : TK.text2;
}

ui_ambient_pal_t ui_ambient_pal(bool night)
{
    ui_ambient_pal_t p;
    if (night) {
        // Dim red on black: easy on dark-adapted eyes, nothing bright on screen.
        p.bg = 0x000000;
        p.fg = 0xA8321B;
        p.fg2 = 0x7A2614;
        p.fg3 = 0x4A170C;
        p.accent = 0xC9501E;
        p.alert = 0xC9501E;
        p.hot = 0xA8321B;
        p.dial = 0x1E0905;
        p.tick = 0x5A1C0E;
        return p;
    }
    // Midnight's ink on pure black; the accent follows the theme's (Frost's is too dark there).
    p.bg = 0x000000;
    p.fg = 0xF2F3F5;
    p.fg2 = 0x9BA2AE;
    p.fg3 = 0x5C636E;
    p.accent = TK.dark ? TK.accent : 0x6EA2FF;
    p.alert = 0xF5A524;  // Midnight's warn
    p.hot = 0xF2555A;    // Midnight's hot
    p.dial = 0x16191F;
    p.tick = 0x5C636E;
    return p;
}

const lv_font_t *ui_font_clock(void)
{
    static lv_font_t *f;
    // Only the digits and ':' are ever drawn, so the glyph cache stays small.
    if (!f) f = ttf(true, 184);
    return f ? f : FT.display;
}
