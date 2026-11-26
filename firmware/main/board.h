// Copied from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
// Waveshare ESP32-S3-Touch-LCD-4.3B / 4.3C / 7: 800x480 RGB panel, GT911 touch, and an I/O
// expander for touch reset and backlight (CH422G on the 4.3B and 7, CH32V003 on the 4.3C).
// Optional hardware (backlight level, RTC, audio, SD) is in board_caps.h.
#pragma once

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"
#include "esp_lcd_types.h"

#define BOARD_WIDTH  800
#define BOARD_HEIGHT 480

esp_err_t board_init(void);
esp_lcd_panel_handle_t board_panel(void);
void board_backlight(bool on);
// Returns true while a finger is down; x/y get the first touch point.
bool board_touch_read(uint16_t *x, uint16_t *y);
