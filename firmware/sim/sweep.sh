#!/usr/bin/env bash
# Renders every scenario of scenarios.txt and compares the images with renders.sha256.
#
#   firmware/sim/build.sh && firmware/sim/sweep.sh            # list the scenarios whose pixels changed
#   firmware/sim/sweep.sh --bless                             # write renders.sha256 from this build
#   SIM_ASAN=1 firmware/sim/build.sh && firmware/sim/sweep.sh --asan   # sanitizer reports only
#
# Options:
#   --bless        write renders.sha256 instead of comparing with it
#   --asan         run build/sim_asan and fail on any AddressSanitizer / UBSan report or crash;
#                  the images are not compared (asan_sweep.sh, CI)
#   --only REGEX   only the scenarios whose name matches (extended regex); --bless then keeps
#                  the other lines of renders.sha256 as they were
#   -j N           N renders at a time (default: the number of processors)
#   --sim PATH     another simulator binary (e.g. a copy of build/sim from before a change)
#   --depth 16     the RGB565 build (build.sh --depth 16: build/sim16, build/sim16_asan), as the
#                  panel draws; compared with renders16.sha256 when that file exists (--bless
#                  writes it), else only rendered and checked for failures. Default 32.
#
# The images and each scenario's output stay in build/sweep/<name>.ppm and .log, so a changed
# one can be opened. Exit status: 0 = every scenario rendered (and, when comparing, no pixel
# changed); 1 = something changed, failed or is missing from renders.sha256; 2 = bad usage.
# Each scenario runs with a clean environment: only its own BUREAU_* settings and the defaults
# below, so a variable left set in your shell can't change a render.
set -uo pipefail
cd "$(dirname "$0")"

# Every scenario sees this day and time unless its line says otherwise: renders are the same
# on any day (countdowns, greetings and the weather's hours follow the date and the clock).
DEFAULTS=(BUREAU_DATE=2026-12-05 BUREAU_CLOCK=9:41)
# The example messages, wherever the simulator binary is (--sim may name a copy elsewhere).
DEFAULTS+=(BUREAU_FIXTURES="$(cd ../../protocol/fixtures && pwd)")

bless=0 asan=0 only="" jobs="$(nproc 2>/dev/null || echo 4)" sim="" depth=32
while [ $# -gt 0 ]; do
  case "$1" in
    --bless) bless=1 ;;
    --asan) asan=1 ;;
    --only) only="${2:?--only needs a pattern}"; shift ;;
    -j) jobs="${2:?-j needs a number}"; shift ;;
    --sim) sim="${2:?--sim needs a path}"; shift ;;
    --depth) depth="${2:?--depth needs 16 or 32}"; shift ;;
    *) echo "unknown option $1 (see the top of sweep.sh)" >&2; exit 2 ;;
  esac
  shift
done
case "$depth" in
  32) suf="" sums=renders.sha256 ;;
  16) suf=16 sums=renders16.sha256 ;;
  *) echo "--depth takes 16 or 32" >&2; exit 2 ;;
esac
dopt=""; [ "$depth" = 16 ] && dopt=" --depth 16"
[ -n "$sim" ] || { [ "$asan" = 1 ] && sim=build/sim${suf}_asan || sim=build/sim$suf; }
if [ ! -x "$sim" ]; then
  if [ "$asan" = 1 ]; then echo "no $sim: run SIM_ASAN=1 ./build.sh$dopt first" >&2; else echo "no $sim: run ./build.sh$dopt first" >&2; fi
  exit 2
fi
# 16 bit without a baseline yet: render and look for failures, compare nothing.
compare=1
[ "$depth" = 16 ] && [ "$bless" = 0 ] && [ ! -f "$sums" ] && compare=0
[ "$bless" = 1 ] && [ "$asan" = 1 ] && { echo "--bless compares images; --asan doesn't make any" >&2; exit 2; }
sim="$(cd "$(dirname "$sim")" && pwd)/$(basename "$sim")"

out=build/sweep
rm -rf "$out" && mkdir -p "$out"
SANITIZER='ERROR: (Address|Leak)Sanitizer|runtime error:|SUMMARY: UndefinedBehaviorSanitizer'

# The table: name, state, view, then VAR=value settings ("%20" in a value is a space).
names=() states=() views=() settings=()
while read -r name state view rest; do
  case "$name" in ''|'#'*) continue ;; esac
  [ -n "$only" ] && ! [[ "$name" =~ $only ]] && continue
  names+=("$name") states+=("$state") views+=("$view") settings+=("$rest")
