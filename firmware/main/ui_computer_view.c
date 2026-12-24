// How the computer reads. See ui_computer_view.h.
#include "ui_computer_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_age.h"
#include "ui_text.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

int ui_cv_round(float pct)
{
    if (!(pct >= 0)) return -1;  // unknown, and NaN
    if (pct > 100) return 100;
    return (int)(pct + 0.5f) > 100 ? 100 : (int)(pct + 0.5f);
}

int ui_cv_tone(int kind, int pct)
{
    int warn = kind == UI_CV_DISK ? UI_CV_DISK_WARN_PCT : UI_CV_WARN_PCT;
    int hot = kind == UI_CV_DISK ? UI_CV_DISK_HOT_PCT : UI_CV_HOT_PCT;
    return pct >= hot ? UI_CV_TONE_HOT : pct >= warn ? UI_CV_TONE_WARN : UI_CV_TONE_CALM;
}

void ui_cv_last_seen(int age_s, char *buf, int n)
{
    int min = age_s / 60;
    if (min < 1) snprintf(buf, n, "%s", "Last seen just now");
    else if (min < 60) snprintf(buf, n, "Last seen %d min ago", min);
    else snprintf(buf, n, "Last seen %d h ago", min / 60);
}

static int hist_avg(const uint8_t *h)
{
    int sum = 0, n = 0;
    for (int i = 0; i < UI_CHART_POINTS; i++) {
        if (h[i] != 255) {
            sum += h[i];
            n++;
        }
    }
    return n ? (sum + n / 2) / n : -1;
}

static void memory_text(int used_mb, int total_mb, char *buf, int n)
{
    if (used_mb < 0) snprintf(buf, n, "%s / %d GB", DASH, (total_mb + 512) / 1024);
    else snprintf(buf, n, "%.1f / %d GB", used_mb / 1024.0f, (total_mb + 512) / 1024);
}

static void disk_texts(const ui_stats_t *s, ui_cv_t *v)
{
    v->disk_used[0] = v->disk_free[0] = 0;
    if (!s || s->disk_total_gb <= 0) return;
    char total[16];
    ui_thousands((int)(s->disk_total_gb + 0.5f), total, sizeof(total));
    if (s->disk_used_gb < 0) {
        snprintf(v->disk_used, sizeof(v->disk_used), "%s / %s GB", DASH, total);
        return;
    }
    char used[16];
    ui_thousands((int)(s->disk_used_gb + 0.5f), used, sizeof(used));
    snprintf(v->disk_used, sizeof(v->disk_used), "%s / %s GB", used, total);
    float free_gb = s->disk_total_gb - s->disk_used_gb;
    snprintf(v->disk_free, sizeof(v->disk_free), "%d GB free", (int)(free_gb < 0 ? 0 : free_gb + 0.5f));
}

static void meter(const ui_model_t *m, const ui_stats_t *s, int kind, ui_cv_meter_t *out)
{
    memset(out, 0, sizeof(*out));
    out->kind = kind;
    float pct = -1;
    if (s) {
        switch (kind) {
        case UI_CV_CPU:
            pct = s->cpu_load;
            { int avg = hist_avg(m->hist[0]); if (avg >= 0) snprintf(out->sub, sizeof(out->sub), "avg %d %%", avg); }
            break;
        case UI_CV_RAM:
            pct = s->ram_pct;
            if (s->ram_total_mb > 0) memory_text(s->ram_used_mb, s->ram_total_mb, out->sub, sizeof(out->sub));
            break;
        case UI_CV_GPU:
            pct = s->gpu_load;
            if (s->vram_total_mb > 0) memory_text(s->vram_used_mb, s->vram_total_mb, out->sub, sizeof(out->sub));
            break;
        case UI_CV_DISK: {
            pct = ui_disk_pct(s);
            ui_cv_t t;
            disk_texts(s, &t);
            snprintf(out->sub, sizeof(out->sub), "%s", t.disk_used);
            break;
        }
        default: break;
        }
    }
    out->pct = ui_cv_round(pct);
    out->tone = ui_cv_tone(kind, out->pct);
}

void ui_computer_view(const ui_model_t *m, uint32_t now, bool last_numbers, ui_cv_t *v)
{
    memset(v, 0, sizeof(*v));
    bool live = m->have_stats;
    bool ever = m->have_stats || m->stats_ever;
    v->state = live ? UI_CV_LIVE : ever ? UI_CV_STALE : UI_CV_WAITING;
    const ui_stats_t *s = live || (last_numbers && ever) ? &m->stats : NULL;

    int kinds[3], n = 0;
    if (m->caps & CAP_STATS_CPU) kinds[n++] = UI_CV_CPU;
    if (m->caps & CAP_STATS_RAM) kinds[n++] = UI_CV_RAM;
    if (m->caps & CAP_STATS_GPU) kinds[n++] = UI_CV_GPU;
    else if (m->caps & CAP_STATS_DISK) kinds[n++] = UI_CV_DISK;
    for (int i = 0; i < n; i++) meter(m, s, kinds[i], &v->m[i]);
    v->n = n;
    bool disk = (m->caps & CAP_STATS_DISK) != 0;
    v->disk_apart = disk && !(n && kinds[n - 1] == UI_CV_DISK);
    if (disk) meter(m, s, UI_CV_DISK, &v->disk);
    else v->disk.kind = UI_CV_NONE;
    if (disk) disk_texts(s, v);

    // The mood: the busiest of CPU, GPU and (once it is hot) RAM, or a part at 90 degrees. The disk
    // never changes it.
    const ui_stats_t *ls = live ? &m->stats : NULL;
    int top = -1, ram = -1;
    if (ls && (m->caps & CAP_STATS_CPU)) top = ui_cv_round(ls->cpu_load);
    if (ls && (m->caps & CAP_STATS_GPU) && ui_cv_round(ls->gpu_load) > top) top = ui_cv_round(ls->gpu_load);
    if (ls && (m->caps & CAP_STATS_RAM)) ram = ui_cv_round(ls->ram_pct);
    if (ram >= UI_CV_HOT_PCT && ram > top) top = ram;
    bool hot_part = ls && (ls->cpu_temp >= 90 || ls->gpu_temp >= 90);
    v->mood = top >= UI_CV_HOT_PCT || hot_part ? UI_CV_MOOD_HIGH : top >= UI_CV_WARN_PCT ? UI_CV_MOOD_BUSY : UI_CV_MOOD_CALM;
    static const char *const MOOD[] = {[UI_CV_MOOD_CALM] = "Calm", [UI_CV_MOOD_BUSY] = "Busy", [UI_CV_MOOD_HIGH] = "High load"};
    v->mood_name = MOOD[v->mood];
    if (v->state == UI_CV_WAITING) snprintf(v->pill, sizeof(v->pill), "%s", "Waiting for the computer");
    else if (v->state == UI_CV_STALE) ui_cv_last_seen(ui_age_s(now, m->stats_tick), v->pill, sizeof(v->pill));
    else snprintf(v->pill, sizeof(v->pill), "%s", v->mood_name);
}

float ui_disk_pct(const ui_stats_t *s)
{
    if (s->disk_total_gb <= 0 || s->disk_used_gb < 0) return -1;
    float p = 100.0f * s->disk_used_gb / s->disk_total_gb;
    return p > 100 ? 100 : p;
}

void ui_cv_line(const ui_model_t *m, char *buf, int n)
{
    buf[0] = 0;
    int cpu = m->have_stats ? ui_cv_round(m->stats.cpu_load) : -1;
    if (cpu >= 0) snprintf(buf, n, "CPU %d %%", cpu);
}
