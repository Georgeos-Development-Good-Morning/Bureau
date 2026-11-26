// Board power: battery level and charging, for boards that have a battery.
#pragma once

#include <stdbool.h>

// Fills *pct (0-100) and *charging and returns true when the board has a battery it can
// read; returns false (and leaves both alone) when there is none. The Waveshare
// ESP32-S3-Touch-LCD-4.3B and -7 have no battery sense: it always returns false there.
// Cheap enough to call once a second from the UI task.
bool board_power_get(int *pct, bool *charging);
