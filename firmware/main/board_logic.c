// Pure helpers behind the board drivers. See board_logic.h.
#include "board_logic.h"

int rtc_from_bcd(uint8_t b)
{
    int hi = b >> 4, lo = b & 0x0f;
    if (hi > 9 || lo > 9) return -1;
    return hi * 10 + lo;
}

uint8_t rtc_to_bcd(int v)
{
    if (v < 0) v = 0;
    if (v > 99) v = 99;
    return (uint8_t)(((v / 10) << 4) | (v % 10));
}

static bool leap(int y) { return (y % 4 == 0 && y % 100 != 0) || y % 400 == 0; }

static int days_in_month(int y, int m)
{
    static const uint8_t d[12] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    return m == 2 && leap(y) ? 29 : d[m - 1];
}

// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's days_from_civil).
static int64_t days_from_civil(int y, int m, int d)
{
    y -= m <= 2;
    int64_t era = (y >= 0 ? y : y - 399) / 400;
    int64_t yoe = y - era * 400;
    int64_t doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

static void civil_from_days(int64_t z, int *y, int *m, int *d)
{
    z += 719468;
    int64_t era = (z >= 0 ? z : z - 146096) / 146097;
    int64_t doe = z - era * 146097;
    int64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    int64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    int64_t mp = (5 * doy + 2) / 153;
    *d = (int)(doy - (153 * mp + 2) / 5 + 1);
    *m = (int)(mp < 10 ? mp + 3 : mp - 9);
    *y = (int)(yoe + era * 400 + (*m <= 2));
}

bool pcf85063_decode(uint8_t ctrl1, const uint8_t r[7], time_t *utc)
{
    if (ctrl1 & PCF85063_CTRL1_STOP) return false;
    if (r[0] & PCF85063_SECONDS_OS) return false;
    int sec = rtc_from_bcd(r[0] & 0x7f);
    int min = rtc_from_bcd(r[1] & 0x7f);
    int hour;
    if (ctrl1 & PCF85063_CTRL1_12H) {
        int h12 = rtc_from_bcd(r[2] & 0x1f);
        if (h12 < 1 || h12 > 12) return false;
        hour = h12 % 12 + ((r[2] & 0x20) ? 12 : 0);
    } else {
        hour = rtc_from_bcd(r[2] & 0x3f);
    }
    int day = rtc_from_bcd(r[3] & 0x3f);
    int mon = rtc_from_bcd(r[5] & 0x1f);
    int yy = rtc_from_bcd(r[6]);
    if (sec < 0 || sec > 59 || min < 0 || min > 59 || hour < 0 || hour > 23) return false;
    if (mon < 1 || mon > 12 || yy < 0) return false;
    int year = 2000 + yy;
    if (year < RTC_YEAR_MIN || year > RTC_YEAR_MAX) return false;
    if (day < 1 || day > days_in_month(year, mon)) return false;
    int64_t t = days_from_civil(year, mon, day) * 86400 + hour * 3600 + min * 60 + sec;
    *utc = (time_t)t;
    return true;
}

bool pcf85063_encode(time_t utc, uint8_t r[7])
{
    int64_t t = (int64_t)utc;
    int64_t days = t >= 0 ? t / 86400 : (t - 86399) / 86400;
    int64_t secs = t - days * 86400;
    int y, m, d;
    civil_from_days(days, &y, &m, &d);
    if (y < RTC_YEAR_MIN || y > RTC_YEAR_MAX) return false;
    int wday = (int)((days % 7 + 11) % 7);  // 1970-01-01 was a Thursday (4); 0 = Sunday
    r[0] = rtc_to_bcd((int)(secs % 60));     // OS flag clear
    r[1] = rtc_to_bcd((int)(secs / 60 % 60));
    r[2] = rtc_to_bcd((int)(secs / 3600));    // 24-hour mode
    r[3] = rtc_to_bcd(d);
    r[4] = (uint8_t)wday;
    r[5] = rtc_to_bcd(m);
    r[6] = rtc_to_bcd(y - 2000);
    return true;
}

int board_batt_mv_from_raw(int raw)
{
    if (raw < 0) raw = 0;
    if (raw > 1023) raw = 1023;
    // V = raw / 1023 * 3.3 V * 3 (20k over 10k), as in Waveshare's bsp_get_custom_io_adc().
    return (raw * 9900 + 511) / 1023;
}

int board_batt_pct(int mv)
{
    // Resting voltage of a typical Li-ion cell. Under the panel's ~0.5 A load the cell reads
    // lower, so this is a rough guide, not a fuel gauge.
    static const int16_t curve[][2] = {
        {4180, 100}, {4100, 92}, {4000, 82}, {3920, 70}, {3870, 60}, {3820, 50},
        {3790, 40}, {3760, 30}, {3730, 20}, {3680, 10}, {3550, 5}, {3300, 0},
    };
    const int n = (int)(sizeof(curve) / sizeof(curve[0]));
    if (mv >= curve[0][0]) return 100;
    if (mv <= curve[n - 1][0]) return 0;
    for (int i = 1; i < n; i++) {
        if (mv >= curve[i][0]) {
            int v0 = curve[i][0], v1 = curve[i - 1][0], p0 = curve[i][1], p1 = curve[i - 1][1];
            return p0 + ((mv - v0) * (p1 - p0) + (v1 - v0) / 2) / (v1 - v0);
        }
    }
    return 0;
}

uint8_t board_bl_duty(int pct)
{
    if (pct <= 0) return 255;  // off: the caller also drops the enable line
    if (pct < BL_MIN_PCT) pct = BL_MIN_PCT;
    if (pct > 100) pct = 100;
    return (uint8_t)(((100 - pct) * BL_DUTY_DIMMEST + (100 - BL_MIN_PCT) / 2) / (100 - BL_MIN_PCT));
}
