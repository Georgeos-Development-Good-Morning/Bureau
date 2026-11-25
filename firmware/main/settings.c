// Settings are kept in NVS (the board's small key-value flash store) as one
// bit per setting, plus how many bits were saved so that settings added in a
// later firmware keep their default.
#include "settings.h"

#include <stdint.h>

#include "esp_log.h"
#include "nvs.h"

static const char *TAG = "settings";

_Static_assert(SET_COUNT <= 32, "settings are saved as the bits of one uint32_t");

// What flash holds, so that saving unchanged settings doesn't write it again.
static uint32_t s_saved_bits;
static bool s_saved_known;

void settings_load(settings_t *s)
{
    settings_defaults(s);
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return;  // nothing saved yet
    uint32_t bits = 0;
    uint8_t count = 0;
    if (nvs_get_u32(h, "set_bits", &bits) == ESP_OK && nvs_get_u8(h, "set_count", &count) == ESP_OK) {
        for (int i = 0; i < SET_COUNT && i < count; i++) s->on[i] = (bits >> i) & 1;
        s_saved_bits = bits;
        s_saved_known = count == SET_COUNT;
    }
    nvs_close(h);
}

void settings_save(const settings_t *s)
{
    uint32_t bits = 0;
    for (int i = 0; i < SET_COUNT; i++) bits |= (uint32_t)s->on[i] << i;
    if (s_saved_known && bits == s_saved_bits) return;
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, settings not saved");
        return;
    }
    nvs_set_u32(h, "set_bits", bits);
    nvs_set_u8(h, "set_count", SET_COUNT);
    if (nvs_commit(h) != ESP_OK) {
        ESP_LOGW(TAG, "settings not saved");
    } else {
        s_saved_bits = bits;
        s_saved_known = true;
    }
    nvs_close(h);
}
