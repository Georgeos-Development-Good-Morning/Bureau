#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "ui_types.h"

// Starts a background task that fetches the weather and the forecast from Open-Meteo
// (https://open-meteo.com, no API key) for Home, Standby and the Weather page. The
// board does this itself, so the weather is there even when no computer is connected.
void weather_start(void);

// Reads an Open-Meteo forecast answer (`len` bytes, need not end in 0) into `out`,
// all of it: whatever the answer leaves out is marked unknown. Numbers are clamped,
// and true only when it holds at least the current temperature. Pure: host-tested.
// How long the last good forecast is believed, whatever stops the next one: a failing fetch, no
// Wi-Fi, no internet. Past it Home, Standby and the Weather page hide the weather rather than
// show an old one as current.
#define WEATHER_MAX_AGE_S (2 * 60 * 60)
// True when a forecast that arrived at `last_ok_s` is too old at `now_s` (seconds from any
// clock that doesn't run backwards; a wrapping uint32_t is fine). Pure: host-tested.
bool weather_too_old(uint32_t now_s, uint32_t last_ok_s);

bool weather_parse(const char *body, size_t len, ui_weather_t *out);
