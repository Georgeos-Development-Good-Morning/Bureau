#pragma once

#include <stdbool.h>
#include <stddef.h>

#include "ui.h"

// Starts a background task that fetches the weather and the forecast from Open-Meteo
// (https://open-meteo.com, no API key) for Home, Standby and the Weather page. The
// board does this itself, so the weather is there even when no computer is connected.
void weather_start(void);

// Reads an Open-Meteo forecast answer (`len` bytes, need not end in 0) into `out`,
// all of it: whatever the answer leaves out is marked unknown. Numbers are clamped,
// and true only when it holds at least the current temperature. Pure: host-tested.
bool weather_parse(const char *body, size_t len, ui_weather_t *out);
