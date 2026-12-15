// What POST /update decides (main/ota_check.c): may the upload start, how it passes the "Allow?"
// question, is the image a Bureau build of an acceptable version, does its digest match. Tables
// of cases. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ota_check.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define N(a) (sizeof(a) / sizeof((a)[0]))

#define SLOT (7u * 1024 * 1024)

static void test_admit(void)
{
    static const struct {
        ota_admit_in_t in;
        int status;
        const char *why;   // a word of the reason
    } cases[] = {
        {{false, true, SLOT, 1200000}, 0, ""},
        {{false, true, SLOT, OTA_DESC_END}, 0, ""},              // just the description: the size is fine
        {{false, true, SLOT, SLOT}, 0, ""},                      // exactly the slot
        {{false, true, SLOT, SLOT + 1}, 400, "wrong size"},
        {{false, true, SLOT, OTA_DESC_END - 1}, 400, "wrong size"},
        {{false, true, SLOT, 0}, 400, "wrong size"},             // no body (or chunked: no length)
        {{false, false, 0, 1200000}, 500, "no spare"},
        {{true, true, SLOT, 1200000}, 503, "still confirming"},
        // The firmware on trial comes first: no other answer would let the next try succeed.
        {{true, false, 0, 0}, 503, "still confirming"},
        {{false, false, 0, 0}, 500, "no spare"},                 // then the slot, then the size
    };
    for (size_t i = 0; i < N(cases); i++) {
        ota_verdict_t v = ota_admit_decide(&cases[i].in);
        CHECK(v.status == cases[i].status);
        CHECK(v.why && strstr(v.why, cases[i].why));
    }
}

static void test_grant_path(void)
{
    static const struct {
        ota_grant_hdr_t hdr;
        bool confirm, forced;
        ota_path_t path;
    } cases[] = {
        // A grant is always spent, whatever the setting (oc_consume checks it was a tap).
        {OTA_GRANT_PRESENT, true, false, OTA_PATH_SPEND},
        {OTA_GRANT_PRESENT, false, false, OTA_PATH_SPEND},
        {OTA_GRANT_PRESENT, true, true, OTA_PATH_SPEND},
        {OTA_GRANT_PRESENT, false, true, OTA_PATH_SPEND},
        // One that doesn't fit is refused, never treated as absent.
        {OTA_GRANT_UNREADABLE, true, false, OTA_PATH_REFUSE},
        {OTA_GRANT_UNREADABLE, false, false, OTA_PATH_REFUSE},
        {OTA_GRANT_UNREADABLE, false, true, OTA_PATH_REFUSE},
        // None: an older companion is asked on the board, unless the question is off and no
        // downgrade is wanted.
        {OTA_GRANT_ABSENT, true, false, OTA_PATH_ASK},
        {OTA_GRANT_ABSENT, true, true, OTA_PATH_ASK},
        {OTA_GRANT_ABSENT, false, true, OTA_PATH_ASK},
        {OTA_GRANT_ABSENT, false, false, OTA_PATH_NONE},
    };
    for (size_t i = 0; i < N(cases); i++) {
        CHECK(ota_grant_path(cases[i].hdr, cases[i].confirm, cases[i].forced) == cases[i].path);
    }
    oc_grant_t down = {.allow_downgrade = true}, up = {0};
    CHECK(ota_downgrade_ok(false, &up) && ota_downgrade_ok(false, &down) && ota_downgrade_ok(false, NULL));
    CHECK(ota_downgrade_ok(true, &down));
    CHECK(!ota_downgrade_ok(true, &up) && !ota_downgrade_ok(true, NULL));
}

// The first bytes of an image whose description says `project` and `version`.
static uint8_t img[OTA_DESC_END + 16];
static void make(uint32_t magic, const char *project, const char *version)
{
    memset(img, 0xEE, sizeof(img));
    img[0] = 0xE9;  // ESP_IMAGE_HEADER_MAGIC (esp_ota_write's to check)
    uint8_t *d = img + OTA_DESC_OFFSET;
    memset(d, 0, OTA_DESC_LEN);
    for (int i = 0; i < 4; i++) d[OTA_DESC_MAGIC_AT + i] = (uint8_t)(magic >> (8 * i));
    memcpy(d + OTA_DESC_VERSION_AT, version, strnlen(version, OTA_DESC_VERSION_LEN));
    memcpy(d + OTA_DESC_PROJECT_AT, project, strnlen(project, OTA_DESC_PROJECT_LEN));
}

