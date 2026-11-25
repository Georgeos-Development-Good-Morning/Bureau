#!/usr/bin/env bash
# Renders every simulator view x {all, offline, bare} x {en, fr} with the ASan + UBSan build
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

VIEWS="home system music shortcuts lights shopping transit agenda github claude settings apps ambient perf"
STATES="all offline bare"
LANGS="en fr"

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
echo "asan sweep: $runs renders, $failed failed"
[ "$failed" -eq 0 ]
