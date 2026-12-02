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

The Windows build of the companion (`companion/release/`, `Bureau-Setup-<version>.exe`) is made
with PyInstaller and bundles the CPython runtime and the third-party Python packages the
companion uses with all its extras: websockets, psutil, keyring, Pillow, pystray, pynput, bleak,
the winrt packages, gtfs-realtime-bindings, protobuf and their dependencies. Each keeps its own
license.

Two of them are under the GNU Lesser General Public License v3.0:

- pystray (https://pypi.org/project/pystray/, source at https://github.com/moses-palmer/pystray)
- pynput (https://pypi.org/project/pynput/, source at https://github.com/moses-palmer/pynput)

They are bundled unmodified. Their source is on their PyPI pages, and the companion's own
source, which this repository holds, can be rebuilt with another version of either
(`companion/release/build.ps1`).

At build time `companion/release/collect_licenses.py` copies the license files of every
bundled package and CPython's `LICENSE.txt` into a `licenses` folder next to `Bureau.exe`,
with an index, `licenses/THIRD_PARTY_LICENSES.txt` (name, version, license, source link). The
installer puts it in the install folder and adds a "Third-party licenses" Start-menu entry. The
full GPL v3.0 text, which the LGPL v3.0 refers to, is pystray's `COPYING` in that folder.
