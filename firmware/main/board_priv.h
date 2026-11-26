// Between the shared board code (board.c: I2C bus, GT911 touch, RGB panel, RTC, SD probe)
// and the per-board files (board_43b.c, board_43c.c: I/O expander, backlight, caps, power).
// Exactly one board_43*.c is built, chosen by CONFIG_BUREAU_BOARD_* (Kconfig.projbuild);
// board_43b.c (CH422G) serves both the 4.3B and the 7 inch.
#pragma once

#include <stdbool.h>
#include <stdint.h>
#include "driver/i2c_master.h"
#include "esp_err.h"

// board.c
i2c_master_bus_handle_t board_i2c_bus(void);
esp_err_t board_i2c_add(uint8_t addr, i2c_master_dev_handle_t *out);

// board_43b.c / board_43c.c. All are called with the I2C bus up; the expander calls are
// serialised inside the board file, so any task may use them.
esp_err_t board_exp_init(void);              // expander found and set up; outputs all low
esp_err_t board_exp_touch_reset(bool hold);  // true: GT911 held in reset; false: released
esp_err_t board_exp_sd_select(void);         // SD card D3/CS line high (SD bus mode)
