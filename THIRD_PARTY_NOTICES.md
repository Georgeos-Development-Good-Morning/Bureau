# Third-party notices

## Desk Hub

The following firmware files are copied from, or based on, Desk Hub
(https://github.com/zacharyinserra/deskhub):

- `firmware/main/board.c`, `firmware/main/board.h` (copied)
- `firmware/main/lv_mem_psram.c` (copied)
- `firmware/main/display.c` (simplified from Desk Hub's version)
- `firmware/main/net.c` (adapted)
- `firmware/sdkconfig.defaults`, `firmware/partitions.csv` (adapted)

Each of these files has a header comment saying so. Desk Hub's license:

```
MIT License

Copyright (c) 2026 Desk Hub contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Inter font

`firmware/main/fonts/Inter-Medium.ttf` and `Inter-SemiBold.ttf` are the Inter
typeface by Rasmus Andersson (https://github.com/rsms/inter), Latin subset,
taken from Desk Hub's repo. Licensed under the SIL Open Font License 1.1; the
full license is in `firmware/main/fonts/OFL-Inter.txt`.

## LVGL

The firmware uses LVGL (https://lvgl.io), MIT License, pulled in by the ESP-IDF
component manager (and by `firmware/sim/build.sh` for the desktop preview).

## esp_codec_dev

The ESP32-S3-Touch-LCD-4.3C build uses Espressif's esp_codec_dev
(https://github.com/espressif/esp-adf/tree/master/components/esp_codec_dev),
Apache License 2.0, pulled in by the ESP-IDF component manager for that board only.
Pin and register facts for that board were read from Waveshare's published
schematic and examples (https://github.com/waveshareteam/ESP32-S3-Touch-LCD-4.3C);
no Waveshare code is copied. The same applies to the ESP32-S3-Touch-LCD-7 build
(https://github.com/waveshareteam/ESP32-S3-Touch-LCD-7, docs/BOARD_7.md).
