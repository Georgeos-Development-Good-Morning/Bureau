// Who may install firmware, and when: the decision logic behind the board's "Allow?" dialog.
//
// A computer that holds a token asks first (POST /update/request); the board shows a full-screen
// question; the computer polls (GET /update/status) and, only once someone tapped Allow, sends the
// image with the grant it was given (POST /update, X-Bureau-Grant). Nothing is waited for with a
// socket held open mid-body.
//
// Pure: no ESP-IDF, no LVGL, no locking (ota.c holds a mutex around every call), time passed in.
// Built by firmware/tests (test_ota_consent.c). Times are a wrapping millisecond clock.
#pragma once

#include <stdbool.h>
#include <stdint.h>

#define OC_ASK_MS      (60 * 1000)        // how long the board waits for a tap
#define OC_GRANT_MS    (5 * 60 * 1000)    // how long an Allow stays good for the image to arrive
#define OC_COOLDOWN_MS (15 * 1000)        // after Deny or no answer, nobody may ask again for this long
#define OC_ID_LEN      17                 // 16 hex digits + NUL
#define OC_NAME_LEN    32
#define OC_VERSION_LEN 32

typedef enum { OC_IDLE, OC_ASKING, OC_ALLOWED, OC_DENIED, OC_TIMEOUT } oc_state_t;

typedef enum {
    OC_REQ_ASKING,    // the board is asking now (a new question, or the same asker repeating itself)
    OC_REQ_ALLOWED,   // the user switched the question off in Settings: allowed without one
    OC_REQ_BUSY,      // another computer's question is open
    OC_REQ_COOLDOWN,  // a question was just refused or went unanswered
} oc_req_t;

typedef struct {
    oc_state_t state;
    uint32_t peer;        // who asked (an address; 0 = unknown); only that peer may poll or use the grant
    uint32_t since;       // when the state began
    uint32_t refused_at;  // when the last question ended unallowed
    bool refused;         // refused_at is set
    bool older;           // the asker said this install is a downgrade (--force)
    bool github;          // the asker found it on GitHub (the wording of the question changes)
    char id[OC_ID_LEN];
    char computer[OC_NAME_LEN];
    char version[OC_VERSION_LEN];
} oc_t;

void oc_init(oc_t *c);

// `id` is the caller's random 16 hex digits. `computer` and `version` are shown to the user
// (copied through a filter: UTF-8 for the name, letters, digits and . - + _ for the version).
// `enabled`: the "Confirm updates" setting.
oc_req_t oc_request(oc_t *c, uint32_t now, uint32_t peer, const char *id, const char *computer,
                    const char *version, bool older, bool github, bool enabled);

// The user's tap. False when there was no open question (it timed out a moment ago, say).
bool oc_answer(oc_t *c, uint32_t now, bool allow);

// What `peer` may learn about question `id`: its state, or OC_IDLE for a wrong id or peer or
// a grant that ran out. Moves a question nobody answered to OC_TIMEOUT.
oc_state_t oc_status(oc_t *c, uint32_t now, uint32_t peer, const char *id);

// Spends the grant: true once, for the right peer and id, while it is fresh. `forced`: the image
// is sent as an older one on purpose; only a grant whose question said so allows that.
bool oc_consume(oc_t *c, uint32_t now, uint32_t peer, const char *id, bool forced);

// A question is open (the dialog stays up).
bool oc_asking(oc_t *c, uint32_t now);
// Seconds left to answer, 0 when none is open.
int oc_remaining_s(const oc_t *c, uint32_t now);

// ---- the dialog's timing -------------------------------------------------------------------
// What the screen does with the question, apart from drawing it (ui.c draws; these decide, on
// the UI's own millisecond clock, with no LVGL).
#define OC_ARM_MS  800   // Allow is ignored this long after the dialog appears or the screen wakes
#define OC_POLL_MS 500   // how often the dialog asks whether the board is still asking

typedef struct {
    bool shown;
    uint32_t armed_at;   // Allow counts from armed_at + OC_ARM_MS
} oc_dialog_t;

// The dialog went up (arms Allow's delay) / came down.
void oc_dialog_open(oc_dialog_t *d, uint32_t now);
void oc_dialog_close(oc_dialog_t *d);
// The screen woke up: the touch that woke it must not answer.
void oc_dialog_woke(oc_dialog_t *d, uint32_t now);
// Does a tap on Allow count? Not while the screen is asleep or in the arming delay: the touch that
// wakes a dark screen (or lands as the dialog appears) is not a decision. Deny always counts.
bool oc_dialog_allow_counts(const oc_dialog_t *d, uint32_t now, bool screen_asleep);
// Poll result: the dialog should go away because the board stopped asking (timed out, or
// answered from another place).
bool oc_dialog_should_close(const oc_dialog_t *d, bool board_asking);
// While it is up the screen stays lit (sleep gives way) and Standby does not cover it.
bool oc_dialog_keeps_screen_lit(const oc_dialog_t *d);
