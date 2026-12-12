#!/usr/bin/env bash
# Builds a desktop preview of the firmware UI against real LVGL 9.2.2.
# Needs gcc and git. Runs on Linux and on WSL on Windows; not on macOS yet
# (its ld cannot embed the fonts with -b binary, see below).
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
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
FLAGS="-O1 -DWIFI_STORE_HOST_TEST -DLV_CONF_INCLUDE_SIMPLE -I. -Istub -Ibuild/lvgl -Ibuild/cJSON -I../main"
# Again whenever lv_conf.h changes (a feature switched on needs its sources compiled in).
if [ ! -f build/liblvgl.a ] || [ lv_conf.h -nt build/liblvgl.a ]; then
  echo "compiling LVGL (once, ~1 min)..."
  rm -f build/liblvgl.a
  (cd build && rm -rf obj && mkdir -p obj && cd obj && \
    for f in $(find ../lvgl/src -name '*.c'); do gcc $FLAGS -I../.. -I../../stub -I../lvgl -w -c "$f" -o "$(echo "$f" | tr '/.' '__').o"; done && \
    ar rcs ../liblvgl.a *.o)
fi
# Embed the fonts the same way ESP-IDF's EMBED_FILES does.
(cd ../main/fonts && ld -r -b binary -o ../../sim/build/fonts.o Inter-Medium.ttf Inter-SemiBold.ttf 2>/dev/null) || {
  echo "ld -b binary not available (macOS): use Linux or WSL for now"; exit 1; }
UI_SRCS="../main/ui.c ../main/ui_model.c ../main/ui_theme.c ../main/ui_comp.c ../main/ui_nav.c ../main/ui_home.c ../main/ui_system.c
  ../main/ui_music.c ../main/ui_shortcuts.c ../main/ui_lights.c ../main/ui_shopping.c ../main/ui_transit.c
  ../main/ui_agenda.c ../main/ui_github.c ../main/ui_claude.c ../main/ui_settings.c ../main/ui_ambient.c ../main/ui_setup.c ../main/ui_layout.c
  ../main/ui_sound.c ../main/ui_selftest.c ../main/ui_weather.c ../main/ota_consent.c ../main/ui_taps.c ../main/ui_light_view.c ../main/ui_claude_view.c ../main/ui_ambient_view.c ../main/ui_actions.c ../main/ui_text.c ../main/ui_agents.c ../main/ui_screen.c"
# What the computer sends goes through the board's own parsers and message table.
MSG_SRCS="../main/hub_messages.c ../main/hub_proto.c build/cJSON/cJSON.c"
gcc $FLAGS -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers sim.c sim_net.c sim_board.c $UI_SRCS $MSG_SRCS ../main/shopping.c ../main/wifi_store.c build/fonts.o build/liblvgl.a -lm -o build/sim
gcc -Wall -I../main test_shopping.c ../main/shopping.c -o build/test_shopping && build/test_shopping
echo "built: ./build/sim preview.ppm [en|fr] [state] [tab|apps]"
# SIM_ASAN=1: also build build/sim_asan with AddressSanitizer + UBSan (the UI sources only).
if [ "${SIM_ASAN:-0}" = 1 ]; then
  gcc -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer -DWIFI_STORE_HOST_TEST -DLV_CONF_INCLUDE_SIMPLE -I. -Istub -Ibuild/lvgl -Ibuild/cJSON -I../main \
    -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers sim.c sim_net.c sim_board.c $UI_SRCS $MSG_SRCS ../main/shopping.c ../main/wifi_store.c build/fonts.o build/liblvgl.a -lm -o build/sim_asan
  echo "built: ./build/sim_asan (ASan + UBSan)"
fi
