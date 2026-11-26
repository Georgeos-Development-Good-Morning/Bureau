// Host tests for main/board_logic.c: PCF85063A registers <-> UTC, RTC validity, the 4.3C
// battery reading and backlight PWM mapping.
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "board_logic.h"

static int fails;
#define CHECK(c) do { if (!(c)) { fails++; fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #c); } } while (0)

static time_t utc_of(int y, int mo, int d, int h, int mi, int s)
{
    struct tm tm = {.tm_year = y - 1900, .tm_mon = mo - 1, .tm_mday = d, .tm_hour = h, .tm_min = mi, .tm_sec = s};
    return timegm(&tm);
}

static void test_bcd(void)
{
    for (int v = 0; v <= 99; v++) CHECK(rtc_from_bcd(rtc_to_bcd(v)) == v);
    CHECK(rtc_to_bcd(59) == 0x59);
    CHECK(rtc_from_bcd(0x0a) == -1);
    CHECK(rtc_from_bcd(0xa0) == -1);
    CHECK(rtc_from_bcd(0xff) == -1);
}

static void test_roundtrip(void)
{
    // Every day of the window at a varying time of day, checked against the C library.
    time_t from = utc_of(RTC_YEAR_MIN, 1, 1, 0, 0, 0), to = utc_of(RTC_YEAR_MAX, 12, 31, 23, 59, 59);
    int n = 0;
    for (time_t t = from; t <= to; t += 86400 + 3607) {
        uint8_t r[7];
        time_t back = 0;
        CHECK(pcf85063_encode(t, r));
        CHECK(pcf85063_decode(0, r, &back));
        CHECK(back == t);
        struct tm tm;
        gmtime_r(&t, &tm);
        CHECK(rtc_from_bcd(r[0]) == tm.tm_sec);
        CHECK(rtc_from_bcd(r[1]) == tm.tm_min);
        CHECK(rtc_from_bcd(r[2]) == tm.tm_hour);
        CHECK(rtc_from_bcd(r[3]) == tm.tm_mday);
        CHECK(r[4] == tm.tm_wday);
        CHECK(rtc_from_bcd(r[5]) == tm.tm_mon + 1);
        CHECK(rtc_from_bcd(r[6]) == tm.tm_year + 1900 - 2000);
        CHECK((r[0] & PCF85063_SECONDS_OS) == 0);
        n++;
    }
    CHECK(n > 365 * (RTC_YEAR_MAX - RTC_YEAR_MIN) * 86400 / (86400 + 3607));
    // Edges.
    time_t edges[] = {from, to, utc_of(2024, 2, 29, 12, 0, 0), utc_of(2028, 2, 29, 23, 59, 59),
                      utc_of(2026, 11, 26, 3, 4, 5), utc_of(2038, 1, 19, 3, 14, 8)};
    for (size_t i = 0; i < sizeof(edges) / sizeof(edges[0]); i++) {
        uint8_t r[7];
        time_t back = 0;
        CHECK(pcf85063_encode(edges[i], r));
        CHECK(pcf85063_decode(0, r, &back) && back == edges[i]);
    }
    uint8_t r[7];
    CHECK(!pcf85063_encode(from - 1, r));
    CHECK(!pcf85063_encode(to + 1, r));
    CHECK(!pcf85063_encode(0, r));
}

static void regs(uint8_t r[7], int y, int mo, int d, int h, int mi, int s)
{
    r[0] = rtc_to_bcd(s);
    r[1] = rtc_to_bcd(mi);
    r[2] = rtc_to_bcd(h);
    r[3] = rtc_to_bcd(d);
    r[4] = 0;
    r[5] = rtc_to_bcd(mo);
    r[6] = rtc_to_bcd(y - 2000);
}

