// How the computer reads (main/ui_computer_view.c): meters, rounding, tones, mood, "Last seen".
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_computer_view.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

static uint32_t s_now = 5000;

ui_model_t g_ui;  // ui_text.c reads the model it knows; the test fills that one
static void reset(uint32_t caps)
{
    memset(&g_ui, 0, sizeof(g_ui));
    memset(g_ui.hist, 255, sizeof(g_ui.hist));
    g_ui.caps = caps;
    g_ui.have_stats = g_ui.stats_ever = true;
    g_ui.stats_tick = s_now;
    g_ui.stats = (ui_stats_t){.cpu_load = 10, .cpu_temp = 50, .ram_pct = 40, .ram_used_mb = 8192, .ram_total_mb = 32768,
                           .gpu_load = 5, .gpu_temp = 45, .vram_used_mb = 1024, .vram_total_mb = 8192,
                           .net_down_kbps = -1, .net_up_kbps = -1, .disk_used_gb = 500, .disk_total_gb = 1863};
}

static void test_rounding_and_tone(void)
{
    CHECK(ui_cv_round(-1) == -1 && ui_cv_round(0) == 0 && ui_cv_round(49.5f) == 50 && ui_cv_round(99.6f) == 100);
    CHECK(ui_cv_round(250) == 100 && ui_cv_round(-0.2f) == -1);
    // The tone follows the rounded figure: 79.6 shows "80", so it is amber; 79.4 shows "79".
    reset(CAP_STATS_CPU);
    g_ui.stats.cpu_load = 79.6f;
    ui_cv_t v;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.m[0].pct == 80 && v.m[0].tone == UI_CV_TONE_WARN);
    g_ui.stats.cpu_load = 79.4f;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.m[0].pct == 79 && v.m[0].tone == UI_CV_TONE_CALM);
    g_ui.stats.cpu_load = 91.5f;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.m[0].pct == 92 && v.m[0].tone == UI_CV_TONE_HOT);
    // The disk has its own limits, 85 and 95, wherever it is.
    CHECK(ui_cv_tone(UI_CV_DISK, 84) == UI_CV_TONE_CALM && ui_cv_tone(UI_CV_DISK, 85) == UI_CV_TONE_WARN);
    CHECK(ui_cv_tone(UI_CV_DISK, 94) == UI_CV_TONE_WARN && ui_cv_tone(UI_CV_DISK, 95) == UI_CV_TONE_HOT);
    CHECK(ui_cv_tone(UI_CV_RAM, 84) == UI_CV_TONE_WARN && ui_cv_tone(UI_CV_GPU, 92) == UI_CV_TONE_HOT);
    CHECK(ui_cv_tone(UI_CV_CPU, -1) == UI_CV_TONE_CALM);  // unknown is no alarm
    reset(CAP_STATS_CPU | CAP_STATS_DISK);           // no GPU: the disk is the third meter
    g_ui.stats.disk_used_gb = 1600;                      // 85.9 % of 1863
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.n == 2 && v.m[1].kind == UI_CV_DISK && v.m[1].pct == 86 && v.m[1].tone == UI_CV_TONE_WARN);
    CHECK(!v.disk_apart && v.disk.pct == 86);
}

static void test_which_meters(void)
{
    ui_cv_t v;
    reset(CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK);
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.n == 3 && v.m[0].kind == UI_CV_CPU && v.m[1].kind == UI_CV_RAM && v.m[2].kind == UI_CV_GPU);
    CHECK(v.disk_apart && v.disk.kind == UI_CV_DISK && v.disk.pct == 27);
    reset(CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_DISK);
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.n == 3 && v.m[2].kind == UI_CV_DISK && !v.disk_apart);
    reset(CAP_STATS_CPU | CAP_STATS_RAM);
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.n == 2 && !v.disk_apart && v.disk.kind == UI_CV_NONE && v.disk_used[0] == 0);
    reset(0);
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.n == 0);
    // Texts and temperatures.
    reset(CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK);
    g_ui.hist[0][58] = 20;
    g_ui.hist[0][59] = 40;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(strcmp(v.m[0].sub, "avg 30 %") == 0);
    CHECK(strcmp(v.m[1].sub, "8.0 / 32 GB") == 0);
    CHECK(strcmp(v.m[2].sub, "1.0 / 8 GB") == 0);
    CHECK(strcmp(v.disk_used, "500 / 1,863 GB") == 0 && strcmp(v.disk_free, "1363 GB free") == 0);
    g_ui.stats.ram_used_mb = -1;
    g_ui.stats.disk_used_gb = -1;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(strcmp(v.m[1].sub, "\xE2\x80\x94 / 32 GB") == 0 && v.m[1].pct == 40);
    CHECK(v.disk.pct == -1 && strcmp(v.disk_used, "\xE2\x80\x94 / 1,863 GB") == 0 && v.disk_free[0] == 0);
    g_ui.stats.cpu_load = -1;  // unknown stays unknown, never 0
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.m[0].pct == -1 && v.m[0].tone == UI_CV_TONE_CALM);
}

