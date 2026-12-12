// What POST /update decides before and while it writes an image (ota.c does the I/O and the flash).
//
// Pure: no ESP-IDF, no flash, no clock; firmware/tests builds it (test_ota_check.c). ota.c reads
// the running firmware's state, the spare slot and the request, asks here, and sends the answer.
// What still needs the flash is ESP-IDF's: esp_ota_write() checks the image's magic byte and chip,
// esp_ota_end() its checksum, SHA-256 and (signed profile) signature.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "ota_consent.h"

// Where the app description (esp_app_desc_t) sits in an image: after the image header and the
// first segment's header (esp_app_format.h). ota.c checks every number here against ESP-IDF's
// structs when it is built.
#define OTA_IMAGE_HEADER_LEN   24
#define OTA_SEGMENT_HEADER_LEN 8
#define OTA_DESC_OFFSET        (OTA_IMAGE_HEADER_LEN + OTA_SEGMENT_HEADER_LEN)
#define OTA_DESC_LEN           256
#define OTA_DESC_END           (OTA_DESC_OFFSET + OTA_DESC_LEN)   // the bytes an image's checks need
#define OTA_DESC_MAGIC         0xABCD5432u                        // ESP_APP_DESC_MAGIC_WORD
#define OTA_DESC_MAGIC_AT      0
#define OTA_DESC_VERSION_AT    16
#define OTA_DESC_VERSION_LEN   32
#define OTA_DESC_PROJECT_AT    48
#define OTA_DESC_PROJECT_LEN   32

#define OTA_CONFIRM_AFTER_S 30   // a new firmware must run this long, on Wi-Fi, before it is kept

// An answer: status 0 = go on; otherwise the HTTP status and why (a literal).
typedef struct {
    int status;
    const char *why;
} ota_verdict_t;

// May this upload start? Asked before the "Allow?" grant is looked at, so a request that can't
// succeed doesn't spend a tap. The route gate has already checked the token.
typedef struct {
    bool pending_verify;   // the running firmware is still on trial (just updated, not confirmed)
    bool have_slot;        // there is a spare slot to write
    size_t slot_size;
    size_t content_len;    // the request's Content-Length
} ota_admit_in_t;

ota_verdict_t ota_admit_decide(const ota_admit_in_t *in);

// How the request is let past the "Allow?" question (ota_ask.c does it).
typedef enum {
    OTA_GRANT_ABSENT,      // no X-Bureau-Grant
    OTA_GRANT_PRESENT,     // one that fits OC_ID_LEN
    OTA_GRANT_UNREADABLE,  // there, but too long (or otherwise unreadable)
} ota_grant_hdr_t;

typedef enum {
    OTA_PATH_SPEND,   // spend the grant it carries (oc_consume)
    OTA_PATH_ASK,     // a computer from before the question: ask now and wait for the tap
    OTA_PATH_NONE,    // "Confirm updates here" is off and no downgrade asked: no question
    OTA_PATH_REFUSE,  // 403: not allowed on the board
} ota_path_t;

ota_path_t ota_grant_path(ota_grant_hdr_t hdr, bool confirm_enabled, bool forced);

// X-Bureau-Force: 1 needs a grant that allowed a downgrade.
bool ota_downgrade_ok(bool forced, const oc_grant_t *grant);

// The first `len` bytes of the image (at least OTA_DESC_END to pass): NULL when they may be
// written, else why not (a 400). A Bureau image (same project name as the running firmware's),
// the version the grant named if it named one, and not older than `my_version` unless the grant
// allowed a downgrade.
const char *ota_image_check(const uint8_t *img, size_t len, const char *my_project, const char *my_version,
                            const oc_grant_t *grant);

// The whole image's SHA-256 against the digest the grant named (lowercase hex; empty: none named).
// NULL when it matches or none was named, else why not.
const char *ota_digest_check(const uint8_t digest[32], const oc_grant_t *grant);

// After esp_ota_begin() refused because the running firmware is still on trial: seconds to wait
// before trying again, from the time since start-up.
int ota_retry_wait_s(int64_t up_s);
