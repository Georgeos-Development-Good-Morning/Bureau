# Waveshare ESP32-S3-Touch-LCD-7 (800×480)

Bureau's third board. It is wired like the 4.3B: the same RGB panel pins and timing, the same
GT911 touch, the same CH422G I/O expander bits for touch reset, backlight, LCD reset and the
microSD select, and the same microSD wiring. The screen is bigger, but the pixels and the UI
are the same. It differs in three ways that matter to the firmware:

- **8 MB flash, not 16 MB.** It needs its own partition table (`firmware/partitions_8mb.csv`),
  selected by the `sdkconfig.board_7` overlay. **Flashing a 4.3B image onto it will not boot
  properly**, because the 4.3B's second firmware slot starts past the end of 8 MB.
- **No clock chip.** The time comes from SNTP once Wi-Fi is up and is unknown until then.
- **Two extra expander outputs.** EXIO5 switches the USB-C port to the CAN transceiver, and
  EXIO6 enables the panel's bias regulator. Bureau keeps both low, as Waveshare's own code does
  (see [Open questions](#open-questions-to-check-on-the-board)).

This is the original 7 inch board. The **ESP32-S3-Touch-LCD-7B** (1024×600) is a different
board and is not supported.

Status: written from Waveshare's schematic and example code before the board was tried.
Nothing here has run on a 7 inch yet. Work through the
[bring-up checklist](#first-flash-bring-up-checklist) on the first flash.

## Sources

All pin facts below come from these files, cloned 2026-11-26 (read only, nothing executed):

| Tag | What | Where |
|---|---|---|
| **SCH-7** | 7 inch schematic **V1.2** (Altium PDF, page 1 has every circuit and the GPIO table; page 2 is the silkscreen) | `github.com/waveshareteam/ESP32-S3-Touch-LCD-7` @ `f942d68`, `hardware/schematics/ESP32-S3-Touch-LCD-7-Sch.pdf` |
| **EX-7** | Waveshare's ESP-IDF LVGL 9 example | same repo, `examples/ESP-IDF/09_lvgl_v9_demo/components/waveshare_rgb_lcd_port.{c,h}`, `sdkconfig.defaults` |
| **AR-7** | Waveshare's Arduino examples | same repo, `examples/Arduino/examples/03_SD_Test`, `06_TWAItransmit`, `10_lvgl_v9_demo/esp_panel_board_custom_conf.h` |

Waveshare publishes no ESP-IDF board support package for this board (none in
`waveshareteam/Waveshare-ESP32-components` @ `0ea86e4`). `docs.waveshare.net` and
`www.waveshare.com` were not reachable from the build machine. The product-page facts here
(8 MB flash, 8 MB PSRAM, 512 KB SRAM, 5-point touch) are the ones the user copied from the listing.

## Pin table

"Same" = identical on the 4.3B and already in `firmware/main/board.c`.

### ESP32-S3 GPIOs

| Signal | GPIO | 4.3B | Source |
|---|---|---|---|
| LCD VSYNC / HSYNC / DE / PCLK | 3 / 46 / 5 / 7 | same | SCH-7 table, EX-7 `EXAMPLE_LCD_IO_RGB_*` |
| LCD data B3..B7, G2..G7, R3..R7 | 14, 38, 18, 17, 10 / 39, 0, 45, 48, 47, 21 / 1, 2, 42, 41, 40 | same | SCH-7 table, EX-7 `DATA0..DATA15` |
| LCD timing | 16 MHz PCLK, h 4/8/8, v 4/8/8, PCLK falling | same | EX-7 `waveshare_rgb_lcd_port.c` |
| I2C SDA / SCL (touch, expander) | 8 / 9 | same | SCH-7 table, EX-7 |
| Touch INT (GT911) | 4 | same | SCH-7 table "CTP_IRQ", EX-7 |
| microSD MOSI(CMD) / SCK(CLK) / MISO(D0) | 11 / 12 / 13 | same | SCH-7 table and SD-CARD block |
| Sensor AD (analog input header) | 6 | (4.3B: RTC_INT) | SCH-7 table |
| RS485 TX / RX | 15 / 16 | same | SCH-7 table |
| USB D- / D+ (or CAN RX / TX, see USB_SEL) | 19 / 20 | USB only | SCH-7 table, USB switch block |
| UART0 TX / RX (to the CH343 on the "UART1" USB-C port) | 43 / 44 | (4.3B: RS485) | SCH-7 table, USB to UART block |

Bureau uses only the panel, touch, I2C and microSD pins. The RS485, CAN, analog sensor and
UART headers are free for other projects (for example a link to a second ESP32).

### I/O expander (CH422G, I2C "addresses" 0x24 mode / 0x38 outputs)

The same chip and protocol as the 4.3B (`board_43b.c`): one byte to 0x24 sets the mode (0x01 =
push-pull outputs), one byte to 0x38 sets IO0-IO7. EX-7 writes exactly these.

| Bit | 7 inch (SCH-7 table) | 4.3B | Bureau |
|---|---|---|---|
| EXIO1 | CTP_RST (touch reset) | same | reset pulse at boot, then high |
| EXIO2 | DISP: backlight driver enable | same | backlight on/off |
| EXIO3 | LCD_RST (through R112, marked "NC/100R") | same | held high |
| EXIO4 | SDCS: microSD CD/D3 (10k pull-up) | same | high for the SD probe |
| EXIO5 | **USB_SEL**: FSUSB42 switch select, 10k pull-down. Low = USB-C "USB" port to the ESP32's USB (console, flashing). High = those pins to the CAN transceiver | (DI1) | **always low** |
| EXIO6 | **LCD_VDD_EN**: SHDN pin of the AP3012 boost that makes the panel's AVDD / VGH / VGL, 10k pull-down | (OD0) | **always low**, as in EX-7 and AR-7 |
| EXIO0, EXIO7 | not connected | | |

EX-7's sequence for comparison: 0x2C (backlight, LCD reset high, USB_SEL high) during the touch
reset, then 0x2E, then 0x1E (touch reset, backlight, LCD reset and SD select high; USB_SEL and
LCD_VDD_EN low). AR-7's CAN examples set USB_SEL high on purpose. Bureau's first write already
leaves both low, so USB stays on the ESP32 from boot.

### Other parts

| Part | Notes | Source |
|---|---|---|
| ESP32-S3-WROOM-1-N8R8 | 8 MB quad flash, 8 MB octal PSRAM. EX-7 builds with `FLASHSIZE_8MB`, `SPIRAM_MODE_OCT`, 80 MHz | SCH-7 module label, EX-7 `sdkconfig.defaults` |
| GT911 touch | I2C 0x5D with INT low at reset (0x14 alternate). Waveshare holds reset low 100 ms, then waits 200 ms; Bureau holds 20 ms, then waits 150 ms, which is within the GT911's timing | SCH-7, AR-7 touch pre-begin |
| Backlight | AP3032 boost, EN = DISP (EXIO2). The PWM option (BL_EN through R49/R50/R51 into FB) is marked NC and goes to a test pad, so **on/off only**, as on the 4.3B | SCH-7 Backlight block |
| Battery | CS8501 charger. VBAT through a 200k/100k divider to test point TP1 only, so **no battery level** | SCH-7 Battery block |
| Clock | **No PCF85063A or other RTC** anywhere on SCH-7 | SCH-7 |

## What the firmware does on the 7 inch

| Feature | Cap bit | Implementation |
|---|---|---|
| Display, touch | — | shared `board.c`, unchanged |
| Expander, backlight | — | `board_43b.c` (CH422G), shared with the 4.3B; only `board_caps()` and `board_name()` differ, behind `CONFIG_BUREAU_BOARD_7` |
| Backlight level | none | on/off only (Settings shows no brightness slider) |
| RTC | none | `board_init()` skips the clock chip ("no clock chip; waiting for SNTP"). The self-test hides its clock section |
| microSD | `SD` | presence probe, same code as the 4.3B |
| Audio, battery | none | not on this board |

## Build and flash

```bash
cd firmware
idf.py -B build-7 -D SDKCONFIG=build-7/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.board_7" set-target esp32s3
idf.py -B build-7 -D SDKCONFIG=build-7/sdkconfig \
       -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.board_7" build flash monitor
```

`sdkconfig.board_7` selects the board, 8 MB flash and `partitions_8mb.csv`. A separate build
folder and sdkconfig keep the 4.3B build (`idf.py build`) untouched. Defaults only apply when
the sdkconfig file is created, so do not reuse a 4.3B sdkconfig.

Flash over the USB-C port marked **USB** (the ESP32's own USB; the serial monitor is there
too). The port marked **UART1** goes through a CH343 USB-serial chip to UART0 and also works
for flashing (hold BOOT, tap RESET if it does not enter download mode by itself), but Bureau's
log goes to the USB port.

Partition layout (`partitions_8mb.csv`):

| Name | Offset | Size |
|---|---|---|
| nvs | 0x9000 | 24 KB (same as the 4.3B) |
| otadata | 0xF000 | 8 KB |
| phy_init | 0x11000 | 4 KB |
| ota_0 | 0x20000 | 0x3F0000 (4,128,768 B) |
| ota_1 | 0x410000 | 0x3F0000, ends at 8 MB |

Both slots are about 2.3 times the current image, so OTA with rollback works as on the 4.3B.

Measured (ESP-IDF 5.5, zero warnings, 2026-11-26):

| Build | Image | Slot used | DIRAM used |
|---|---|---|---|
| 7 inch (`sdkconfig.board_7`) | 1,782,528 B (0x1B3300) | 43 % of 0x3F0000 | 148,511 B |
| 4.3B (default), same commit | 1,782,528 B | 24 % of 7 MB | 148,511 B |

The two images are the same size because the 7 inch only changes two return values and skips
the RTC probe. The built partition table and bootloader both report 8 MB, and `ota_1` ends at
exactly 0x800000.

## First-flash bring-up checklist

Do these in order; each step assumes the ones before it work. The serial monitor
(`idf.py monitor` on the USB port) shows the logs named here.

1. **Boots, and the log names the board.** Expect `board: ESP32-S3-Touch-LCD-7 ready` and
   `board: no clock chip; waiting for SNTP`. If the bootloader complains about the flash size or
   partition table, the image was not built with `sdkconfig.board_7` (or reused a 4.3B sdkconfig).
2. **Backlight and picture.** The backlight comes on and the UI appears with correct colours and
   no shimmer. **If the backlight is on but the panel stays blank, white or grey, or the image is
   faint:** the panel may need its bias regulator on. Set EXIO6 (LCD_VDD_EN) high: in
   `board_43b.c`, add `EXIO_LCD_VDD_EN` (`1u << 6`) to the `set` mask in
   `board_exp_touch_reset()`, rebuild and report the result.
3. **Touch.** `board: GT911 at 0x5d` (or 0x14) in the log; taps land where pressed in all four
   corners.
4. **USB stays connected.** The serial monitor keeps running after boot. If the USB port
   disconnects as the screen comes on, USB_SEL went high: report it.
5. **Clock.** With Wi-Fi connected the time is right within a few seconds. Without Wi-Fi, Home
   shows "--:--" and "Setting the clock..." rather than a wrong time. Settings > About >
   Hardware test has no clock-chip section.
6. **Backlight off.** Settings' screen-off and night mode turn the backlight fully off, and a
   touch wakes it (without activating what was under the finger).
7. **microSD.** In the hardware test, with and without a card.
8. **Wi-Fi, pairing, OTA.** As on the 4.3B. Push one update over Wi-Fi to check that the second
   slot (0x410000) boots and is marked healthy.

## Open questions (to check on the board)

- **EXIO6 / LCD_VDD_EN.** SCH-7 shows it driving the AP3012's active-low SHDN pin with a 10k
  pull-down, which suggests the panel bias is off while it is low. Yet every Waveshare example
  for this board (EX-7, AR-7) drives it low and never sets it, and those examples are what the
  board ships with. Bureau follows the examples. Step 2 says what to change if the panel needs it.
- **Board revision.** Written from schematic V1.2. The silkscreen says "VER1.2" next to the
  board name; check yours.
