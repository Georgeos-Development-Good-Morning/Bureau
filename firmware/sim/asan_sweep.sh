#!/usr/bin/env bash
# Renders every simulator view x {all, offline, bare} (English) with the ASan + UBSan build
# and fails on any sanitizer report (or a crash). Used by CI (ui-asan-sweep).
#
#   SIM_ASAN=1 firmware/sim/build.sh && firmware/sim/asan_sweep.sh
#
# Leak checking is off by default: the simulator never tears the UI down before exiting, so
# LeakSanitizer would only list LVGL's live objects. SWEEP_LEAKS=1 turns it on anyway.
set -uo pipefail
cd "$(dirname "$0")"
SIM=build/sim_asan
[ -x "$SIM" ] || { echo "no $SIM: run SIM_ASAN=1 ./build.sh first" >&2; exit 2; }

VIEWS="home system music shortcuts lights shopping transit agenda github claude weather settings apps ambient perf selftest"
STATES="all offline bare"
LANGS="en"

out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
export ASAN_OPTIONS="halt_on_error=1:abort_on_error=0:detect_leaks=${SWEEP_LEAKS:-0}"
export UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1"
export BUREAU_CLOCK="9:41"

runs=0 failed=0
for view in $VIEWS; do
  for state in $STATES; do
    for lang in $LANGS; do
      runs=$((runs + 1))
      log="$out/$view-$state-$lang.log"
      "$SIM" "$out/shot.ppm" "$lang" "$state" "$view" >"$log" 2>&1
      rc=$?
      if [ "$rc" -ne 0 ] || grep -qE "ERROR: (Address|Leak)Sanitizer|runtime error:|SUMMARY: UndefinedBehaviorSanitizer" "$log"; then
        failed=$((failed + 1))
        echo "FAIL: $view $state $lang (exit $rc)"
        grep -E -A30 "Sanitizer|runtime error:" "$log" | head -60
      fi
    done
  done
done
# Standby's morning summary (both faces, stale bus data, long titles) and do not disturb
# (always on, and the night schedule overridden by a tap on Home's moon).
extra() {  # name, then env assignments, then: lang state view
  local name=$1; shift
  runs=$((runs + 1))
  log="$out/extra-$name.log"
  env "$@" >"$log" 2>&1
  rc=$?
  if [ "$rc" -ne 0 ] || grep -qE "ERROR: (Address|Leak)Sanitizer|runtime error:|SUMMARY: UndefinedBehaviorSanitizer" "$log"; then
    failed=$((failed + 1))
    echo "FAIL: $name (exit $rc)"
    grep -E -A30 "Sanitizer|runtime error:" "$log" | head -60
  fi
}
for state in $STATES; do
  for lang in $LANGS; do
    for face in digital analog; do
      extra "morning-$face-$state-$lang" BUREAU_CLOCK=7:30 BUREAU_FACE=$face "$SIM" "$out/shot.ppm" "$lang" "$state" ambient
      extra "morning-age-$face-$state-$lang" BUREAU_CLOCK=7:30 BUREAU_AGE=200 BUREAU_AGENDA=long BUREAU_FACE=$face "$SIM" "$out/shot.ppm" "$lang" "$state" ambient
    done
    extra "morning-empty-$state-$lang" BUREAU_CLOCK=7:30 BUREAU_SHOP=0 BUREAU_OFF=0 "$SIM" "$out/shot.ppm" "$lang" "$state" ambient
    for view in home settings apps claude ambient; do
      extra "dnd-$view-$state-$lang" BUREAU_DND=1 BUREAU_CLAUDE=permission "$SIM" "$out/shot.ppm" "$lang" "$state" "$view"
    done
    extra "dnd-tap-$state-$lang" BUREAU_CLOCK=23:30 BUREAU_DND=night BUREAU_TAP=760,432 "$SIM" "$out/shot.ppm" "$lang" "$state" home
    extra "dnd-settings-$state-$lang" BUREAU_TAP=100,260 BUREAU_DRAG=500,420,500,120 "$SIM" "$out/shot.ppm" "$lang" "$state" settings
    # Morning summary open while the computer leaves, comes back and the language and theme change.
    extra "morning-seq-$state-$lang" BUREAU_CLOCK=7:30 BUREAU_SEQ=off,wait:3,on,frost,midnight "$SIM" "$out/shot.ppm" "$lang" "$state" ambient
  done
