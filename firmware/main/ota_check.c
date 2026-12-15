// See ota_check.h.
#include "ota_check.h"

#include <string.h>

#include "hub_proto.h"

ota_verdict_t ota_admit_decide(const ota_admit_in_t *in)
{
    if (in->pending_verify) {
        return (ota_verdict_t){503, "board is still confirming the current firmware; try again in a moment"};
    }
    if (!in->have_slot) return (ota_verdict_t){500, "no spare firmware slot"};
    if (in->content_len < OTA_DESC_END || in->content_len > in->slot_size) {
        return (ota_verdict_t){400, "wrong size for a firmware file"};
    }
    return (ota_verdict_t){0, ""};
}

ota_path_t ota_grant_path(ota_grant_hdr_t hdr, bool confirm_enabled, bool forced)
{
    switch (hdr) {
    case OTA_GRANT_PRESENT: return OTA_PATH_SPEND;
    case OTA_GRANT_UNREADABLE: return OTA_PATH_REFUSE;
    case OTA_GRANT_ABSENT: break;
    }
    return confirm_enabled || forced ? OTA_PATH_ASK : OTA_PATH_NONE;
}

bool ota_downgrade_ok(bool forced, const oc_grant_t *grant)
{
    return !forced || (grant && grant->allow_downgrade);
}

// A fixed-size field of the description as a string (it need not end in a 0).
static void field(char *out, const uint8_t *img, size_t at, size_t len)
{
    memcpy(out, img + OTA_DESC_OFFSET + at, len);
    out[len] = 0;
}

const char *ota_image_check(const uint8_t *img, size_t len, const char *my_project, const char *my_version,
                            const oc_grant_t *grant)
{
    if (!img || len < OTA_DESC_END) return "not Bureau firmware";
    const uint8_t *m = img + OTA_DESC_OFFSET + OTA_DESC_MAGIC_AT;
    uint32_t magic = (uint32_t)m[0] | (uint32_t)m[1] << 8 | (uint32_t)m[2] << 16 | (uint32_t)m[3] << 24;
    char project[OTA_DESC_PROJECT_LEN + 1];
    field(project, img, OTA_DESC_PROJECT_AT, OTA_DESC_PROJECT_LEN);
    if (magic != OTA_DESC_MAGIC || !my_project || strncmp(project, my_project, OTA_DESC_PROJECT_LEN) != 0) {
        return "not Bureau firmware";
    }
    char theirs[OTA_DESC_VERSION_LEN + 1], ours[OTA_DESC_VERSION_LEN + 1] = "";
    field(theirs, img, OTA_DESC_VERSION_AT, OTA_DESC_VERSION_LEN);
    if (my_version) strncpy(ours, my_version, OTA_DESC_VERSION_LEN);
    if (grant && grant->expected_version[0] && strcmp(theirs, grant->expected_version) != 0) {
        return "firmware version differs from the approved version";
    }
    if (!(grant && grant->allow_downgrade) && !hub_version_not_older(theirs, ours)) {
        return "older than this firmware: request downgrade approval with bureau update --force";
    }
    return NULL;
}

const char *ota_digest_check(const uint8_t digest[32], const oc_grant_t *grant)
{
    if (!grant || !grant->expected_sha256[0]) return NULL;
    static const char hex[] = "0123456789abcdef";
    char actual[OC_SHA256_LEN];
    for (size_t i = 0; i < 32; i++) {
        actual[2 * i] = hex[digest[i] >> 4];
        actual[2 * i + 1] = hex[digest[i] & 15];
    }
    actual[sizeof(actual) - 1] = 0;
    return hub_token_equal(actual, grant->expected_sha256) ? NULL : "firmware SHA-256 differs from the approved digest";
}

bool ota_ui_alive(uint32_t now_s, uint32_t beat_s)
{
    return beat_s != 0 && now_s - beat_s <= OTA_UI_ALIVE_S;
}

bool ota_confirm_ok(const ota_health_t *h)
{
    return h->up_s >= OTA_CONFIRM_AFTER_S && h->connected && h->serving && ota_ui_alive(h->up_s, h->ui_beat_s);
}

bool ota_trial_failed(const ota_health_t *h)
{
    return h->up_s >= OTA_FAIL_AFTER_S && h->up_s - h->ui_beat_s > OTA_UI_HUNG_S;  // a beat of 0: it never ran
}

int ota_retry_wait_s(int64_t up_s)
{
    return up_s >= 0 && up_s < OTA_CONFIRM_AFTER_S ? (int)(OTA_CONFIRM_AFTER_S - up_s) + 5 : 10;
}
