#!/usr/bin/env bash
# Host-side unit tests for the firmware's parsing and validation code.
# Needs gcc and git (Linux, macOS, or WSL). Run: firmware/tests/build.sh
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
# Same cJSON release as the espressif/cjson component the firmware uses (main/idf_component.yml).
[ -e build/cJSON ] || git clone -q --depth 1 --branch v1.7.19 https://github.com/DaveGamble/cJSON.git build/cJSON
cjson_status="$(git -C build/cJSON status --porcelain)"
if [ "$(git -C build/cJSON rev-parse HEAD)" != c859b25da02955fef659d658b8f324b5cde87be3 ] ||
   [ -n "$cjson_status" ]; then
  echo "Stale or modified build/cJSON: remove it and rerun to clone v1.7.19." >&2
  exit 1
fi
# The Mbed TLS release ESP-IDF 6.1 ships (components/mbedtls: 4.1.1), for the board's TLS identity.
M=build/mbedtls
[ -e "$M" ] || git clone -q --depth 1 --branch mbedtls-4.1.1 --recurse-submodules --shallow-submodules \
  https://github.com/Mbed-TLS/mbedtls.git "$M"
mbedtls_status="$(git -C "$M" status --porcelain --ignore-submodules=none)"
mbedtls_submodules="$(git -C "$M" submodule status --recursive)"
if [ "$(git -C "$M" rev-parse HEAD)" != 0a8fda272a5a0abef3b47c91bed37185d5a726b1 ] ||
   [ -n "$mbedtls_status" ] || grep -qE '^[-+U]' <<<"$mbedtls_submodules"; then
  echo "Stale or modified $M: remove it and rerun to clone mbedtls-4.1.1 and its submodules." >&2
  exit 1
fi
[ -f $M/build/library/libmbedx509.a ] || {
  cmake -S $M -B $M/build -DCMAKE_BUILD_TYPE=Release -DENABLE_TESTING=OFF -DENABLE_PROGRAMS=OFF >/dev/null
  cmake --build $M/build -j "$(nproc 2>/dev/null || echo 4)" >/dev/null
}
MBEDTLS_INC="-I$M/include -I$M/tf-psa-crypto/include -I$M/tf-psa-crypto/drivers/builtin/include -I$M/build/include \
  -I$M/build/tf-psa-crypto/include"
MBEDTLS_LIB="$M/build/library/libmbedx509.a $M/build/library/libtfpsacrypto.a"
# Pins written in more than one place (the ESP-IDF image, the firmware signer) are the same.
bash ../../scripts/check-pins.sh
# The build number (firmware/version.cmake): whole hours from 2026-01-01 UTC to the commit.
for c in 1767225600=0.2.0 1767229199=0.2.0 1767229200=0.2.1 1797292800=0.2.8352; do
  got="$(cmake -DBUREAU_VERSION=0.2 -DBUREAU_COMMIT_TIME="${c%=*}" -P ../version.cmake 2>&1)"
  [ "$got" = "${c#*=}" ] || { echo "version.cmake: a commit at ${c%=*} gave $got, not ${c#*=}" >&2; exit 1; }
done
SAN="-fsanitize=address,undefined -fno-sanitize-recover=all"
FLAGS="-std=gnu11 -O1 -g -Wall -Wextra -Wno-unused-parameter -I../main -Ibuild/cJSON $SAN"
# The parsers and checks (main/hub_proto.c) and the route table (main/hub_routes.c; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_hub.c ../main/hub_proto.c ../main/hub_routes.c ../main/perf.c \
    build/cJSON/cJSON.c -lm -o build/test_hub
# The route table against the handlers of each build: shopping on (the sim's sdkconfig) and off.
gcc $FLAGS -I../sim/stub test_routes.c ../main/hub_routes.c -o build/test_routes
gcc $FLAGS -Istub_noshop test_routes.c ../main/hub_routes.c -o build/test_routes_noshop
# Who may install firmware, and when (main/ota_consent.c: the board's "Allow?" logic).
gcc $FLAGS -DHUB_HOST_TEST test_ota_consent.c ../main/ota_consent.c ../main/ui_press.c ../main/hub_proto.c build/cJSON/cJSON.c -lm \
    -o build/test_ota_consent
# What POST /update decides: may the upload start, the grant's path, the image's checks (main/ota_check.c).
gcc $FLAGS -DHUB_HOST_TEST test_ota_check.c ../main/ota_check.c ../main/hub_proto.c build/cJSON/cJSON.c -lm \
    -o build/test_ota_check
# Pairing, the Host check and saved Wi-Fi networks (main/pair_book.c, hub_proto.c, wifi_store.c).
gcc $FLAGS -DHUB_HOST_TEST -DWIFI_STORE_HOST_TEST test_security.c ../main/pair_book.c ../main/wifi_store.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_security
# Which Wi-Fi network to try next, and when set-up is offered (main/wifi_plan.c).
gcc $FLAGS -DWIFI_STORE_HOST_TEST test_wifi_plan.c ../main/wifi_plan.c ../main/wifi_store.c -o build/test_wifi_plan
gcc $FLAGS test_perf.c ../main/perf.c -o build/test_perf
gcc $FLAGS -DHUB_HOST_TEST test_shopping_cmd.c ../main/shopping.c ../main/hub_proto.c build/cJSON/cJSON.c -lm \
    -o build/test_shopping_cmd