static void test_mood_and_last_seen(void)
{
    ui_cv_t v;
    reset(CAP_STATS_CPU | CAP_STATS_RAM | CAP_STATS_GPU | CAP_STATS_DISK);
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.state == UI_CV_LIVE && v.mood == UI_CV_MOOD_CALM && strcmp(v.pill, "Calm") == 0);
    g_ui.stats.gpu_load = 80;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.mood == UI_CV_MOOD_BUSY && strcmp(v.pill, "Busy") == 0);
    g_ui.stats.gpu_load = 10;
    g_ui.stats.ram_pct = 85;  // RAM counts only once it is hot
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.mood == UI_CV_MOOD_CALM);
    g_ui.stats.ram_pct = 93;
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.mood == UI_CV_MOOD_HIGH && strcmp(v.mood_name, "High load") == 0);
    g_ui.stats.ram_pct = 40;
    g_ui.stats.cpu_temp = 91;  // a part at 90 degrees
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.mood == UI_CV_MOOD_HIGH);
    g_ui.stats.cpu_temp = 50;
    g_ui.stats.disk_used_gb = 1860;  // a full disk is not a busy computer
    ui_computer_view(&g_ui, s_now, false, &v);
    CHECK(v.mood == UI_CV_MOOD_CALM && v.disk.tone == UI_CV_TONE_HOT);

    // The computer went away: the last numbers stay for the pages that keep them, with its age.
    g_ui.have_stats = false;
    ui_computer_view(&g_ui, s_now + 30000, true, &v);
    CHECK(v.state == UI_CV_STALE && strcmp(v.pill, "Last seen just now") == 0 && v.m[0].pct == 10);
    ui_computer_view(&g_ui, s_now + 4 * 60000 + 1, true, &v);
    CHECK(strcmp(v.pill, "Last seen 4 min ago") == 0);
    ui_computer_view(&g_ui, s_now + 3 * 3600 * 1000u, true, &v);
    CHECK(strcmp(v.pill, "Last seen 3 h ago") == 0);
    ui_computer_view(&g_ui, s_now + 60000, false, &v);  // Home's tile keeps none
    CHECK(v.state == UI_CV_STALE && v.m[0].pct == -1 && v.disk.pct == -1);
    // Never had any.
    g_ui.stats_ever = false;
    ui_computer_view(&g_ui, s_now, true, &v);
    CHECK(v.state == UI_CV_WAITING && strcmp(v.pill, "Waiting for the computer") == 0 && v.m[0].pct == -1);
}

// "All apps": the CPU rounded as the meter rounds it; nothing while it is unknown.
static void test_line(void)
{
    char b[32];
    reset(0);
    g_ui.stats.cpu_load = 23.4f;
    ui_cv_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "CPU 23 %") == 0);
    g_ui.stats.cpu_load = 99.6f;
    ui_cv_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "CPU 100 %") == 0);
    g_ui.stats.cpu_load = -1;
    ui_cv_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "") == 0);
    g_ui.stats.cpu_load = 50;
    g_ui.have_stats = false;
    ui_cv_line(&g_ui, b, sizeof(b));
    CHECK(strcmp(b, "") == 0);
}

int main(void)
{
    test_rounding_and_tone();
    test_which_meters();
    test_mood_and_last_seen();
    test_line();
    printf("test_computer_view: %d checks passed\n", checks);
    return 0;
}