static void test_invalid(void)
{
    uint8_t r[7];
    time_t t = 12345, keep = 12345;
    regs(r, 2026, 11, 26, 10, 30, 0);
    CHECK(pcf85063_decode(0, r, &t) && t == utc_of(2026, 11, 26, 10, 30, 0));
    // CAP_SEL and other unrelated control bits do not matter.
    CHECK(pcf85063_decode(0x01, r, &t));

    t = keep;
    r[0] |= PCF85063_SECONDS_OS;  // lost power with no coin cell
    CHECK(!pcf85063_decode(0, r, &t) && t == keep);
    r[0] &= ~PCF85063_SECONDS_OS;
    CHECK(!pcf85063_decode(PCF85063_CTRL1_STOP, r, &t));

    regs(r, 2026, 13, 1, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 0, 1, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 4, 31, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2025, 2, 29, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2028, 2, 29, 0, 0, 0);
    CHECK(pcf85063_decode(0, r, &t));
    regs(r, 2026, 1, 0, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 1, 1, 24, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 1, 1, 0, 60, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 1, 1, 0, 0, 0);
    r[0] = 0x5a;  // not BCD
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, 2026, 1, 1, 0, 0, 0);
    r[6] = 0x9a;
    CHECK(!pcf85063_decode(0, r, &t));

    // Year window: the chip's power-on value (2000-01-01) and other year bases are rejected.
    regs(r, 2000, 1, 1, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, RTC_YEAR_MIN - 1, 12, 31, 23, 59, 59);
    CHECK(!pcf85063_decode(0, r, &t));
    regs(r, RTC_YEAR_MAX + 1, 1, 1, 0, 0, 0);
    CHECK(!pcf85063_decode(0, r, &t));
    // Waveshare's demo code counts years from 1970: 2026 is stored as 56.
    regs(r, 2026, 1, 1, 0, 0, 0);
    r[6] = rtc_to_bcd(2026 - 1970);
    CHECK(!pcf85063_decode(0, r, &t));

    // Every byte value in every register: never crashes, never accepts garbage silently.
    for (int i = 0; i < 7; i++) {
        for (int v = 0; v < 256; v++) {
            regs(r, 2030, 6, 15, 12, 30, 30);
            r[i] = (uint8_t)v;
            time_t got;
            if (pcf85063_decode(0, r, &got)) {
                struct tm tm;
                gmtime_r(&got, &tm);
                CHECK(tm.tm_year + 1900 >= RTC_YEAR_MIN && tm.tm_year + 1900 <= RTC_YEAR_MAX);
            }
        }
    }
}

static void test_12h(void)
{
    uint8_t r[7];
    time_t t;
    regs(r, 2026, 3, 1, 0, 0, 0);
    r[2] = 0x12;  // 12 AM
    CHECK(pcf85063_decode(PCF85063_CTRL1_12H, r, &t) && t == utc_of(2026, 3, 1, 0, 0, 0));
    r[2] = 0x20 | 0x12;  // 12 PM
    CHECK(pcf85063_decode(PCF85063_CTRL1_12H, r, &t) && t == utc_of(2026, 3, 1, 12, 0, 0));
    r[2] = 0x20 | 0x01;  // 1 PM
    CHECK(pcf85063_decode(PCF85063_CTRL1_12H, r, &t) && t == utc_of(2026, 3, 1, 13, 0, 0));
    r[2] = 0x11;  // 11 AM
    CHECK(pcf85063_decode(PCF85063_CTRL1_12H, r, &t) && t == utc_of(2026, 3, 1, 11, 0, 0));
    r[2] = 0x00;  // 0 is not a 12-hour value
    CHECK(!pcf85063_decode(PCF85063_CTRL1_12H, r, &t));
    r[2] = 0x13;
    CHECK(!pcf85063_decode(PCF85063_CTRL1_12H, r, &t));
}

static void test_battery(void)
{
    CHECK(board_batt_mv_from_raw(0) == 0);
    CHECK(board_batt_mv_from_raw(1023) == 9900);
    CHECK(board_batt_mv_from_raw(-5) == 0);
    CHECK(board_batt_mv_from_raw(5000) == 9900);
    CHECK(abs(board_batt_mv_from_raw(434) - 4200) < 10);  // full cell
    CHECK(board_batt_pct(4300) == 100);
    CHECK(board_batt_pct(4180) == 100);
    CHECK(board_batt_pct(3820) == 50);
    CHECK(board_batt_pct(3300) == 0);
    CHECK(board_batt_pct(0) == 0);
    int prev = -1;
    for (int mv = 3000; mv <= 4400; mv++) {
        int p = board_batt_pct(mv);
        CHECK(p >= 0 && p <= 100);
        CHECK(p >= prev);
        prev = p;
    }
}

static void test_backlight(void)
{
    CHECK(board_bl_duty(100) == 0);
    CHECK(board_bl_duty(150) == 0);
    CHECK(board_bl_duty(BL_MIN_PCT) == BL_DUTY_DIMMEST);
    CHECK(board_bl_duty(1) == BL_DUTY_DIMMEST);
    CHECK(board_bl_duty(0) == 255);
    CHECK(board_bl_duty(-3) == 255);
    int prev = 256;
    for (int p = 1; p <= 100; p++) {
        int d = board_bl_duty(p);
        CHECK(d <= BL_DUTY_DIMMEST);
        CHECK(d <= prev);
        prev = d;
    }
    CHECK(board_bl_duty(50) > 100 && board_bl_duty(50) < 150);
}

int main(void)
{
    test_bcd();
    test_roundtrip();
    test_invalid();
    test_12h();
    test_battery();
    test_backlight();
    if (fails) {
        fprintf(stderr, "test_board: %d failure(s)\n", fails);
        return 1;
    }
    printf("test_board: ok\n");
    return 0;
}