done < <(sed 's/\r$//' scenarios.txt)
dupes="$(printf '%s\n' "${names[@]}" | sort | uniq -d)"
[ -z "$dupes" ] || { echo "scenarios.txt names a scenario twice: $dupes" >&2; exit 2; }
[ "${#names[@]}" -gt 0 ] || { echo "no scenario matches" >&2; exit 2; }

render() {  # index
  local i=$1 name=${names[$1]} vars=() kv
  local -; set -f  # a value with * or ? is not a file pattern
  for kv in ${settings[$i]}; do vars+=("${kv//%20/ }"); done
  env -i PATH="$PATH" ASAN_OPTIONS="${ASAN_OPTIONS:-}" UBSAN_OPTIONS="${UBSAN_OPTIONS:-}" \
    "${DEFAULTS[@]}" "${vars[@]}" \
    "$sim" "$out/$name.ppm" en "${states[$i]}" "${views[$i]}" >"$out/$name.log" 2>&1
  echo $? >"$out/$name.rc"
}
if [ "$asan" = 1 ]; then
  # Leak checking is off by default: the simulator never tears the UI down before exiting, so
  # LeakSanitizer would only list LVGL's live objects. SWEEP_LEAKS=1 turns it on anyway.
  export ASAN_OPTIONS="halt_on_error=1:abort_on_error=0:detect_leaks=${SWEEP_LEAKS:-0}"
  export UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1"
fi
running=0
for i in "${!names[@]}"; do
  render "$i" &
  running=$((running + 1))
  if [ "$running" -ge "$jobs" ]; then wait -n; running=$((running - 1)); fi
done
wait

failed=0 changed=() new=()
declare -A results=()
declare -A blessed=()
if [ -f "$sums" ]; then
  while read -r sum name; do [ -n "$name" ] && blessed[$name]=$sum; done < <(sed 's/\r$//' "$sums")
fi
for i in "${!names[@]}"; do
  name=${names[$i]} log="$out/${names[$i]}.log"
  rc="$(cat "$out/$name.rc")"
  if [ "$rc" != 0 ] || grep -qE "$SANITIZER" "$log" || { [ "$asan" = 0 ] && [ ! -s "$out/$name.ppm" ]; }; then
    failed=$((failed + 1))
    echo "FAIL: $name (exit $rc)"
    grep -E -A30 "Sanitizer|runtime error:|no fixture|not applied" "$log" | head -60
    continue
  fi
  [ "$asan" = 1 ] && continue
  sum="$(sha256sum "$out/$name.ppm" | cut -d' ' -f1)"
  results[$name]=$sum
  if [ -z "${blessed[$name]:-}" ]; then new+=("$name")
  elif [ "${blessed[$name]}" != "$sum" ]; then changed+=("$name"); fi
done

n=${#names[@]}
if [ "$asan" = 1 ]; then
  echo "asan sweep: $n renders, $failed failed"
  [ "$failed" -eq 0 ]; exit
fi
if [ "$compare" = 0 ]; then
  echo "sweep: $n renders at 16 bit, $failed failed (no $sums to compare with: --bless writes it)"
  [ "$failed" -eq 0 ]; exit
fi
if [ "$bless" = 1 ]; then
  [ "$failed" -eq 0 ] || { echo "sweep: $failed of $n scenarios failed; $sums left as it was"; exit 1; }
  # One line per scenario of the table, in its order: this run's sum, or (outside --only) the
  # line $sums already had.
  sed 's/\r$//' scenarios.txt | while read -r name _; do
    case "$name" in ''|'#'*) continue ;; esac
    sum="${results[$name]:-${blessed[$name]:-}}"
    if [ -n "$sum" ]; then echo "$sum  $name"; fi
  done >"$sums.new" && mv "$sums.new" "$sums"
  echo "sweep: blessed $n renders into $sums"
  exit 0
fi
# Lines of $sums whose scenario is no longer in the table.
gone=()
if [ -z "$only" ]; then
  declare -A present=(); for name in "${names[@]}"; do present[$name]=1; done
  for name in "${!blessed[@]}"; do [ -n "${present[$name]:-}" ] || gone+=("$name"); done
fi
for name in "${changed[@]}"; do echo "changed: $name ($out/$name.ppm)"; done
for name in "${new[@]}"; do echo "new (not in $sums): $name"; done
for name in "${gone[@]}"; do echo "gone from scenarios.txt: $name"; done
echo "sweep: $n renders, ${#changed[@]} changed, ${#new[@]} new, ${#gone[@]} gone, $failed failed"
[ "$failed" -eq 0 ] && [ ${#changed[@]} -eq 0 ] && [ ${#new[@]} -eq 0 ] && [ ${#gone[@]} -eq 0 ]
