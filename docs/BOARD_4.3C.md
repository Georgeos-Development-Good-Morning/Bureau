# Waveshare ESP32-S3-Touch-LCD-4.3C

Bureau's second board. It has the same panel, touch controller, clock chip and microSD wiring
as the 4.3B, plus dimmable backlight, audio (ES8311 speaker codec, ES7210 microphone ADC)
and battery voltage sense. Its I/O expander is a different chip with a different protocol,
so **a 4.3B image does not drive a 4.3C's touch or backlight, and the other way round**.

Status: written from Waveshare's schematic and code before the board arrived. Nothing here
has run on a 4.3C yet. Work through the [bring-up checklist](#first-flash-bring-up-checklist)
on the first flash.

## Sources

All pin facts below come from these files, cloned 2026-11-26 (read only, nothing executed):

| Tag | What | Where |
|---|---|---|
| **SCH-C** | 4.3C schematic V1.1 (Altium PDF, 3 pages; page 1 has every circuit and the GPIO table) | `github.com/waveshareteam/ESP32-S3-Touch-LCD-4.3C` @ `d3ad460`, `hardware/schematics/ESP32-S3-Touch-LCD-4.3C-Schematics.pdf` |
| **REF-C** | Waveshare's hardware reference, derived from SCH-C | same repo, `HARDWARE_REFERENCE.md`, `docs/components.md` |
| **EX-C** | Waveshare's ESP-IDF examples for the 4.3C | same repo, `examples/esp-idf/03_lcd/components/io_extension/`, `05_sd/main/main.c`, `11_speaker_microphone/components/speaker_microphone/` |
| **BSP-C** | Waveshare's published board support package `waveshare/esp32_s3_touch_lcd_4_3c` 3.0.1 | `github.com/waveshareteam/Waveshare-ESP32-components` @ `23a6012`, `bsp/esp32_s3_touch_lcd_4_3c/` |
| **EXP** | CH32V003 expander driver `waveshare/custom_io_expander_ch32v003` | same repo, `sensor/custom_io_expander_ch32v003/custom_io_expander_ch32v003.c` |
| **SCH-B** | 4.3B schematic | `github.com/waveshareteam/ESP32-S3-Touch-LCD-4.3B` @ `9e1e8e3`, `hardware/schematics/ESP32-S3-Touch-LCD-4.3B-Sch.pdf` |
| **EX-B** | Waveshare's ESP-IDF examples for the 4.3B | same repo, `examples/ESP-IDF/03_SD_Test`, `04_RTC_Test` |
| **CODEC** | `espressif/esp_codec_dev` 1.6.2 (ES8311/ES7210 drivers, default addresses) | `github.com/espressif/esp-adf` @ `20c1047`, `components/esp_codec_dev/` |

`www.waveshare.com` and `docs.waveshare.com` were not reachable from the build machine; the
product page facts in this file are the ones the user copied from it.

## Pin table

"Same" = identical on the 4.3B (SCH-B) and already in `firmware/main/board.c`.

### ESP32-S3 GPIOs

| Signal | GPIO | 4.3B | Source |
|---|---|---|---|
| LCD VSYNC / HSYNC / DE / PCLK | 3 / 46 / 5 / 7 | same | SCH-C table, BSP-C `BSP_LCD_*` |
| LCD B3..B7 | 14, 38, 18, 17, 10 | same | SCH-C table, BSP-C |
| LCD G2..G7 | 39, 0, 45, 48, 47, 21 | same | SCH-C table, BSP-C |
| LCD R3..R7 | 1, 2, 42, 41, 40 | same | SCH-C table, BSP-C |
| LCD timing | 16 MHz PCLK, h 4/8/8, v 4/8/8, PCLK falling | same | BSP-C `BSP_LCD_800_480_PANEL_35HZ_RGB_TIMING` |
| I2C SDA / SCL (touch, expander, RTC, codecs) | 8 / 9 | same | SCH-C table ("SDA/SCL", "Audio_SDA/SCL", "RTC_SDA/SCL") |
| Touch INT (GT911) | 4 | same | SCH-C table "CTP_IRQ", REF-C |
| I2S MCLK | 6 | (4.3B: RTC_INT) | SCH-C table, BSP-C `BSP_I2S_MCLK`, EX-C |
| I2S BCLK (SCLK) | 44 | (4.3B: RS485 TXD) | SCH-C table, BSP-C, EX-C |
| I2S LRCK (WS) | 16 | (4.3B: CAN RX) | SCH-C table, BSP-C, EX-C |
| I2S data to ES8311 (DSDIN) | 15 | (4.3B: CAN TX) | SCH-C table, BSP-C `BSP_I2S_DOUT` |
| I2S data from ES7210 (ASDOUT) | 43 | (4.3B: RS485 RXD) | SCH-C table, BSP-C `BSP_I2S_DSIN` |
| microSD CLK / CMD / D0 | 12 / 11 / 13 | same pins (4.3B labels them SCK/MOSI/MISO) | SCH-C SD-CARD + table, BSP-C `BSP_SD_*`, EX-C 05_sd |
| USB D- / D+ | 19 / 20 | same | SCH-C table |

GPIO43/44 are the UART0 pins. Bureau's console is USB-Serial-JTAG, so they are free for I2S,
but the ROM still prints its boot banner on GPIO43 at reset, before the I2S is set up.

### I/O expander (CH32V003 at I2C 0x24)

Not a CH422G. It is a CH32V003 microcontroller running Waveshare firmware (BSP-C depends on
`custom_io_expander_ch32v003`; older example comments still say CH422G, see REF-C
`docs/components.md`). Register protocol, every access is `[register, value]` (EXP, EX-C):

| Register | Meaning | Used by Bureau |
|---|---|---|
| 0x02 | direction, 1 = output (power-on 0xFF) | 0xDE: EXIO0/5 inputs, the rest outputs |
| 0x03 | output levels EXIO0-7 (power-on 0x00) | yes |
| 0x04 | input levels | no |
| 0x05 | PWM duty 0-255 for the backlight (EXIO_PWM) | yes |
| 0x06 | ADC, 2 bytes little endian, 10-bit (EXIO_ADC) | battery |
| 0x07 | RTC interrupt flag (PCF85063A INT goes to the expander, not the ESP32) | no |

| Bit | 4.3C (SCH-C table, EX-C header) | 4.3B (SCH-B table, `board_43b.c`) |
|---|---|---|
| EXIO0 | DI0 (isolated input) | DI0 |
| EXIO1 | touch reset (CTP_RST) | touch reset |
| EXIO2 | DISP: panel DISP pin + backlight driver enable | DISP / backlight enable |
| EXIO3 | PA_CTRL: NS4150B amplifier enable (10k pull-down) | LCD reset |
| EXIO4 | SDCS: microSD CD/D3 (10k pull-up) | SDCS |
| EXIO5 | DI1 (isolated input) | DI1 |
| EXIO6 / EXIO7 | DO0 / DO1 (isolated outputs) | (OD0 / OD1) |

The 4.3C panel's reset pin is not connected (pin 35 "NC"); BSP-C has `BSP_LCD_RST = NC`.
The expander's own reset is tied to the ESP32's EN (SCH-C "RESET = EXIO_RESET").

### Other chips

| Part | Bus / address | Source |
|---|---|---|
| GT911 touch | I2C 0x5D (INT low at reset), 0x14 alternate | REF-C, BSP-C; same code as the 4.3B |
| PCF85063ATL RTC | I2C 0x51; 32.768 kHz crystal; backed by the CR927 holder BAT1 through a diode | SCH-C RTC block; 4.3B has the same part at the same address (SCH-B, EX-B `PCF85063A_ADDRESS 0x51`, pins 8/9 in its sdkconfig.defaults) |
| ES8311 codec | I2C 0x18 (CE pulled low by R67 10k) = esp_codec_dev 0x30 | SCH-C Codec block, CODEC `ES8311_CODEC_DEFAULT_ADDR` |
| ES7210 ADC | I2C 0x40 (AD0/AD1 to GND by 0R, pull-ups NC; the schematic notes "0x40") = esp_codec_dev 0x80 | SCH-C ADC block, CODEC `ES7210_CODEC_DEFAULT_ADDR` |
| Microphones | MIC1, MIC2 analog into ES7210 MIC1/MIC2; ES7210 MIC3 is the ES8311 output looped back for echo cancellation | SCH-C ADC, MIC, AEC blocks |
| NS4150B amplifier | 3.3 V supply, enable = EXIO3, output to the 2-pin MX1.25 speaker header | SCH-C PA&SPEAKER block |
| Backlight | AP3032 boost; CTRL = DISP (EXIO2); EXIO_PWM through 10k/1 µF into FB, so **more duty = dimmer** | SCH-C LCD Backlight Power; BSP-C `bsp_display_brightness_set()` writes `(100 - pct) * 255 / 100`; EX-C caps the duty at 97 % "to prevent the screen from completely turning off" |
| Battery | CS8501 charger/boost. VBAT through R18 20k / R19 10k (1 %) to EXIO_ADC. CHRG and STDBY drive LED1/LED2 only. SW1 connects the cell (J5) | SCH-C Battery block; BSP-C `bsp_get_custom_io_adc()` computes `raw * 3 * 3.3 / 1023` V |

On the 4.3B, the same AP3032 network exists but the PWM resistor R11 goes to a test pad, not
to any chip (SCH-B), which is why its backlight is on/off only.

## What the firmware does on the 4.3C

| Feature | Cap bit | Implementation |
|---|---|---|
| Display, touch | — | shared `board.c` (same pins, timing, GT911 reset dance); the expander calls are in `board_43c.c` |
| Backlight level | `BACKLIGHT_LEVEL` | `board_backlight_level()`: 0 = DISP low; 1-100 maps to PWM duty 247..0 (levels 1-4 % act as 5 %). `board_backlight(true)` returns to the last level. Constants `BL_DUTY_DIMMEST`, `BL_MIN_PCT` in `board_logic.h` |
| RTC | `RTC` | shared `board.c` + `board_logic.c`. At boot `board_init()` sets the system clock from the RTC when it is valid (before Wi-Fi/SNTP); `net.c` writes it after every SNTP sync. Stored as UTC, years 2024-2049 (2050+ readings are taken as a chip set by Waveshare's demo code, which counts years from 1970), 24-hour mode. Invalid = oscillator-stop flag set (power lost with no coin cell), clock stopped, bad BCD or out-of-window year |
| Speaker | `SPEAKER` | `board_audio_43c.c`: esp_codec_dev, I2S1 duplex, 16-bit mono, 16 kHz default. Starts on first use; one task (4 KB stack, core 0, priority 3) plays queued sounds; amplifier on only while playing; callers never block |
| Microphones | `MIC` | same task: while `board_mic_level()` is polled, reads 100 ms blocks (PSRAM buffer) and keeps the peak; stops 2 s after the last poll. 24 dB gain |
| Battery | `BATTERY_LEVEL` only with `CONFIG_BUREAU_BATTERY=y` | expander ADC, read at most every 5 s, smoothed; percentage from a Li-ion resting-voltage curve. `charging` is always false (no signal reaches the ESP32) |
| microSD | `SD` | presence only: probes the card over the 1-bit SD bus in a short background task (no card-detect switch exists); no file system is mounted. Same code on the 4.3B |
| Isolated I/O | — | not used; DI0/DI1 are left as inputs and DO0/DO1 low |

Why the battery needs a Kconfig switch: with no cell, or with the battery switch off, the
sense point is the charger's output, which reads as a full cell while USB is connected. The
firmware cannot tell those apart, so it only claims a battery when told one is fitted.

### Code layout

`board.c` keeps everything the two boards share; `board_43b.c` / `board_43c.c` hold the
expander, backlight, caps, name and power; `board_audio_43c.c` the codecs; `board_logic.c`
the pure conversions (host tested in `firmware/tests/test_board.c`). Separate files rather
than `#if` blocks because the expanders share nothing but the bus, and the 4.3C adds a whole
audio stack the 4.3B must not link. `main/CMakeLists.txt` picks the files from
`CONFIG_BUREAU_BOARD_43C`; `main/idf_component.yml` pulls `espressif/esp_codec_dev` only for
that board (component-manager rule `$CONFIG{BUREAU_BOARD_43C} == True`, checked with
idf-component-manager 2.5.2: the 4.3B build prints "Skipping optional dependency").

## Build and flash

```bash
cd firmware
idf.py -B build-43c -D SDKCONFIG=build-43c/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.board_43c" set-target esp32s3
idf.py -B build-43c -D SDKCONFIG=build-43c/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.board_43c" build flash monitor
```

`sdkconfig.board_43c` selects the board and trims esp_codec_dev to the two codecs. A separate
build folder and sdkconfig keep the 4.3B build (`idf.py build`) untouched; defaults only
apply when the sdkconfig file is created, so do not reuse a 4.3B sdkconfig. With a cell on the
battery header, also set "A Li-ion cell is fitted" in menuconfig (Bureau menu) or uncomment
`CONFIG_BUREAU_BATTERY` in the overlay before the first build.

The schematic says: **turn the battery switch OFF while the board is connected to a computer
for debugging** (the panel draws ~550 mA, more than a low-power USB port gives).

Measured build sizes (ESP-IDF 5.5, zero warnings), with the code that calls the new board
functions linked in:

| Build | Image | DIRAM used |
|---|---|---|
| 4.3B before this change | 1,733,731 B | 147,935 B |
| 4.3B (RTC, SD probe) | 1,767,031 B | 148,247 B |
| 4.3C (adds audio, PWM, battery) | 1,822,143 B | 150,327 B |

Audio allocates nothing until first used; then about 6 KB of internal RAM for the I2S DMA
buffers and the task stack. The SD probe task takes 3 KB for about a second per probe.

## First-flash bring-up checklist

Do these in order; each step assumes the ones before it work. The hardware self-test screen
(**Settings > About > Hardware test**) exercises what the board reports in `board_caps()`; the serial monitor (`idf.py monitor` over the USB-C port) shows the
logs named here.

1. **Board name in the log.** Expect `board: ESP32-S3-Touch-LCD-4.3C ready`. If instead
   `board_43c: expander not answering`: nothing answers at 0x24. Check the board really is a
   4.3C, then scan the bus (any I2C scanner on GPIO8/9) and record what answers.
2. **Display.** The UI appears with correct colours and no shimmer. Wrong colours or a rolling
   picture point at the timing or PCLK edge (`panel_init()` in `board.c`).
3. **Touch.** `board: GT911 at 0x5d` (or 0x14) in the log; taps land where pressed in all four
   corners.
4. **Backlight sweep.** In the self-test, sweep 100 % down to 0 and back. Expect smooth dimming,
   off at 0. Note the lowest level that is still readable; if 5 % is too dark or still bright,
   adjust `BL_MIN_PCT` / `BL_DUTY_DIMMEST` in `board_logic.h`. If brightness goes *up* as the
   level goes down, the PWM sense is the other way round on this revision: report it.
5. **RTC across a power cycle.** Fit a CR927 cell. Let Wi-Fi connect (log `net: RTC set from
   SNTP`). Unplug all power (USB, DC in, battery switch off) for a minute, power up with Wi-Fi
   out of range or off: the log shows `board: clock set from RTC` and the clock is right. Then
   remove the coin cell, cycle power: `RTC time not valid; waiting for SNTP`, and the clock
   stays unknown until Wi-Fi is back.
6. **Speaker tone.** Needs a small speaker (4-8 Ω) on the 2-pin MX1.25 speaker header; it is
   usually not in the box. Play the self-test tone at a low volume first. Log `audio: codecs
   ready` on first use; `codec start failed` means the ES8311 (0x18) or ES7210 (0x40) did not
   answer. Listen for a click when the amplifier switches off after the tone.
7. **Microphone level.** In the self-test, speak or tap near the microphones; the level should
   move from near zero. Check both microphone holes (only the left I2S slot is read; which
   microphone that is needs confirming).
8. **Battery.** With a 3.7 V cell on the battery header and the switch on, enable
   `CONFIG_BUREAU_BATTERY`, rebuild, and compare the shown level with the cell voltage on a
   multimeter (4.2 V ≈ 100 %, 3.8 V ≈ 50 %, 3.3 V = 0 %). The red CHRG LED is on while charging
   and the DONE LED when full; Bureau cannot read these, so Home never shows "charging".
9. **Wi-Fi.** Joins a 2.4 GHz network from the set-up screen as on the 4.3B.
10. **OTA.** Pair a computer, push an update over Wi-Fi, confirm it boots and is marked healthy;
    roll back by pushing a bad image if you want to test that path too.

## Open questions (to check on the board)

- Backlight PWM direction and the darkest usable duty (step 4). Built from BSP-C, which
  inverts the duty, and the schematic, which injects the PWM into the LED driver's FB pin.
- Whether the CH32V003 needs more than ~100 ms after reset before it answers (the driver
  retries five times, 20 ms apart).
- ES8311 output level: `hw_gain.pa_voltage` is set to 3.3 V from the schematic (the NS4150B
  runs from 3.3 V); BSP-C uses 5.0 V. Too quiet or clipping → revisit.
- Which microphone the mono capture hears, and whether 24 dB gain is right.
- Battery: how far the reading sags under the panel's load; whether VBAT reads a usable value
  when the switch is off (it should not matter with `CONFIG_BUREAU_BATTERY` off).
- RTC crystal load capacitance: Bureau leaves the PCF85063A's CAP_SEL bit as found. If the clock
  drifts more than a few seconds a day, try the other setting.
- SD probe on the 4.3B: it uses the 1-bit SD bus on the pins Waveshare drives as SPI, which the
  card connector supports, but it has not been tried on either board.
- 4.3B note found while reading SCH-B: EXIO0 and EXIO5 are the isolated *inputs* DI0/DI1, and
  the CH422G push-pull mode drives them low (pre-existing; ~0.7 mA through the 4.7 kΩ pull-ups,
  harmless). The 4.3C build sets those two pins as inputs.
