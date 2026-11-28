# Waveshare ESP32-S3-Touch-LCD-7 (800×480)

The board Bureau runs on: RGB panel, GT911 touch, and a CH422G I/O expander for touch reset,
backlight, LCD reset and the microSD select. Things that matter to the firmware:

- **16 MB flash.** The board on the bench has an ESP32-S3N16R8 (esptool and the bootloader both
  detect 16 MB), as Waveshare's wiki says. Schematic V1.2 shows an N8R8 (8 MB); for such a unit,
  see [8 MB units](#8-mb-units).
- **No clock chip.** The time comes from SNTP once Wi-Fi is up and is unknown until then.
- **Two expander outputs to leave alone.** EXIO5 switches the USB-C port to the CAN
  transceiver, and EXIO6 enables the panel's bias regulator. Bureau keeps both low, as
  Waveshare's own code does (see [Open questions](#open-questions-to-check-on-the-board)).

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
`www.waveshare.com` were not reachable from the build machine at first; the wiki
(`docs.waveshare.com/ESP32-S3-Touch-LCD-7`, read 2026-11-27) agrees with every pin below and
documents EXIO1/2/4/5 the same way. It lists 8 MB PSRAM, 5-point GT911 touch, an ST7262 panel
controller and an ESP32-S3N16R8 (16 MB flash), where the schematic shows N8R8.

## Pin table

### ESP32-S3 GPIOs

| Signal | GPIO | Source |
|---|---|---|
| LCD VSYNC / HSYNC / DE / PCLK | 3 / 46 / 5 / 7 | SCH-7 table, EX-7 `EXAMPLE_LCD_IO_RGB_*` |
| LCD data B3..B7, G2..G7, R3..R7 | 14, 38, 18, 17, 10 / 39, 0, 45, 48, 47, 21 / 1, 2, 42, 41, 40 | SCH-7 table, EX-7 `DATA0..DATA15` |
| LCD timing | 16 MHz PCLK, h 4/8/8, v 4/8/8, PCLK falling | | EX-7 `waveshare_rgb_lcd_port.c` |
| I2C SDA / SCL (touch, expander) | 8 / 9 | SCH-7 table, EX-7 |
| Touch INT (GT911) | 4 | SCH-7 table "CTP_IRQ", EX-7 |
| microSD MOSI(CMD) / SCK(CLK) / MISO(D0) | 11 / 12 / 13 | SCH-7 table and SD-CARD block |
| Sensor AD (analog input header) | 6 | SCH-7 table |
| RS485 TX / RX | 15 / 16 | SCH-7 table |
| USB D- / D+ (or CAN RX / TX, see USB_SEL) | 19 / 20 | SCH-7 table, USB switch block |
| UART0 TX / RX (to the CH343 on the "UART1" USB-C port) | 43 / 44 | SCH-7 table, USB to UART block |

Bureau uses only the panel, touch, I2C and microSD pins. The RS485, CAN, analog sensor and
UART headers are free for other projects (for example a link to a second ESP32).

### I/O expander (CH422G, I2C "addresses" 0x24 mode / 0x38 outputs)

`board_7.c` writes one byte to 0x24 to set the mode (0x01 =
push-pull outputs), one byte to 0x38 sets IO0-IO7. EX-7 writes exactly these.

| Bit | SCH-7 table | Bureau |
|---|---|---|
| EXIO1 | CTP_RST (touch reset) | reset pulse at boot, then high |
| EXIO2 | DISP: backlight driver enable | backlight on/off |
| EXIO3 | LCD_RST (through R112, marked "NC/100R") | held high |
| EXIO4 | SDCS: microSD CD/D3 (10k pull-up) | high for the SD probe |
| EXIO5 | **USB_SEL**: FSUSB42 switch select, 10k pull-down. Low = USB-C "USB" port to the ESP32's USB (console, flashing). High = those pins to the CAN transceiver | **always low** |
| EXIO6 | **LCD_VDD_EN**: SHDN pin of the AP3012 boost that makes the panel's AVDD / VGH / VGL, 10k pull-down | **always low**, as in EX-7 and AR-7 |
| EXIO0, EXIO7 | not connected | |

EX-7's sequence for comparison: 0x2C (backlight, LCD reset high, USB_SEL high) during the touch
reset, then 0x2E, then 0x1E (touch reset, backlight, LCD reset and SD select high; USB_SEL and
LCD_VDD_EN low). AR-7's CAN examples set USB_SEL high on purpose. Bureau's first write already
leaves both low, so USB stays on the ESP32 from boot.

### Other parts

| Part | Notes | Source |
|---|---|---|
| ESP32-S3N16R8 | 16 MB quad flash, 8 MB octal PSRAM (detected on the board). SCH-7 labels the module N8R8 and EX-7 builds with `FLASHSIZE_8MB`, `SPIRAM_MODE_OCT`, 80 MHz | esptool on the board, wiki, SCH-7, EX-7 |
| GT911 touch | I2C 0x5D with INT low at reset (0x14 alternate). Waveshare holds reset low 100 ms, then waits 200 ms; Bureau holds 20 ms, then waits 150 ms, which is within the GT911's timing | SCH-7, AR-7 touch pre-begin |
| Backlight | AP3032 boost, EN = DISP (EXIO2). The PWM option (BL_EN through R49/R50/R51 into FB) is marked NC and goes to a test pad, so **on/off only** | SCH-7 Backlight block |
| Battery | CS8501 charger. VBAT through a 200k/100k divider to test point TP1 only, so **no battery level** | SCH-7 Battery block |
| Clock | **No PCF85063A or other RTC** anywhere on SCH-7 | SCH-7 |

## What the firmware does on the 7 inch

| Feature | Cap bit | Implementation |
|---|---|---|
| Display, touch | — | `board.c` |
| Expander, backlight | — | `board_7.c` (CH422G) |
| Backlight level | none | on/off only (Settings shows no brightness slider) |
| RTC | none | `board_init()` logs ("no clock chip; waiting for SNTP"). The self-test hides its clock section |
| microSD | `SD` | presence probe (`board.c`) |
| Audio, battery | none | not on this board |

## Build and flash

```bash
cd firmware
idf.py set-target esp32s3
idf.py build flash monitor
```

There is only one board, so no overlay or separate build folder is needed. If you have an old
`firmware/sdkconfig` from before the switch to this board, delete it first: defaults only apply
when the sdkconfig file is created.

Flash over the USB-C port marked **USB** (the ESP32's own USB; the serial monitor is there
too). The port marked **UART1** goes through a CH343 USB-serial chip to UART0 and also works
for flashing (hold BOOT, tap RESET if it does not enter download mode by itself), but Bureau's
log goes to the USB port.

Partition layout (`partitions.csv`): nvs 24 KB at 0x9000, otadata at 0xF000, phy_init at
0x11000, then two 7 MB firmware slots at 0x20000 and 0x720000.

Measured on the board (ESP-IDF 6.1.1, zero warnings, 2026-11-27): 1,830,816 B image, about a
quarter of a slot. First boot: panel, GT911 at 0x5d, Wi-Fi (WPA3) and the hub all came up.

### 8 MB units

If esptool reports 8 MB flash, put this in `firmware/sdkconfig.defaults` instead of the 16 MB
line, replace `partitions.csv` with two `0x3F0000` slots at `0x20000` and `0x410000` (as in git
history before 2026-11-27), delete `firmware/sdkconfig` and rebuild:

```
CONFIG_ESPTOOLPY_FLASHSIZE_8MB=y
```

## First-flash bring-up checklist

Do these in order; each step assumes the ones before it work. The serial monitor
(`idf.py monitor` on the USB port) shows the logs named here.

1. **Boots, and the log names the board.** Expect `board: ESP32-S3-Touch-LCD-7 ready` and
   `board: no clock chip; waiting for SNTP`. If the bootloader complains about the flash size or
   partition table, the board may be an 8 MB unit: see [8 MB units](#8-mb-units).
2. **Backlight and picture.** The backlight comes on and the UI appears with correct colours and
   no shimmer. **If the backlight is on but the panel stays blank, white or grey, or the image is
   faint:** the panel may need its bias regulator on. Set EXIO6 (LCD_VDD_EN) high: in
   `board_7.c`, add `EXIO_LCD_VDD_EN` (`1u << 6`) to the `set` mask in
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
8. **Wi-Fi, pairing, OTA.** Push one update over Wi-Fi to check that the second
   slot (0x720000) boots and is marked healthy.

## Open questions (to check on the board)

- **EXIO6 / LCD_VDD_EN.** SCH-7 shows it driving the AP3012's active-low SHDN pin with a 10k
  pull-down, while every Waveshare example (EX-7, AR-7) drives it low. Tried on the board
  (2026-11-27): with it high the picture is visibly brighter; the lower brightness was preferred,
  so Bureau keeps it low, as the examples do. To get the brighter picture, add `EXIO_LCD_VDD_EN`
  to the masks in `board_exp_touch_reset()` (`board_7.c`). Not yet known whether the regulator
  it switches on affects Wi-Fi (one beacon-timeout drop was seen while it was being toggled).
- **Board revision.** Written from schematic V1.2. The silkscreen says "VER1.2" next to the
  board name; check yours.
