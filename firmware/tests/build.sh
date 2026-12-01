#!/usr/bin/env bash
# Host-side unit tests for the firmware's parsing and validation code.
# Needs gcc and git (Linux, macOS, or WSL). Run: firmware/tests/build.sh
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
# Same cJSON release as the espressif/cjson component the firmware uses (main/idf_component.yml).
[ -d build/cJSON ] || git clone -q --depth 1 --branch v1.7.18 https://github.com/DaveGamble/cJSON.git build/cJSON
SAN="-fsanitize=address,undefined -fno-sanitize-recover=all"
FLAGS="-std=gnu11 -O1 -g -Wall -Wextra -Wno-unused-parameter -I../main -Ibuild/cJSON $SAN"
gcc $FLAGS -DHUB_HOST_TEST test_hub.c ../main/hub_proto.c ../main/perf.c build/cJSON/cJSON.c -lm -o build/test_hub
# Who may install firmware, and when (main/ota_consent.c: the board's "Allow?" logic).
gcc $FLAGS -DHUB_HOST_TEST test_ota_consent.c ../main/ota_consent.c ../main/hub_proto.c build/cJSON/cJSON.c -lm \
    -o build/test_ota_consent
# Pairing, the Host check and saved Wi-Fi networks (main/pair.c, hub_proto.c, wifi_store.c).
gcc $FLAGS -DHUB_HOST_TEST -DPAIR_HOST_TEST -DWIFI_STORE_HOST_TEST test_security.c ../main/pair.c ../main/wifi_store.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_security
gcc $FLAGS test_perf.c ../main/perf.c -o build/test_perf
gcc $FLAGS test_shopping_cmd.c ../main/shopping.c -o build/test_shopping_cmd
# Home's board and the balanced grid (main/ui_layout.c: no LVGL).
gcc $FLAGS test_layout.c ../main/ui_layout.c -o build/test_layout
# Number settings read back from any firmware's saved blob (main/settings.h; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub test_settings.c -o build/test_settings
# The Open-Meteo forecast the board fetches (main/weather.c, its pure part).
gcc $FLAGS -DHUB_HOST_TEST -DWEATHER_HOST_TEST test_weather.c ../main/weather.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_weather
# What the computer's messages do to the model, sent the way the board gets them
# (main/hub_messages.c, ui_model.c: no LVGL; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_model.c ../main/ui_model.c ../main/hub_messages.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_model
# The hub session: sign-in, pauses, pairing, takeover, stale sends (main/hub_session.c), with the
# transport, pairing storage and the UI held in memory by the test.
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST -DPAIR_HOST_TEST test_session.c ../main/hub_session.c ../main/hub_messages.c \
    ../main/hub_proto.c ../main/ui_model.c ../main/pair.c build/cJSON/cJSON.c -lm -o build/test_session
# Every example message in protocol/fixtures through the board's message path (hub_messages.c).
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_fixtures.c ../main/ui_model.c ../main/hub_messages.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_fixtures
build/test_hub
build/test_ota_consent
build/test_security
build/test_perf
build/test_shopping_cmd
build/test_layout
build/test_settings
build/test_weather
build/test_model
build/test_session
build/test_fixtures
