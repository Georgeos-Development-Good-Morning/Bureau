#!/usr/bin/env bash
# Renders every scenario of scenarios.txt with the ASan + UBSan build and fails on any
# sanitizer report (or a crash). Used by CI (the ui job).
#
#   SIM_ASAN=1 firmware/sim/build.sh && firmware/sim/asan_sweep.sh
#
# The same as `sweep.sh --asan` (options such as `--only REGEX` and `-j N` pass through).
# Leak checking is off by default: the simulator never tears the UI down before exiting, so
# LeakSanitizer would only list LVGL's live objects. SWEEP_LEAKS=1 turns it on anyway.
set -euo pipefail
exec "$(dirname "$0")/sweep.sh" --asan "$@"
