// Based on Desk Hub's display.h (MIT). See THIRD_PARTY_NOTICES.md.
#pragma once

#include "esp_err.h"

// Starts LVGL, the display driver, touch input and the LVGL task.
esp_err_t display_start(void);

// Every LVGL call from outside the LVGL task must hold this lock.
void display_lock(void);
void display_unlock(void);
