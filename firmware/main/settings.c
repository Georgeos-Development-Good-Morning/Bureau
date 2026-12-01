// Settings are kept in NVS (the board's small key-value flash store) as one
// bit per setting, plus how many bits were saved so that settings added in a
// later firmware keep their default. Bits 0-31 are "set_bits"; bits 32-63 are
// "set_bits2", which a firmware with 32 settings or fewer never reads (it reads
// its own bits from "set_bits" and keeps going: a rollback loses nothing). Number settings (SETN_*) are one byte each
// in a blob ("set_nums") whose length says how many were saved: a firmware
// without them never reads it, and one with more keeps defaults for the rest.
#include "settings.h"

#include <stdint.h>
#include <string.h>

#include "esp_log.h"
#include "nvs.h"

static const char *TAG = "settings";

_Static_assert(SET_COUNT <= 64, "settings are saved as the bits of two uint32_t");
_Static_assert(SETN_COUNT <= 32, "settings_load reads at most 32 number settings");

// What flash holds, so that saving unchanged settings doesn't write it again.
static uint64_t s_saved_bits;
static bool s_saved_known;
static uint8_t s_saved_nums[SETN_COUNT];
static bool s_nums_known;

void settings_load(settings_t *s)
{
    settings_defaults(s);
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return;  // nothing saved yet
    uint32_t lo = 0, hi = 0;
    uint8_t count = 0;
    if (nvs_get_u32(h, "set_bits", &lo) == ESP_OK && nvs_get_u8(h, "set_count", &count) == ESP_OK) {
        if (count > 32 && nvs_get_u32(h, "set_bits2", &hi) != ESP_OK) count = 32;  // second word lost
        uint64_t bits = (uint64_t)hi << 32 | lo;
        for (int i = 0; i < SET_COUNT && i < count; i++) s->on[i] = (bits >> i) & 1;
        s_saved_bits = bits;
        s_saved_known = count == SET_COUNT;
    }
    uint8_t nums[32];
    size_t len = sizeof(nums);
    if (nvs_get_blob(h, "set_nums", nums, &len) == ESP_OK) {
        settings_nums_apply(s, nums, len);
        memcpy(s_saved_nums, s->num, sizeof(s_saved_nums));
        s_nums_known = len == SETN_COUNT;
    }
    nvs_close(h);
}

void settings_save(const settings_t *s)
{
    uint64_t bits = 0;
    for (int i = 0; i < SET_COUNT; i++) bits |= (uint64_t)s->on[i] << i;
    bool bits_same = s_saved_known && bits == s_saved_bits;
    bool nums_same = s_nums_known && memcmp(s->num, s_saved_nums, sizeof(s_saved_nums)) == 0;
    if (bits_same && nums_same) return;
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, settings not saved");
        return;
    }
    if (!bits_same) {
        nvs_set_u32(h, "set_bits", (uint32_t)bits);
        if (SET_COUNT > 32) nvs_set_u32(h, "set_bits2", (uint32_t)(bits >> 32));
        nvs_set_u8(h, "set_count", SET_COUNT);
    }
    if (!nums_same) nvs_set_blob(h, "set_nums", s->num, sizeof(s->num));
    if (nvs_commit(h) != ESP_OK) {
        ESP_LOGW(TAG, "settings not saved");
    } else {
        s_saved_bits = bits;
        s_saved_known = true;
        memcpy(s_saved_nums, s->num, sizeof(s_saved_nums));
        s_nums_known = true;
    }
    nvs_close(h);
}
