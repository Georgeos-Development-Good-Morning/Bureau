// The Internet view (see ui_internet_view.h). No LVGL.
#include "ui_internet_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_actions.h"
#include "ui_text.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

// One decimal below 100: "52.7", "486". (99.96 would print as "100.0".)
static void number(char *buf, int n, float v) { snprintf(buf, n, v < 99.95f ? "%.1f" : "%.0f", (double)v); }

static void amount(ui_net_amount_t *a, float v, const char *unit)
{
    a->unit[0] = 0;
    if (!(v >= 0)) {  // unknown, or not a number
        snprintf(a->value, sizeof(a->value), DASH);
        return;
    }
    number(a->value, sizeof(a->value), v);
    snprintf(a->unit, sizeof(a->unit), "%s", unit);
}

static void speed(ui_net_amount_t *a, float mbps)
{
    if (mbps >= 999.5f) amount(a, mbps / 1000, "Gb/s");
    else amount(a, mbps, "Mb/s");
}

static void data_text(char *buf, int n, float mb)
{
    char num[16];
    if (!(mb >= 0)) {
        snprintf(buf, n, DASH);
    } else if (mb < 999.5f) {
        snprintf(buf, n, "%.0f MB", (double)mb);
    } else {
        bool tb = mb >= 999500;
        number(num, sizeof(num), mb / (tb ? 1e6f : 1e3f));
        snprintf(buf, n, "%s %s", num, tb ? "TB" : "GB");
    }
}

void ui_internet_view(const ui_internet_t *d, int since_msg, int act, ui_internet_view_t *v)
{
    char t[24];
    memset(v, 0, sizeof(*v));
    v->stale = since_msg >= UI_NET_STALE_S;

    v->status = d->online == 1 ? "Online" : d->online == 0 ? "Offline" : DASH;
    v->status_tone = d->online < 0 || v->stale ? UI_NET_TONE_QUIET : d->online ? UI_NET_TONE_OK : UI_NET_TONE_HOT;
    if (d->online >= 0 && d->since_s >= 0) {
        ui_duration_text(t, sizeof(t), d->since_s + since_msg, false);
        snprintf(v->since, sizeof(v->since), "for %s", t);
    }
    if (d->has_drop) {
        if (d->drop_ago_s >= 0) {
            ui_duration_text(t, sizeof(t), d->drop_ago_s + since_msg, false);
            snprintf(v->drop, sizeof(v->drop), "%s ago", t);
        } else {
            snprintf(v->drop, sizeof(v->drop), DASH);
        }
        if (d->drop_for_s >= 0) {
            ui_duration_text(t, sizeof(t), d->drop_for_s, false);
            snprintf(v->drop_for, sizeof(v->drop_for), "lasted %s", t);
        }
    } else {
        snprintf(v->drop, sizeof(v->drop), "%s", d->online < 0 ? DASH : "None seen");
    }

    if (d->latency_ms >= 0) {
        snprintf(v->latency.value, sizeof(v->latency.value), "%d", d->latency_ms);
        snprintf(v->latency.unit, sizeof(v->latency.unit), "ms");
    } else {
        snprintf(v->latency.value, sizeof(v->latency.value), DASH);
    }
    v->latency_tone = d->latency_ms < 0 || v->stale ? UI_NET_TONE_QUIET
                      : d->latency_ms >= 250        ? UI_NET_TONE_HOT
                      : d->latency_ms >= 100        ? UI_NET_TONE_WARN
                                                    : UI_NET_TONE_TEXT;
    if (d->jitter_ms >= 0) snprintf(v->jitter, sizeof(v->jitter), "%.1f ms", (double)d->jitter_ms);
    else snprintf(v->jitter, sizeof(v->jitter), DASH);
    if (d->loss_pct >= 0) snprintf(v->loss, sizeof(v->loss), "%.1f %%", (double)d->loss_pct);
    else snprintf(v->loss, sizeof(v->loss), DASH);
    v->loss_tone = d->loss_pct < 0 || v->stale ? UI_NET_TONE_QUIET
                   : d->loss_pct >= 10         ? UI_NET_TONE_HOT
                   : d->loss_pct >= 3          ? UI_NET_TONE_WARN
                                               : UI_NET_TONE_TEXT;
    int peak = -1;
    for (int i = 0; i < d->n_hist; i++) {
        if (d->hist[i] > peak) peak = d->hist[i];
    }
    if (peak >= 0) snprintf(v->peak, sizeof(v->peak), "peak %d ms", peak);
    v->scale = peak > 50 ? peak : 50;  // a steady 12 ms must not fill the chart

    speed(&v->down, d->has_speed ? d->down_mbps : -1);
    speed(&v->up, d->has_speed ? d->up_mbps : -1);
    amount(&v->ping, d->has_speed ? d->ping_ms : -1, "ms");
    if (d->has_speed && d->speed_age_s >= 0) {
        ui_duration_text(t, sizeof(t), d->speed_age_s + since_msg, true);
        snprintf(v->tested, sizeof(v->tested), "%s ago", t);
    }
    // Started and not yet in a message (ACT_DONE): still busy, so it can't be asked for twice.
    bool running = d->test == UI_NET_TEST_RUNNING, asked = act == ACT_PENDING || act == ACT_DONE;
    v->button = running ? "Testing..." : asked ? "Starting..." : "Run test";
    v->can_test = !running && !asked && d->online != 0 && !v->stale;
    bool failed = d->test == UI_NET_TEST_FAILED && !asked;
    v->note = failed ? "The last test failed" : "Uses about 40 MB";
    v->note_tone = failed ? UI_NET_TONE_WARN : UI_NET_TONE_QUIET;

    data_text(v->today, sizeof(v->today), d->today_mb);
    data_text(v->month, sizeof(v->month), d->month_mb);
}

bool ui_internet_offline(const ui_model_t *m)
{
    return (m->caps & CAP_INTERNET) && m->internet_tick && m->internet.online == 0;
}
