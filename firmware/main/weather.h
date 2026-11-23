#pragma once

// Starts a background task that fetches the current weather from Open-Meteo
// (https://open-meteo.com, no API key) and shows it on the Home tab. The board
// does this itself, so the weather is there even when no computer is connected.
void weather_start(void);