static void test_image(void)
{
    static const char *const NOT_OURS = "not Bureau firmware";
    static const char *const OLDER = "older than this firmware";
    static const char *const OTHER = "differs from the approved version";
    static const struct {
        uint32_t magic;
        const char *project, *version;
        size_t len;
        const char *expected;   // grant's version ("" none)
        bool downgrade;
        const char *why;        // NULL: accepted; else a part of the reason
    } cases[] = {
        {OTA_DESC_MAGIC, "bureau", "0.3.100", OTA_DESC_END, "", false, NULL},
        {OTA_DESC_MAGIC, "bureau", "0.3.10", OTA_DESC_END, "", false, NULL},       // the same version
        {OTA_DESC_MAGIC, "bureau", "1.0", OTA_DESC_END + 16, "", false, NULL},
        {OTA_DESC_MAGIC, "bureau", "0.3.9", OTA_DESC_END, "", false, OLDER},
        {OTA_DESC_MAGIC, "bureau", "0.3.9", OTA_DESC_END, "", true, NULL},         // downgrade allowed
        {OTA_DESC_MAGIC, "bureau", "abc1234", OTA_DESC_END, "", false, OLDER},     // no order: not newer
        {OTA_DESC_MAGIC, "bureau", "abc1234", OTA_DESC_END, "", true, NULL},
        {OTA_DESC_MAGIC, "bureau", "0.4.0", OTA_DESC_END, "0.4.0", false, NULL},   // the approved one
        {OTA_DESC_MAGIC, "bureau", "0.4.1", OTA_DESC_END, "0.4.0", false, OTHER},
        {OTA_DESC_MAGIC, "bureau", "0.4.0", OTA_DESC_END, "0.4.0x", false, OTHER},
        {OTA_DESC_MAGIC, "bureau", "0.2.0", OTA_DESC_END, "0.2.0", true, NULL},
        {OTA_DESC_MAGIC, "bureau", "0.2.0", OTA_DESC_END, "0.2.0", false, OLDER},
        {OTA_DESC_MAGIC, "bureau", "0.2.0", OTA_DESC_END, "0.2.1", true, OTHER},   // the version first
        {OTA_DESC_MAGIC, "other", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {OTA_DESC_MAGIC, "bureau2", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {OTA_DESC_MAGIC, "burea", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {OTA_DESC_MAGIC, "", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {0xABCD5433u, "bureau", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {0, "bureau", "9.9.9", OTA_DESC_END, "", false, NOT_OURS},
        {OTA_DESC_MAGIC, "bureau", "9.9.9", OTA_DESC_END - 1, "", false, NOT_OURS},  // too short to tell
        {OTA_DESC_MAGIC, "bureau", "9.9.9", 0, "", false, NOT_OURS},
    };
    for (size_t i = 0; i < N(cases); i++) {
        make(cases[i].magic, cases[i].project, cases[i].version);
        oc_grant_t g = {.allow_downgrade = cases[i].downgrade};
        strcpy(g.expected_version, cases[i].expected);
        const char *why = ota_image_check(img, cases[i].len, "bureau", "0.3.10", &g);
        if (!cases[i].why) {
            if (why) fprintf(stderr, "case %zu: %s\n", i, why);
            CHECK(why == NULL);
        } else {
            CHECK(why && strstr(why, cases[i].why));
        }
    }
    // Fields that fill their 32 bytes (no 0 at the end) are read within them.
    char long_name[OTA_DESC_PROJECT_LEN + 1];
    memset(long_name, 'b', OTA_DESC_PROJECT_LEN);
    long_name[OTA_DESC_PROJECT_LEN] = 0;
    char long_version[OTA_DESC_VERSION_LEN + 1];
    memset(long_version, '9', OTA_DESC_VERSION_LEN);
    long_version[OTA_DESC_VERSION_LEN] = 0;
    make(OTA_DESC_MAGIC, long_name, long_version);
    oc_grant_t none = {.allow_downgrade = true};
    CHECK(ota_image_check(img, OTA_DESC_END, long_name, "0.1", &none) == NULL);
    long_name[5] = 'x';
    CHECK(ota_image_check(img, OTA_DESC_END, long_name, "0.1", &none) != NULL);
    // A running firmware whose own fields fill 32 bytes: read within them too.
    make(OTA_DESC_MAGIC, "bureau", "0.3.10");
    char mine[OTA_DESC_VERSION_LEN];
    memset(mine, '1', sizeof(mine));   // not 0-terminated, as esp_app_desc_t's may be
    oc_grant_t plain = {0};
    CHECK(ota_image_check(img, OTA_DESC_END, "bureau", mine, &plain) != NULL);  // unreadable: not newer
    // No image, no project, no grant.
    CHECK(ota_image_check(NULL, OTA_DESC_END, "bureau", "0.1", &plain) != NULL);
    CHECK(ota_image_check(img, OTA_DESC_END, NULL, "0.1", &plain) != NULL);
    CHECK(ota_image_check(img, OTA_DESC_END, "bureau", "0.1", NULL) == NULL);
    CHECK(ota_image_check(img, OTA_DESC_END, "bureau", "9.0", NULL) != NULL);
}

static void test_digest(void)
{
    uint8_t d[32];
    for (int i = 0; i < 32; i++) d[i] = (uint8_t)(i * 9 + 1);
    static const char HEX[] = "010a131c252e374049525b646d767f88919aa3acb5bec7d0d9e2ebf4fd060f18";
    oc_grant_t g = {0};
    CHECK(ota_digest_check(d, &g) == NULL);         // none named
    CHECK(ota_digest_check(d, NULL) == NULL);
    strcpy(g.expected_sha256, HEX);
    CHECK(ota_digest_check(d, &g) == NULL);
    d[31] ^= 1;
    CHECK(ota_digest_check(d, &g) != NULL);
    d[31] ^= 1;
    g.expected_sha256[0] = '1';
    CHECK(ota_digest_check(d, &g) != NULL);
    // ota_ask.c lowercases the header: uppercase here never matches.
    strcpy(g.expected_sha256, HEX);
    g.expected_sha256[3] = 'A';
    CHECK(ota_digest_check(d, &g) != NULL);
}

static void test_retry(void)
{
    static const struct { int64_t up_s; int wait_s; } cases[] = {
        {0, 35}, {1, 34}, {29, 6}, {30, 10}, {31, 10}, {100000, 10}, {-1, 10},
    };
    for (size_t i = 0; i < N(cases); i++) CHECK(ota_retry_wait_s(cases[i].up_s) == cases[i].wait_s);
}

// A new firmware is kept only with a working UI: before, one whose screen hung was kept for good.
static void test_confirm(void)
{
    ota_health_t h = {.up_s = OTA_CONFIRM_AFTER_S, .ui_beat_s = OTA_CONFIRM_AFTER_S - 1, .connected = true, .serving = true};
    CHECK(ota_confirm_ok(&h));
    h.up_s--;
    CHECK(!ota_confirm_ok(&h));  // too soon
    h.up_s++;
    h.connected = false;
    CHECK(!ota_confirm_ok(&h));
    h.connected = true;
    h.serving = false;
    CHECK(!ota_confirm_ok(&h));
    h.serving = true;
    // The UI beat until second 20, then hung: never kept, however long it runs.
    h.ui_beat_s = 20;
    static const uint32_t later[] = {30, 60, 3600, 4294967, 4294967 + 20, 4294967 + 25, 400000000};
    for (size_t i = 0; i < N(later); i++) {
        h.up_s = later[i];
        CHECK(!ota_confirm_ok(&h));
    }
    h.ui_beat_s = 0;  // it never started
    h.up_s = 31;
    CHECK(!ota_confirm_ok(&h));
    // A UI busy for a moment is only confirmed later: the next beat is enough.
    h.up_s = 100;
    h.ui_beat_s = 94;
    CHECK(!ota_confirm_ok(&h));
    h.ui_beat_s = 100;
    CHECK(ota_confirm_ok(&h));

    // Hung for a minute, once it had two to start: given up. Wi-Fi has no say in it.
    for (int online = 0; online < 2; online++) {
        ota_health_t t = {.up_s = 10000, .ui_beat_s = 10000 - OTA_UI_HUNG_S, .connected = online, .serving = online};
        CHECK(!ota_trial_failed(&t));
        t.ui_beat_s--;
        CHECK(ota_trial_failed(&t) && !ota_confirm_ok(&t));
        t.ui_beat_s = t.up_s;
        CHECK(!ota_trial_failed(&t));
        t.ui_beat_s = 0;  // it never started
        t.up_s = OTA_FAIL_AFTER_S - 1;
        CHECK(!ota_trial_failed(&t));
        t.up_s++;
        CHECK(ota_trial_failed(&t));
    }

    CHECK(!ota_ui_alive(3, 0) && ota_ui_alive(3, 3));
    CHECK(ota_ui_alive(50 + OTA_UI_ALIVE_S, 50) && !ota_ui_alive(51 + OTA_UI_ALIVE_S, 50));
    CHECK(ota_ui_alive(1, 0xFFFFFFFEu) && !ota_ui_alive(10, 0xFFFFFFFEu));  // over the clock's wrap
}

int main(void)
{
    test_admit();
    test_grant_path();
    test_image();
    test_digest();
    test_retry();
    test_confirm();
    printf("test_ota_check: %d checks passed\n", checks);
    return 0;
}