done
# Board hardware (sim_board.c): Settings' brightness and Sound sections, the hardware test on
# the 7 inch and with every cap (each cap, a touch, the backlight sweep and blink, writing the clock, the test
# tone, closing it, a rebuild while it is open), the Claude chime and a night-dimmed Standby.
for lang in $LANGS; do
  for caps in 7 all; do
    for view in settings-display settings-about selftest; do
      extra "board-$caps-$view-$lang" BUREAU_CAPS=$caps BUREAU_SCROLL=9999 "$SIM" "$out/shot.ppm" "$lang" all "$view"
    done
    extra "board-$caps-selftest-touch-$lang" BUREAU_CAPS=$caps BUREAU_BATTERY=57,charging BUREAU_PRESS=150,250 "$SIM" "$out/shot.ppm" "$lang" all selftest
    extra "board-$caps-selftest-backlight-$lang" BUREAU_CAPS=$caps BUREAU_TAP=710,298 BUREAU_WAIT=1 "$SIM" "$out/shot.ppm" "$lang" all selftest
    extra "board-$caps-selftest-seq-$lang" BUREAU_CAPS=$caps BUREAU_SEQ=tap:710:298,frost,midnight,tap:40:32,wait:3 "$SIM" "$out/shot.ppm" "$lang" all selftest
    extra "board-$caps-claude-$lang" BUREAU_CAPS=$caps BUREAU_CLAUDE=permission "$SIM" "$out/shot.ppm" "$lang" all home
  done
  extra "board-all-sound-$lang" BUREAU_CAPS=all BUREAU_SCROLL=9999 BUREAU_TAP=690,366 "$SIM" "$out/shot.ppm" "$lang" all settings-sound
  extra "board-all-sound-off-$lang" BUREAU_CAPS=all BUREAU_OFF=26 BUREAU_DRAG=640,190,520,190 "$SIM" "$out/shot.ppm" "$lang" all settings-sound
  extra "board-all-bright-drag-$lang" BUREAU_CAPS=all BUREAU_DRAG=740,305,560,305 BUREAU_DRAG_UP=1 "$SIM" "$out/shot.ppm" "$lang" all settings-display
  extra "board-all-selftest-clock-$lang" BUREAU_CAPS=all BUREAU_RTC=off BUREAU_SCROLL=200 BUREAU_TAP=705,325 "$SIM" "$out/shot.ppm" "$lang" all selftest
  extra "board-all-selftest-tone-$lang" BUREAU_CAPS=all BUREAU_MIC=0 BUREAU_SCROLL=9999 BUREAU_TAP=700,72 "$SIM" "$out/shot.ppm" "$lang" all selftest
  extra "board-all-night-$lang" BUREAU_CAPS=all BUREAU_CLOCK=23:30 BUREAU_OFF=17 BUREAU_WAIT=70 "$SIM" "$out/shot.ppm" "$lang" all ambient
done
# Lights with colours and Govee scenes: the colour sheet (extreme scene names, colours only),
# unreachable lights, a colour tap confirmed, a refused scene, and the computer leaving with the sheet open.
for lang in $LANGS; do
  for lights in color color6 color8 colorlink; do
    extra "lights-$lights-$lang" BUREAU_LIGHTS=$lights "$SIM" "$out/shot.ppm" "$lang" all lights
    extra "lights-$lights-sheet-$lang" BUREAU_LIGHTS=$lights BUREAU_SEQ=colors:0,frost,midnight "$SIM" "$out/shot.ppm" "$lang" all lights
  done
  extra "lights-color-shelf-$lang" BUREAU_LIGHTS=color6 BUREAU_SEQ=colors:4 "$SIM" "$out/shot.ppm" "$lang" all lights
  extra "lights-color-red-$lang" BUREAU_LIGHTS=color BUREAU_SEQ=colors:0,tap:92:170,shows:FD2C20 "$SIM" "$out/shot.ppm" "$lang" all lights
  extra "lights-scene-refused-$lang" BUREAU_LIGHTS=color BUREAU_SEQ=colors:0,tap:122:308 \
    BUREAU_RESULT="light,desk:scene:s1a2b3c,0,unknown id" "$SIM" "$out/shot.ppm" "$lang" all lights
  extra "lights-color-offline-$lang" BUREAU_LIGHTS=color BUREAU_SEQ=colors:0,off,wait:20 "$SIM" "$out/shot.ppm" "$lang" all lights
  extra "lights-none-$lang" BUREAU_LIGHTS=none "$SIM" "$out/shot.ppm" "$lang" all lights
done
echo "asan sweep: $runs renders, $failed failed"
[ "$failed" -eq 0 ]
