#!/usr/bin/env bash
# Builds a desktop preview of the firmware UI against real LVGL 9.2.2.
# Needs gcc and git. Runs on Linux and on WSL on Windows; not on macOS yet
# (its ld cannot embed the fonts with -b binary, see below).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
# --depth 16: render in RGB565 like the panel (LV_COLOR_DEPTH 16), into build/sim16 (and with
# SIM_ASAN=1 build/sim16_asan), with its own LVGL build; sweep.sh --depth 16 runs it. The default
# (32) is what renders.sha256 holds.
DEPTH=32
if [ "${1:-}" = --depth ]; then DEPTH="${2:-}"; fi
case "$DEPTH" in
  32) SUF="" DEPTH_FLAG="" ;;
  16) SUF=16 DEPTH_FLAG="-DLV_COLOR_DEPTH=16" ;;
  *) echo "--depth takes 16 or 32" >&2; exit 2 ;;
esac
[ -d build/lvgl ] || git clone -q --depth 1 --branch v9.2.2 https://github.com/lvgl/lvgl.git build/lvgl
# cJSON, for the example messages (protocol/fixtures): the same release as the firmware uses
# (dependencies.lock).
[ -e build/cJSON ] || git clone -q --depth 1 --branch v1.7.19 https://github.com/DaveGamble/cJSON.git build/cJSON
cjson_status="$(git -C build/cJSON status --porcelain)"
if [ "$(git -C build/cJSON rev-parse HEAD)" != c859b25da02955fef659d658b8f324b5cde87be3 ] ||
   [ -n "$cjson_status" ]; then
  echo "Stale or modified build/cJSON: remove it and rerun to clone v1.7.19." >&2
  exit 1
fi
FLAGS="-O1 $DEPTH_FLAG -DWIFI_STORE_HOST_TEST -DLV_CONF_INCLUDE_SIMPLE -I. -Istub -Ibuild/lvgl -Ibuild/cJSON -I../main"
# Again whenever lv_conf.h changes (a feature switched on needs its sources compiled in).
LIB=build/liblvgl$SUF.a
if [ ! -f $LIB ] || [ lv_conf.h -nt $LIB ]; then
  echo "compiling LVGL (once, ~1 min)..."
  rm -f $LIB
  (cd build && rm -rf obj$SUF && mkdir -p obj$SUF && cd obj$SUF && \
    for f in $(find ../lvgl/src -name '*.c'); do gcc $FLAGS -I../.. -I../../stub -I../lvgl -w -c "$f" -o "$(echo "$f" | tr '/.' '__').o"; done && \
    ar rcs ../liblvgl$SUF.a *.o)
fi
# Embed the fonts the same way ESP-IDF's EMBED_FILES does.
(cd ../main/fonts && ld -r -b binary -o ../../sim/build/fonts.o Inter-Medium.ttf Inter-SemiBold.ttf 2>/dev/null) || {
  echo "ld -b binary not available (macOS): use Linux or WSL for now"; exit 1; }
UI_SRCS="../main/ui.c ../main/ui_model.c ../main/ui_theme.c ../main/ui_comp.c ../main/ui_nav.c ../main/ui_home.c ../main/ui_system.c ../main/ui_internet.c ../main/ui_needs_you.c
  ../main/ui_music.c ../main/ui_shortcuts.c ../main/ui_lights.c ../main/ui_shopping.c ../main/ui_transit.c
  ../main/ui_agenda.c ../main/ui_github.c ../main/ui_claude.c ../main/ui_settings.c ../main/ui_ambient.c ../main/ui_setup.c ../main/ui_layout.c
  ../main/ui_sound.c ../main/ui_selftest.c ../main/ui_weather.c ../main/ota_consent.c ../main/ui_taps.c ../main/ui_light_view.c ../main/ui_claude_view.c ../main/ui_ambient_view.c ../main/ui_transit_view.c ../main/ui_github_view.c ../main/ui_internet_view.c ../main/ui_wifi_view.c ../main/ui_agenda_view.c ../main/pending_save.c ../main/ui_actions.c ../main/ui_text.c ../main/ui_agents.c ../main/ui_pending.c ../main/ui_summary.c ../main/ui_weather_view.c ../main/ui_screen.c ../main/ui_layers.c ../main/ui_computer_view.c ../main/ui_overlays.c ../main/ui_press.c ../main/ui_held.c ../main/ui_alert.c"
# What the computer sends goes through the board's own parsers and message table.
MSG_SRCS="../main/hub_messages.c ../main/hub_proto.c build/cJSON/cJSON.c"
gcc $FLAGS -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers sim.c sim_net.c sim_board.c $UI_SRCS $MSG_SRCS ../main/shopping.c ../main/wifi_store.c build/fonts.o $LIB -lm -o build/sim$SUF
echo "built: ./build/sim$SUF preview.ppm en [state] [view]"
# SIM_ASAN=1: also build build/sim_asan with AddressSanitizer + UBSan (the UI sources only).
if [ "${SIM_ASAN:-0}" = 1 ]; then
  gcc -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer $DEPTH_FLAG -DWIFI_STORE_HOST_TEST -DLV_CONF_INCLUDE_SIMPLE -I. -Istub -Ibuild/lvgl -Ibuild/cJSON -I../main \
    -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers sim.c sim_net.c sim_board.c $UI_SRCS $MSG_SRCS ../main/shopping.c ../main/wifi_store.c build/fonts.o $LIB -lm -o build/sim${SUF}_asan
  echo "built: ./build/sim${SUF}_asan (ASan + UBSan)"
fi
