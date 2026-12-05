# Third-party notices

## Desk Hub

The following firmware files are copied from, or based on, Desk Hub
(https://github.com/zacharyinserra/deskhub):

- `firmware/main/board.c`, `firmware/main/board.h` (copied)
- `firmware/main/board_7.c` (copied; the 7-inch board's I/O expander code)
- `firmware/main/lv_mem_psram.c` (copied)
- `firmware/main/display.c` (simplified from Desk Hub's version)
- `firmware/main/net.c` (adapted)
- `firmware/sdkconfig.defaults`, `firmware/partitions.csv` (adapted)
- `firmware/main/debug_web.c`, `firmware/main/perf.c` (written new, token-protected and off by
  default; the idea of `/debug/screenshot` and `/debug/perf` is Desk Hub's)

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

## Waveshare board facts

Pin and register facts for the ESP32-S3-Touch-LCD-7 were read from Waveshare's published
schematic and examples (https://github.com/waveshareteam/ESP32-S3-Touch-LCD-7, docs/BOARD.md);
no Waveshare code is copied.

## Windows installer (companion)

The Windows companion is Rust (`companion-rs/`), built into `Bureau.exe`, `bureau-cli.exe` and
`Bureau-Setup-<version>.exe` by `companion-rs/installer/build.sh`. It statically links the
crates listed in `companion-rs/Cargo.lock`, each under its own license (mostly MIT and
Apache-2.0); run `cargo tree` there for the list.

The earlier Python companion, removed in M4 (2026-12-05), was packaged with PyInstaller and
bundled CPython and its packages, one of them (pystray) under the GNU LGPL v3.0. Installers
built from it, if you still have one, carry their own `licenses` folder; this repository no
longer holds that source except in git history.