# When an edit is due in flash, and again after a failed write (main/pending_save.c).
gcc $FLAGS test_pending_save.c ../main/pending_save.c -o build/test_pending_save
# The one saver of every Pending save: coalesced writes, retries, flushes, the flush before a restart
# (main/saver.c over a clock and a task the test holds: stub_rtos/).
gcc $FLAGS -Istub_rtos test_saver.c ../main/saver.c ../main/pending_save.c -o build/test_saver
# Binding paired credentials to a certificate across interrupted writes and resets.
gcc $FLAGS -Istub_rtos test_pair_store.c ../main/pair_store.c -o build/test_pair_store
# Coalesced shopping writes and the restart check when either owner has no saver.
gcc $FLAGS -Istub_rtos -I../sim/stub test_shop_store.c ../main/settings.c ../main/save_all.c ../main/shop_store.c ../main/saver.c ../main/nvs_blob.c ../main/pending_save.c -o build/test_shop_store
# Home's board and the balanced grid (main/ui_layout.c: no LVGL).
gcc $FLAGS test_layout.c ../main/ui_layout.c -o build/test_layout
# Number settings read back from any firmware's saved blob (main/settings.h; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub test_settings.c -o build/test_settings
# The Open-Meteo forecast the board fetches (main/weather.c, its pure part).
gcc $FLAGS -DHUB_HOST_TEST -DWEATHER_HOST_TEST test_weather.c ../main/weather.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_weather
# What the computer's messages do to the model, sent the way the board gets them
# (main/hub_messages.c, ui_model.c: no LVGL; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_model.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_computer_view.c ../main/ui_text.c ../main/ui_taps.c ../main/ui_held.c ../main/ui_actions.c ../main/hub_messages.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_model
# The action ledger: every action but a light's, from the send to its answer or timeout
# (main/ui_actions.c, answered through ui_model.c: no LVGL; the clock and the send are the test's).
gcc $FLAGS -I../sim/stub test_actions.c ../main/ui_actions.c ../main/ui_text.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_taps.c ../main/ui_held.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_actions
# The words and numbers on the screen, the agents' attention rules and which view words each
# "All apps" line (main/ui_text.c, ui_agents.c: no LVGL; the model's clock is the test's).
gcc $FLAGS -I../sim/stub test_agents.c ../main/ui_text.c ../main/ui_agents.c ../main/ui_summary.c ../main/ui_agenda_view.c ../main/ui_claude_view.c ../main/ui_computer_view.c ../main/ui_internet_view.c ../main/ui_weather_view.c ../main/ui_light_view.c ../main/ui_transit_view.c ../main/ui_github_view.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_taps.c ../main/ui_held.c ../main/ui_actions.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm \
    -o build/test_agents
# The one summary per app: lights, websites, the agents tile, which "All apps" agrees with
# (main/ui_summary.c: no LVGL).
gcc $FLAGS -I../sim/stub test_summary.c ../main/ui_summary.c ../main/ui_agenda_view.c ../main/ui_claude_view.c ../main/ui_computer_view.c ../main/ui_internet_view.c ../main/ui_weather_view.c ../main/ui_light_view.c ../main/ui_text.c ../main/ui_agents.c ../main/ui_transit_view.c ../main/ui_github_view.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_taps.c ../main/ui_held.c ../main/ui_actions.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_summary
build/test_summary
# The weather view: today's entry, "Now", the sun, the texts (main/ui_weather_view.c: no LVGL).
gcc $FLAGS -I../sim/stub test_weather_view.c ../main/ui_weather_view.c ../main/ui_text.c -lm -o build/test_weather_view
build/test_weather_view
# An asked-for value awaiting the player: seek, volume, shuffle, repeat (main/ui_pending.c: no LVGL).
gcc $FLAGS test_pending.c ../main/ui_pending.c -o build/test_pending
build/test_pending
# How the computer reads: meters, rounding, tones, mood, "Last seen" (main/ui_computer_view.c: no LVGL).
gcc $FLAGS -I../sim/stub test_computer_view.c ../main/ui_computer_view.c ../main/ui_text.c -lm -o build/test_computer_view
# What a fresh waiting agent does (main/ui_alert.c: no LVGL).
gcc $FLAGS test_alert.c ../main/ui_alert.c -o build/test_alert
build/test_computer_view
# When a press on a button that came up by itself counts (main/ui_press.c).
gcc $FLAGS test_press.c ../main/ui_press.c -o build/test_press
build/test_alert
# What a finger went down on, by its id (main/ui_held.c).
gcc $FLAGS test_held.c ../main/ui_held.c -o build/test_held
build/test_held
# The top layer: its order, who closes whom, what may come by itself (main/ui_layers.c: no LVGL).
gcc $FLAGS test_layers.c ../main/ui_layers.c -o build/test_layers
build/test_press
# When the board is quiet, asleep or lit (main/ui_screen.c: no LVGL, the time is the test's).
gcc $FLAGS test_screen.c ../main/ui_screen.c -o build/test_screen
build/test_layers
# How a light reads and what a tap on it asks (main/ui_light_view.c: no LVGL; ui_text.c for the
# reasons; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub test_light_view.c ../main/ui_light_view.c ../main/ui_text.c -lm -o build/test_light_view
# How the Agents page and Standby read (main/ui_claude_view.c, ui_ambient_view.c: no LVGL; ui_text.c
# for the words; sdkconfig from the sim).
gcc $FLAGS -I../sim/stub test_claude_view.c ../main/ui_claude_view.c ../main/ui_text.c -lm -o build/test_claude_view
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_ambient_view.c ../main/ui_ambient_view.c ../main/ui_weather_view.c ../main/ui_transit_view.c ../main/ui_text.c \
    ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_ambient_view
