// See ota_consent.h.
#include "ota_consent.h"

#include <string.h>

#include "hub_proto.h"

static bool older_than(uint32_t now, uint32_t since, uint32_t span)
{
    return (uint32_t)(now - since) >= span;
}

static void expire(oc_t *c, uint32_t now)
{
    if (c->state == OC_ASKING && older_than(now, c->since, OC_ASK_MS)) {
        c->state = OC_TIMEOUT;
        c->since = now;
        c->refused = true;
        c->refused_at = now;
    } else if (c->state == OC_ALLOWED && older_than(now, c->since, OC_GRANT_MS)) {
        c->state = OC_IDLE;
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

oc_req_t oc_request(oc_t *c, uint32_t now, uint32_t peer, const char *id, const char *computer,
                    const char *version, bool older, bool github, bool enabled)
{
    expire(c, now);
    bool open = c->state == OC_ASKING || c->state == OC_ALLOWED;
    if (open && peer != c->peer) return OC_REQ_BUSY;
    if (c->state == OC_ASKING) return OC_REQ_ASKING;  // the same asker, asking again: same question
    if (!open && c->refused && !older_than(now, c->refused_at, OC_COOLDOWN_MS)) return OC_REQ_COOLDOWN;
    c->peer = peer;
    c->since = now;
    c->older = older;
    c->github = github;
    memset(c->id, 0, sizeof(c->id));
    strncpy(c->id, id ? id : "", sizeof(c->id) - 1);
    hub_utf8_copy(c->computer, sizeof(c->computer), computer ? computer : "");
    for (char *p = c->computer; *p; p++) {
        if (*p == '\n') *p = ' ';  // hub_utf8_copy keeps newlines; a name is one line
    }
    copy_version(c->version, sizeof(c->version), version);
    c->state = enabled ? OC_ASKING : OC_ALLOWED;
    return enabled ? OC_REQ_ASKING : OC_REQ_ALLOWED;
}

bool oc_answer(oc_t *c, uint32_t now, bool allow)
{
    expire(c, now);
    if (c->state != OC_ASKING) return false;
    c->since = now;
    if (allow) {
        c->state = OC_ALLOWED;
    } else {
        c->state = OC_DENIED;
        c->refused = true;
        c->refused_at = now;
    }
    return true;
}

oc_state_t oc_status(oc_t *c, uint32_t now, uint32_t peer, const char *id)
{
    expire(c, now);
    if (peer != c->peer || !id_ok(c, id)) return OC_IDLE;
    return c->state;
}

bool oc_consume(oc_t *c, uint32_t now, uint32_t peer, const char *id, bool forced)
{
    expire(c, now);
    if (c->state != OC_ALLOWED || peer != c->peer || !id_ok(c, id)) return false;
    if (forced && !c->older) return false;  // the question never said "older"
    c->state = OC_IDLE;
    return true;
}

bool oc_asking(oc_t *c, uint32_t now)
{
    expire(c, now);
    return c->state == OC_ASKING;
}

int oc_remaining_s(const oc_t *c, uint32_t now)
{
    if (c->state != OC_ASKING) return 0;
    uint32_t used = (uint32_t)(now - c->since);
    return used >= OC_ASK_MS ? 0 : (int)((OC_ASK_MS - used + 999) / 1000);
}

void oc_dialog_open(oc_dialog_t *d, uint32_t now)
{
    d->shown = true;
    d->armed_at = now;
}

void oc_dialog_close(oc_dialog_t *d)
{
    d->shown = false;
}

void oc_dialog_woke(oc_dialog_t *d, uint32_t now)
{
    d->armed_at = now;
}

bool oc_dialog_allow_counts(const oc_dialog_t *d, uint32_t now, bool screen_asleep)
{
    return d->shown && !screen_asleep && older_than(now, d->armed_at, OC_ARM_MS);
}

bool oc_dialog_should_close(const oc_dialog_t *d, bool board_asking)
{
    return d->shown && !board_asking;
}

bool oc_dialog_keeps_screen_lit(const oc_dialog_t *d)
{
    return d->shown;
}
