// Board power for the Waveshare ESP32-S3-Touch-LCD-4.3B: USB powered, no battery, no fuel
// gauge, so there is never anything to report. A board with a LiPo connector would read its
// gauge (or a divider on an ADC pin) here; the UI shows a battery only when this says so.
#include "board_power.h"

bool board_power_get(int *pct, bool *charging)
{
    (void)pct;
    (void)charging;
    return false;
}
