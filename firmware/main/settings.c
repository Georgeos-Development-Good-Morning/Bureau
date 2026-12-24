// Settings are kept in NVS (the board's small key-value flash store) as one
// bit per setting, plus how many bits were saved so that settings added in a
// later firmware keep their default. Bits 0-31 are "set_bits"; bits 32-63 are
// "set_bits2", which a firmware with 32 settings or fewer never reads (it reads
// its own bits from "set_bits" and keeps going: a rollback loses nothing). Number settings (SETN_*) are one byte each
// in a blob ("set_nums") whose length says how many were saved: a firmware
// without them never reads it, and one with more keeps defaults for the rest.
// "dnd_hold" is settings_t.dnd_hold, written when the moon button is tapped under the night schedule.
#include "settings.h"

#include <stdint.h>
#include <string.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "nvs.h"
#include "saver.h"

static const char *TAG = "settings";

_Static_assert(SETN_COUNT <= 32, "settings_load reads at most 32 number settings");

// What flash holds, so that saving unchanged settings doesn't write it again.
static uint64_t s_saved_bits;
static bool s_saved_known;
static uint8_t s_saved_nums[SETN_COUNT];
static bool s_nums_known;
static int64_t s_saved_hold;
static bool s_hold_known = true;  // nothing saved reads as 0

static bool write_settings(void *ctx);
static SemaphoreHandle_t s_copy_lock;  // s_copy: the UI task copies in, the saver's write copies out
static settings_t s_copy;              // the settings as last changed
static int s_saver = -1;
static bool s_direct_pending;

void settings_load(settings_t *s)
{
    if (s_saver < 0) {
        s_copy_lock = xSemaphoreCreateMutex();
        if (s_copy_lock) s_saver = saver_add("the board's settings", SETTINGS_SAVE_DELAY_MS, true, true, write_settings, NULL);
    }
    settings_defaults(s);
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READONLY, &h) != ESP_OK) return;  // nothing saved yet
    settings_saved_t sv = {0};
    sv.have_lo = nvs_get_u32(h, "set_bits", &sv.lo) == ESP_OK;
    sv.have_count = nvs_get_u8(h, "set_count", &sv.count) == ESP_OK;
    sv.have_hi = sv.count > 32 && nvs_get_u32(h, "set_bits2", &sv.hi) == ESP_OK;
    uint64_t bits;
    int count = settings_migrate(&sv, &bits);
    if (count > 0) {
        settings_unpack(s, bits, count);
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
    if (nvs_get_i64(h, "dnd_hold", &s->dnd_hold) != ESP_OK) s->dnd_hold = 0;
    s_saved_hold = s->dnd_hold;
    nvs_close(h);
}

// One writer, either the saver under its write lock or the UI when registration failed.
static bool settings_save(const settings_t *s)
{
    uint64_t bits = settings_pack(s);
    bool bits_same = s_saved_known && bits == s_saved_bits;
    bool nums_same = s_nums_known && memcmp(s->num, s_saved_nums, sizeof(s_saved_nums)) == 0;
    bool hold_same = s_hold_known && s->dnd_hold == s_saved_hold;
    if (bits_same && nums_same && hold_same) return true;
    nvs_handle_t h;
    if (nvs_open("bureau", NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGW(TAG, "can't open storage, settings not saved");
        return false;
    }
    bool ok = true;
    if (!bits_same) {
        ok = nvs_set_u32(h, "set_bits", (uint32_t)bits) == ESP_OK;
        if (SET_COUNT > 32) ok &= nvs_set_u32(h, "set_bits2", (uint32_t)(bits >> 32)) == ESP_OK;
        ok &= nvs_set_u8(h, "set_count", SET_COUNT) == ESP_OK;
    }
    if (!nums_same) ok &= nvs_set_blob(h, "set_nums", s->num, sizeof(s->num)) == ESP_OK;
    if (!hold_same) ok &= nvs_set_i64(h, "dnd_hold", s->dnd_hold) == ESP_OK;
    ok &= nvs_commit(h) == ESP_OK;
    if (!ok) {
        s_saved_known = s_nums_known = s_hold_known = false;  // a partial save may have changed a key
        ESP_LOGW(TAG, "settings not saved");
    } else {
        s_saved_bits = bits;
        s_saved_known = true;
        memcpy(s_saved_nums, s->num, sizeof(s_saved_nums));
        s_nums_known = true;
        s_saved_hold = s->dnd_hold;
        s_hold_known = true;
    }
    nvs_close(h);
    return ok;
}

static bool write_settings(void *ctx)
{
    (void)ctx;
    settings_t s;
    xSemaphoreTake(s_copy_lock, portMAX_DELAY);
    s = s_copy;
    xSemaphoreGive(s_copy_lock);
    return settings_save(&s);
}

void settings_save_soon(const settings_t *s)
{
    if (s_saver < 0) {  // no saver: written now
        s_copy = *s;
        s_direct_pending = !settings_save(&s_copy);
        return;
    }
    xSemaphoreTake(s_copy_lock, portMAX_DELAY);
    s_copy = *s;
    xSemaphoreGive(s_copy_lock);
    if (!saver_edited(s_saver)) saver_flush(s_saver);  // no saver task: written now, as with no saver
}

bool settings_retry_direct(void)
{
    if (s_direct_pending) s_direct_pending = !settings_save(&s_copy);
    return !s_direct_pending;
}
