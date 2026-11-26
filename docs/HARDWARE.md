# Hardware options

Notes on which board to run Bureau on, at the desk or on a battery.

> Board specs and prices here are from memory and have not been checked against
> current listings. Confirm them on the product page before ordering.

## Today

The firmware targets the **Waveshare ESP32-S3-Touch-LCD-4.3B**: 800×480 touch
panel, 16 MB flash, 8 MB PSRAM, 2.4 GHz Wi-Fi. It also builds for the
**ESP32-S3-Touch-LCD-4.3C** (same panel and chip, plus dimmable backlight, speaker
output, microphones and battery sense), chosen at build time; see
[BOARD_4.3C.md](BOARD_4.3C.md) for its pins, sources, build command and bring-up
checklist. Both boards have a PCF85063A clock with a coin-cell holder, which the
firmware now uses to keep the time across power cuts.

The **ESP32-S3-Touch-LCD-7** (800×480) is a third build target: the 4.3B's wiring and
CH422G expander on a 7 inch panel, but with 8 MB flash (its own partition table) and no
clock chip, so the time waits for Wi-Fi. See [BOARD_7.md](BOARD_7.md).

It handles the current dashboard fine, since the screen is mostly static and
updates once a second. Its limits:

- **Internal RAM is tight.** `firmware/sdkconfig.defaults` records two speed-ups
  that were dropped because they used too much of it. Board-side HTTPS fetches
  (weather, STM, GitHub) will add pressure.
- **Animations will be mediocre.** The panel refreshes at about 39 Hz from a
  single frame buffer, so page swipes and scrolling can be choppy or tear.
- **No hardware image decoding.** Album art would be decoded in software.

### Backlight and battery on the 4.3B

- **The backlight is on/off only.** It hangs off bit EXIO2 of the CH422G I/O expander
  (`EXIO_BL` in `firmware/main/board_43b.c`), a plain digital output. The LED driver's
  dimming input goes to an unpopulated test pad (4.3B schematic), so the firmware can
  light the panel or turn it off, nothing in between. Dimming is not possible on this
  board without a hardware change; the "Screen" settings switch it off instead. The 4.3C
  wires that input to its expander's PWM output and does dim.
- **No battery level.** The 4.3B schematic does have a Li-ion header and charger, but
  nothing reports the cell voltage to the ESP32, so `board_power_get()` reports "not
  present" and the UI shows no battery. The 4.3C reads its cell through a divider on the
  expander's ADC (charging state still unknown). Try the UI in the simulator with
  `BUREAU_BATTERY=57,charging`.

## At the desk

| Option | What you gain | Cost |
|---|---|---|
| Stay on the 4.3B | Nothing new, but every roadmap item is feasible | None |
| Larger ESP32-S3 panel (5" or 7", up to 1024×600) | Bigger screen | Same chip pushing more pixels, so it gets slower |
| ESP32-P4 board (e.g. Waveshare P4 7" 1024×600, M5Stack Tab5 5" 1280×720) | Much faster CPU, 32 MB PSRAM, hardware JPEG and 2D acceleration, sharper screen | Rewrite of `board.c` and `display.c`, different Wi-Fi setup, UI re-layout |
| Raspberry Pi Zero 2 W with a screen | Full Linux, easy networking | Different architecture, slower boot, SD card, more power |

**Recommendation:** stay on the 4.3B until album art and multi-page navigation
are being built. If upgrading, go to an ESP32-P4 board; a larger S3 panel is a
step back in responsiveness.

## Portable (battery)

| Option | Rough cost | Code changes | Catch |
|---|---|---|---|
| Current 4.3B plus a USB power bank | $0–15 | None | Bare board with a cable |
| 800×480 ESP32-S3 board with a LiPo connector, plus a flat LiPo cell | $30–45 | Small: same chip and resolution, UI unchanged | No case; battery life likely a couple of hours |
| M5Stack Tab5 (ESP32-P4, 5" 1280×720, removable NP-F550 battery, case) | $55–60+ | Full driver port and UI re-layout | Most expensive |
| Small boards (Cheap Yellow Display, LilyGO T-Display) | $10–25 | UI redesign for a 2–3" screen | Too small for this dashboard |
| E-paper board | varies | UI redesign | Can't show a live clock, stats or media controls |

**Recommendation:**

1. Start with the power bank to find out whether the board gets used away from the desk.
2. Cheapest real build: an 800×480 ESP32-S3 board with a LiPo connector. First
   candidate was the Waveshare ESP32-S3-Touch-LCD-4.3 (the non-B version); the
   firmware now supports the **ESP32-S3-Touch-LCD-4.3C**, which has a battery
   header with voltage sense (see [BOARD_4.3C.md](BOARD_4.3C.md)).
3. Best result: the M5Stack Tab5, which is both the ESP32-P4 upgrade and a
   finished portable device.

## Software needed for portable use, on any board

- On-screen Wi-Fi setup with several saved networks (today the network is set at build time in `menuconfig`).
- Power management: dim and sleep when idle, wake on touch.
- Battery level indicator (done in the UI: Home shows it when `board_power_get()` reports a battery).
- Dimming: needs a board whose backlight is PWM-driven (the 4.3C's is; the 4.3B's is on/off only, see above).
- Board-fetched screens (weather, STM, GitHub, countdowns) for when no companion is connected.

These are tracked under "Portable mode" in the [README roadmap](../README.md#roadmap).
