// Pure helpers behind the board drivers: no ESP-IDF, no I/O, so firmware/tests can check them
// on the host. PCF85063A time registers <-> UTC, the 4.3C battery reading, and the 4.3C
// backlight PWM mapping. Sources for every constant are in docs/BOARD_4.3C.md.
#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <time.h>

// ---- PCF85063A real-time clock (both the 4.3B and the 4.3C) --------------------------------
#define PCF85063_ADDR        0x51  // 7-bit I2C address
#define PCF85063_REG_CTRL1   0x00
#define PCF85063_REG_SECONDS 0x04  // seconds..years, 7 registers
#define PCF85063_CTRL1_STOP  0x20  // 1 = clock stopped
#define PCF85063_CTRL1_12H   0x02  // 1 = 12-hour mode
#define PCF85063_SECONDS_OS  0x80  // oscillator stopped since last set: time is not valid

// The RTC keeps UTC with years 2000-2099 (register 0-99). A reading outside this window is
// treated as invalid. The upper bound also rejects a chip set by Waveshare's demo code, which
// counts years from 1970 (register 56 = 2026 there, 2056 here).
#define RTC_YEAR_MIN 2024
#define RTC_YEAR_MAX 2049

// BCD byte -> 0..99, or -1 when a nibble is not a decimal digit.
int rtc_from_bcd(uint8_t b);
uint8_t rtc_to_bcd(int v);  // 0..99

// regs = the 7 registers from PCF85063_REG_SECONDS. False when the oscillator-stop flag is
// set, the clock is stopped, a field is out of range or the year is outside the window.
bool pcf85063_decode(uint8_t ctrl1, const uint8_t regs[7], time_t *utc);
// Fills the 7 registers (24-hour mode, OS flag clear). False if utc is outside the window.
bool pcf85063_encode(time_t utc, uint8_t regs[7]);

// ---- 4.3C battery: VBAT -> 20k/10k divider -> CH32V003 10-bit ADC (3.3 V reference) --------
int board_batt_mv_from_raw(int raw);  // raw ADC count -> battery millivolts
int board_batt_pct(int mv);           // single Li-ion cell, approximate, 0..100

// ---- 4.3C backlight: CH32V003 PWM register into the LED driver's feedback pin --------------
// Higher duty = dimmer (the PWM raises the AP3032's FB voltage). 0 = full brightness.
#define BL_DUTY_DIMMEST 247  // Waveshare caps the duty here so the panel never goes fully dark
#define BL_MIN_PCT      5    // levels 1..4 % are raised to this
uint8_t board_bl_duty(int pct);  // pct 1..100 -> PWM register value (pct <= 0: see .c)