# How metro lines and bus times read, on Transit, Home and Standby (main/ui_transit_view.c).
gcc $FLAGS -I../sim/stub test_transit_view.c ../main/ui_transit_view.c -o build/test_transit_view
# The GitHub page's totals, tiles and CI, and which repositories fail (main/ui_github_view.c).
gcc $FLAGS -I../sim/stub test_github_view.c ../main/ui_github_view.c ../main/ui_text.c -lm -o build/test_github_view
# System's Internet view (main/ui_internet_view.c).
gcc $FLAGS -I../sim/stub test_internet_view.c ../main/ui_internet_view.c ../main/ui_text.c -lm -o build/test_internet_view
# How countdowns and websites read on Agenda, Home's tile and "All apps" (main/ui_agenda_view.c).
gcc $FLAGS -I../sim/stub test_agenda_view.c ../main/ui_agenda_view.c ../main/ui_text.c -lm -o build/test_agenda_view
# How the board's own Wi-Fi reads: bars, words, weak, the address (main/ui_wifi_view.c).
gcc $FLAGS -DHUB_HOST_TEST test_wifi_view.c ../main/ui_wifi_view.c ../main/hub_proto.c build/cJSON/cJSON.c -lm -o build/test_wifi_view
# The web server's socket table: generations, deadlines, a full table (main/hub_sockets.c).
gcc $FLAGS test_sockets.c ../main/hub_sockets.c -o build/test_sockets
# The hub session: sign-in, pauses, pairing, takeover, stale sends (main/hub_session.c), with the
# transport, pairing storage and the UI held in memory by the test.
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_session.c ../main/hub_session.c ../main/hub_messages.c \
    ../main/hub_proto.c ../main/ui_text.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_taps.c ../main/ui_held.c ../main/ui_actions.c ../main/pair_book.c build/cJSON/cJSON.c -lm -o build/test_session
# Every example message in protocol/fixtures through the board's message path (hub_messages.c).
gcc $FLAGS -I../sim/stub -DHUB_HOST_TEST test_fixtures.c ../main/ui_text.c ../main/ui_model.c ../main/ui_pending.c ../main/ui_taps.c ../main/ui_held.c ../main/ui_actions.c ../main/hub_messages.c ../main/hub_proto.c \
    build/cJSON/cJSON.c -lm -o build/test_fixtures
# The board's TLS key and self-signed certificate (main/tls_identity.c), read back with mbedTLS.
gcc $FLAGS $MBEDTLS_INC -DTLS_IDENTITY_HOST_TEST test_tls_identity.c ../main/tls_identity.c $MBEDTLS_LIB \
    -o build/test_tls_identity
build/test_hub
build/test_routes
build/test_routes_noshop
build/test_ota_consent
build/test_ota_check
build/test_security
build/test_wifi_plan
build/test_perf
build/test_shopping_cmd
build/test_pending_save
build/test_saver
build/test_pair_store
build/test_shop_store
build/test_layout
build/test_settings
build/test_weather
build/test_model
build/test_actions
build/test_agents
build/test_screen
build/test_light_view
build/test_claude_view
build/test_ambient_view
build/test_transit_view
build/test_github_view
build/test_internet_view
build/test_wifi_view
build/test_agenda_view
build/test_sockets
build/test_session
build/test_fixtures
build/test_tls_identity
# Real handshakes with those identities, through the Rust companion's pinned verifier
# (companion-rs/crates/bureau-core/tests/tls_board_identities.rs). CI sets BUREAU_REQUIRE_CARGO.
if command -v cargo >/dev/null 2>&1; then
    # From companion-rs/, so rustup uses its rust-toolchain.toml.
    (ids="$PWD/build"; cd ../../companion-rs && BUREAU_TLS_IDENTITY_DIR="$ids" cargo test -q -p bureau-core --test tls_board_identities)
elif [ -n "${BUREAU_REQUIRE_CARGO:-}" ]; then
    echo "tls handshake tests: cargo is required here" >&2
    exit 1
else
    echo "tls handshake tests: skipped (no cargo); the companion-rs CI job runs them on protocol/fixtures/tls"
fi
