// The "Allow?" logic for firmware updates (main/ota_consent.c). Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ota_consent.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

#define ID "0123456789abcdef"
#define PC 7u

static oc_t c;
static oc_req_t ask(uint64_t now, uint32_t peer, const char *id, bool enabled)
{
    return oc_request(&c, now, peer, id, "DESK-PC", "1.2.3", "", false, false, false, enabled);
}

int main(void)
{
    oc_init(&c);
    // Nothing asked: nothing to poll, nothing to spend.
    CHECK(oc_status(&c, 0, PC, ID) == OC_IDLE && !oc_consume(&c, 0, PC, ID, false, NULL) && !oc_asking(&c, 0));

    // Ask, wait, Allow, send once.
    CHECK(ask(1000, PC, ID, true) == OC_REQ_ASKING);
    CHECK(oc_asking(&c, 1000) && oc_remaining_s(&c, 1000) == 60 && oc_remaining_s(&c, 31000) == 30);
    CHECK(strcmp(c.computer, "DESK-PC") == 0 && strcmp(c.version, "1.2.3") == 0);
    CHECK(oc_status(&c, 2000, PC, ID) == OC_ASKING);
    CHECK(!oc_consume(&c, 2000, PC, ID, false, NULL));                       // not before the tap
    CHECK(oc_status(&c, 2000, PC + 1, ID) == OC_IDLE);          // another peer learns nothing
    CHECK(oc_status(&c, 2000, PC, "ffffffffffffffff") == OC_IDLE);
    CHECK(oc_answer(&c, 5000, true) && !oc_asking(&c, 5000));
    CHECK(oc_status(&c, 5000, PC, ID) == OC_ALLOWED);
    CHECK(!oc_consume(&c, 5000, PC + 1, ID, false, NULL) && !oc_consume(&c, 5000, PC, "ffffffffffffffff", false, NULL));
    CHECK(oc_consume(&c, 6000, PC, ID, false, NULL));
    CHECK(!oc_consume(&c, 6000, PC, ID, false, NULL));                       // one image per Allow
    CHECK(!oc_answer(&c, 7000, true));                          // a late tap does nothing

    // A grant that was not used runs out.
    CHECK(ask(10000, PC, ID, true) == OC_REQ_ASKING && oc_answer(&c, 11000, true));
    CHECK(!oc_consume(&c, 11000 + OC_GRANT_MS, PC, ID, false, NULL));

    // Deny: 403 for the asker, and nobody may ask again for a while.
    CHECK(ask(1000000, PC, ID, true) == OC_REQ_ASKING && oc_answer(&c, 1001000, false));
    CHECK(oc_status(&c, 1001000, PC, ID) == OC_DENIED && !oc_consume(&c, 1001000, PC, ID, false, NULL));
    CHECK(ask(1002000, PC, ID, true) == OC_REQ_COOLDOWN);
    CHECK(ask(1001000 + OC_COOLDOWN_MS, PC + 1, ID, true) == OC_REQ_ASKING);

    // Nobody answers: the question times out, the same way, and cools down.
    oc_init(&c);
    CHECK(ask(500, PC, ID, true) == OC_REQ_ASKING);
    CHECK(oc_asking(&c, 500 + OC_ASK_MS - 1));
    CHECK(!oc_asking(&c, 500 + OC_ASK_MS));
    CHECK(oc_status(&c, 500 + OC_ASK_MS, PC, ID) == OC_TIMEOUT);
    CHECK(!oc_answer(&c, 500 + OC_ASK_MS + 10, true));          // a tap after the timeout
    CHECK(ask(500 + OC_ASK_MS + 10, PC, ID, true) == OC_REQ_COOLDOWN);
    CHECK(ask(500 + OC_ASK_MS + OC_COOLDOWN_MS, PC, ID, true) == OC_REQ_ASKING);

    // One question at a time; the same asker repeating itself gets the same question.
    oc_init(&c);
    CHECK(ask(0, PC, ID, true) == OC_REQ_ASKING);
    CHECK(ask(1000, PC + 1, "aaaaaaaaaaaaaaaa", true) == OC_REQ_BUSY);
    CHECK(ask(2000, PC, "bbbbbbbbbbbbbbbb", true) == OC_REQ_ASKING && strcmp(c.id, ID) == 0);
    CHECK(oc_answer(&c, 3000, true));
    CHECK(ask(4000, PC + 1, "cccccccccccccccc", true) == OC_REQ_BUSY);   // a grant is still out

    // Setting off: allowed at once, still bound to the asker and spent once.
    oc_init(&c);
    CHECK(ask(0, PC, ID, false) == OC_REQ_ALLOWED && !oc_asking(&c, 0));
    CHECK(oc_consume(&c, 10, PC, ID, false, NULL) && !oc_consume(&c, 20, PC, ID, false, NULL));

    // Names and versions are cleaned before they are shown.
    oc_init(&c);
    oc_request(&c, 0, PC, ID, "evil\x1b[2Jname\n", "1.0 <b>\n", "", true, false, true, true);
    CHECK(!strchr(c.computer, 0x1b) && !strchr(c.computer, '\n'));
    CHECK(!strchr(c.version, ' ') && !strchr(c.version, '<') && !strchr(c.version, '\n'));
    CHECK(c.older && !c.allow_downgrade && c.github);

    // Questions and grants cross the old 32-bit deadline without wrapping.
    oc_init(&c);
    uint64_t t = UINT32_MAX - 5000;
    CHECK(ask(t, PC, ID, true) == OC_REQ_ASKING && oc_asking(&c, t + 30000));
    CHECK(!oc_asking(&c, t + OC_ASK_MS));

    oc_init(&c);
    const char *sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    oc_grant_t grant = {0};
    CHECK(oc_request(&c, t, PC, ID, "desk", "1.2.0", sha, true, true, true, true) == OC_REQ_ASKING);
    CHECK(oc_request(&c, t + 1, PC, ID, "desk", "1.2.1", sha, true, true, true, true) == OC_REQ_BUSY);
    CHECK(oc_request(&c, t + 1, PC, ID, "desk", "1.2.0", "", true, true, true, true) == OC_REQ_BUSY);
    CHECK(oc_request(&c, t + 1, PC, ID, "desk", "1.2.0", sha, true, false, true, true) == OC_REQ_BUSY);
    CHECK(oc_answer(&c, t + 1, true) && c.physically_approved);
    CHECK(oc_consume(&c, t + 10000, PC, ID, true, &grant));
    CHECK(grant.allow_downgrade && strcmp(grant.expected_version, "1.2.0") == 0 &&
          strcmp(grant.expected_sha256, sha) == 0);
    CHECK(!c.id[0] && !c.sha256[0] && !c.version[0] && !c.physically_approved && !c.allow_downgrade);

    // An older version warning alone does not grant downgrade permission without explicit force.
    oc_init(&c);
    grant = (oc_grant_t){0};
    CHECK(oc_request(&c, t, PC, ID, "desk", "0.9.0", sha, true, false, false, false) == OC_REQ_ALLOWED);
    CHECK(c.older && !c.allow_downgrade);
    CHECK(oc_consume(&c, t + 1, PC, ID, false, &grant));
    CHECK(!grant.allow_downgrade && strcmp(grant.expected_version, "0.9.0") == 0);

    oc_init(&c);
    grant = (oc_grant_t){0};
    CHECK(oc_request(&c, t, PC, ID, "desk", "0.9.0", sha, true, false, false, true) == OC_REQ_ASKING);
    CHECK(oc_request(&c, t + 1, PC, ID, "desk", "0.9.0", sha, true, true, false, true) == OC_REQ_BUSY);
    CHECK(oc_answer(&c, t + 1, true));
    CHECK(oc_consume(&c, t + 2, PC, ID, true, &grant));
    CHECK(!grant.allow_downgrade);

    CHECK(ask(t, PC, ID, false) == OC_REQ_ALLOWED && !c.physically_approved);
    CHECK(!oc_consume(&c, t + 1, PC + 1, ID, true, &grant));
    CHECK(oc_status(&c, t + 1, PC, ID) == OC_ALLOWED);
    CHECK(!oc_consume(&c, t + 1, PC, ID, true, &grant));
    CHECK(oc_status(&c, t + 2, PC, ID) == OC_IDLE && !c.id[0]);
    CHECK(!oc_consume(&c, t + 2, PC, ID, false, &grant));

    CHECK(ask(t, PC, ID, false) == OC_REQ_ALLOWED);
    CHECK(oc_status(&c, t + (1ULL << 32), PC, ID) == OC_IDLE && !c.id[0]);
    CHECK(!oc_consume(&c, t + (1ULL << 32), PC, ID, false, &grant));

    // The dialog's timing, on the UI's clock.
    oc_dialog_t d = {0};
    CHECK(!oc_dialog_keeps_screen_lit(&d) && !oc_dialog_allow_counts(&d, 5000, false));   // nothing up
    CHECK(!oc_dialog_should_close(&d, false));
    oc_dialog_open(&d, 1000);
    CHECK(oc_dialog_keeps_screen_lit(&d));                                  // sleep and Standby give way
    CHECK(!oc_dialog_allow_counts(&d, 1000, false));                        // the touch that raised it
    CHECK(!oc_dialog_allow_counts(&d, 1000 + OC_ARM_MS - 1, false));
    CHECK(oc_dialog_allow_counts(&d, 1000 + OC_ARM_MS, false));             // armed
    CHECK(!oc_dialog_allow_counts(&d, 1000 + OC_ARM_MS, true));             // never while asleep
    oc_dialog_woke(&d, 9000);                                               // the screen woke: arm again
    CHECK(!oc_dialog_allow_counts(&d, 9000 + OC_ARM_MS - 1, false));
    CHECK(oc_dialog_allow_counts(&d, 9000 + OC_ARM_MS, false));
    ui_press_down(&d.press, 9000 + OC_ARM_MS, OC_ARM_MS, true);
    ui_press_up(&d.press);
    CHECK(!oc_dialog_click(&d, false));
    ui_press_down(&d.press, 9000 + OC_ARM_MS - 1, OC_ARM_MS, false);
    CHECK(oc_dialog_allow_counts(&d, 9000 + OC_ARM_MS + 1, false));
    ui_press_up(&d.press);
    CHECK(!oc_dialog_click(&d, false));  // holding across the delay is not an Allow
    ui_press_down(&d.press, 9000 + OC_ARM_MS, OC_ARM_MS, false);
    ui_press_up(&d.press);
    CHECK(oc_dialog_click(&d, false) && !oc_dialog_click(&d, false));
    ui_press_down(&d.press, 10000, OC_ARM_MS, false);
    ui_press_cancel(&d.press);
    ui_press_up(&d.press);
    CHECK(!oc_dialog_click(&d, false));
    CHECK(!oc_dialog_should_close(&d, true));                               // still asking: stays
    CHECK(oc_dialog_should_close(&d, false));                               // timed out or answered elsewhere
    oc_dialog_close(&d);
    CHECK(!oc_dialog_keeps_screen_lit(&d) && !oc_dialog_allow_counts(&d, 20000, false));
    ui_press_down(&d.press, 20000, OC_ARM_MS, false);  // a press that slips through once it is down
    ui_press_up(&d.press);
    CHECK(!oc_dialog_click(&d, false));
    // The tick clock may wrap while the dialog is up.
    oc_dialog_open(&d, 0xFFFFFFFFu - 100);
    CHECK(!oc_dialog_allow_counts(&d, 100, false));                         // 201 ms later
    CHECK(oc_dialog_allow_counts(&d, 800, false));                          // 901 ms later
    // A question nobody answers ends by itself (oc_asking false); the dialog follows at its next poll.
    oc_init(&c);
    CHECK(ask(0, PC, ID, true) == OC_REQ_ASKING);
    oc_dialog_open(&d, 0);
    CHECK(!oc_dialog_should_close(&d, oc_asking(&c, OC_ASK_MS - 1)));
    CHECK(oc_dialog_should_close(&d, oc_asking(&c, OC_ASK_MS)));

    printf("ota_consent tests passed (%d checks)\n", checks);
    return 0;
}
