// See ota_consent.h.
#include "ota_consent.h"

#include <string.h>

#include "hub_proto.h"

static bool older_than(uint64_t now, uint64_t since, uint32_t span)
{
    return (now - since) >= span;
}

static void clear_grant(oc_t *c)
{
    c->state = OC_IDLE;
    c->physically_approved = false;
    c->older = false;
    c->allow_downgrade = false;
    hub_memzero(c->id, sizeof(c->id));
    memset(c->version, 0, sizeof(c->version));
    memset(c->sha256, 0, sizeof(c->sha256));
}

static void expire(oc_t *c, uint64_t now)
{
    if (c->state == OC_ASKING && older_than(now, c->since, OC_ASK_MS)) {
        c->state = OC_TIMEOUT;
        c->since = now;
        c->refused = true;
        c->refused_at = now;
    } else if (c->state == OC_ALLOWED && older_than(now, c->since, OC_GRANT_MS)) {
        clear_grant(c);
    }
}

void oc_init(oc_t *c)
{
    memset(c, 0, sizeof(*c));
}

static bool id_ok(const oc_t *c, const char *id)
{
    return id && c->id[0] && hub_token_equal(id, c->id);
}

static void copy_version(char *dst, size_t cap, const char *src)
{
    size_t n = 0;
    for (; src && *src && n + 1 < cap; src++) {
        char ch = *src;
        bool ok = (ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
                  ch == '.' || ch == '-' || ch == '+' || ch == '_';
        dst[n++] = ok ? ch : '?';
    }
    dst[n] = 0;
}

oc_req_t oc_request(oc_t *c, uint64_t now, uint32_t peer, const char *id, const char *computer,
                    const char *version, const char *sha256, bool older, bool allow_downgrade,
                    bool github, bool enabled)
{
    expire(c, now);
    bool open = c->state == OC_ASKING || c->state == OC_ALLOWED;
    if (open && peer != c->peer) return OC_REQ_BUSY;
    if (c->state == OC_ASKING) {
        if (older != c->older || allow_downgrade != c->allow_downgrade ||
            strcmp(c->version, version ? version : "") ||
            strcmp(c->sha256, sha256 ? sha256 : "")) return OC_REQ_BUSY;
        return OC_REQ_ASKING;
    }
    if (!open && c->refused && !older_than(now, c->refused_at, OC_COOLDOWN_MS)) return OC_REQ_COOLDOWN;
    c->peer = peer;
    c->since = now;
    c->older = older;
    c->allow_downgrade = allow_downgrade;
    c->physically_approved = false;
    c->github = github;
    memset(c->id, 0, sizeof(c->id));
    strncpy(c->id, id ? id : "", sizeof(c->id) - 1);
    hub_utf8_copy(c->computer, sizeof(c->computer), computer ? computer : "");
    for (char *p = c->computer; *p; p++) {
        if (*p == '\n') *p = ' ';  // hub_utf8_copy keeps newlines; a name is one line
    }
    memset(c->version, 0, sizeof(c->version));
    copy_version(c->version, sizeof(c->version), version);
    memset(c->sha256, 0, sizeof(c->sha256));
    if (sha256) strncpy(c->sha256, sha256, sizeof(c->sha256) - 1);
    c->state = enabled ? OC_ASKING : OC_ALLOWED;
    return enabled ? OC_REQ_ASKING : OC_REQ_ALLOWED;
}

bool oc_answer(oc_t *c, uint64_t now, bool allow)
{
    expire(c, now);
    if (c->state != OC_ASKING) return false;
    c->since = now;
    if (allow) {
        c->physically_approved = true;
        c->state = OC_ALLOWED;
    } else {
        c->state = OC_DENIED;
        c->refused = true;
        c->refused_at = now;
    }
    return true;
}

oc_state_t oc_status(oc_t *c, uint64_t now, uint32_t peer, const char *id)
{
    expire(c, now);
    if (peer != c->peer || !id_ok(c, id)) return OC_IDLE;
    return c->state;
}

bool oc_consume(oc_t *c, uint64_t now, uint32_t peer, const char *id,
                bool confirm_enabled, oc_grant_t *out)
{
    expire(c, now);
    if (c->state != OC_ALLOWED || peer != c->peer || !id_ok(c, id)) return false;
    bool ok = !confirm_enabled || c->physically_approved;
    if (ok && out) {
        memcpy(out->expected_sha256, c->sha256, sizeof(out->expected_sha256));
        memcpy(out->expected_version, c->version, sizeof(out->expected_version));
        out->allow_downgrade = c->allow_downgrade;
    }
    clear_grant(c);
    return ok;
}

bool oc_asking(oc_t *c, uint64_t now)
{
    expire(c, now);
    return c->state == OC_ASKING;
}

int oc_remaining_s(oc_t *c, uint64_t now)
{
    expire(c, now);
    if (c->state != OC_ASKING) return 0;
    uint64_t used = now - c->since;
    return used >= OC_ASK_MS ? 0 : (int)((OC_ASK_MS - used + 999) / 1000);
}

void oc_dialog_open(oc_dialog_t *d, uint32_t now)
{
    d->shown = true;
    oc_dialog_woke(d, now);
}

void oc_dialog_close(oc_dialog_t *d)
{
    d->shown = false;
    oc_dialog_cancel_press(d);
}

void oc_dialog_woke(oc_dialog_t *d, uint32_t now)
{
    d->armed_at = now;
    oc_dialog_cancel_press(d);
}

bool oc_dialog_allow_counts(const oc_dialog_t *d, uint32_t now, bool screen_asleep)
{
    return d->shown && !screen_asleep && (uint32_t)(now - d->armed_at) >= OC_ARM_MS;
}

void oc_dialog_press(oc_dialog_t *d, uint32_t now, bool screen_asleep)
{
    d->press_valid = oc_dialog_allow_counts(d, now, screen_asleep);
    d->release_valid = false;
}

void oc_dialog_release(oc_dialog_t *d)
{
    d->release_valid = d->press_valid;
    d->press_valid = false;
}

void oc_dialog_cancel_press(oc_dialog_t *d)
{
    d->press_valid = false;
    d->release_valid = false;
}

bool oc_dialog_click(oc_dialog_t *d, bool screen_asleep)
{
    bool ok = d->release_valid && d->shown && !screen_asleep;
    oc_dialog_cancel_press(d);
    return ok;
}

bool oc_dialog_should_close(const oc_dialog_t *d, bool board_asking)
{
    return d->shown && !board_asking;
}

bool oc_dialog_keeps_screen_lit(const oc_dialog_t *d)
{
    return d->shown;
}
