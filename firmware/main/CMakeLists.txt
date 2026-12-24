# Waveshare ESP32-S3-Touch-LCD-7: board.c (bus, panel, touch, SD) and board_7.c (CH422G expander).
set(board_srcs "board.c" "board_7.c")
set(board_requires esp_driver_sdmmc sdmmc)

idf_component_register(
    SRCS "main.c" ${board_srcs} "display.c" "net.c" "hub_server.c" "hub_routes.c" "hub_session.c" "hub_sockets.c" "hub_proto.c" "hub_messages.c" "ui.c" "ui_model.c" "ui_taps.c" "ui_light_view.c" "ui_claude_view.c" "ui_ambient_view.c" "ui_transit_view.c" "ui_github_view.c" "ui_internet_view.c" "ui_wifi_view.c" "ui_agenda_view.c" "ui_actions.c" "ui_text.c" "ui_agents.c" "ui_pending.c" "ui_summary.c" "ui_weather_view.c" "ui_screen.c" "ui_layers.c" "ui_computer_view.c" "ui_overlays.c" "ui_press.c" "ui_held.c" "ui_alert.c" "ui_theme.c" "ui_comp.c" "ui_nav.c" "ui_home.c" "ui_system.c" "ui_internet.c" "ui_needs_you.c" "ui_music.c" "ui_shortcuts.c" "ui_lights.c" "ui_shopping.c" "ui_transit.c" "ui_agenda.c" "ui_github.c" "ui_claude.c" "ui_weather.c" "ui_settings.c" "ui_ambient.c" "settings.c" "shopping.c" "shopping_web.c" "shop_store.c" "nvs_blob.c" "pending_save.c" "saver.c" "save_all.c" "weather.c" "ota.c" "lv_mem_psram.c" "wifi_store.c" "wifi_plan.c" "pair.c" "pair_store.c" "pair_book.c" "ui_setup.c" "ui_layout.c" "ui_sound.c" "ui_selftest.c" "perf.c" "diag.c" "debug_web.c" "ota_consent.c" "ota_check.c" "ota_ask.c" "tls_identity.c"
    INCLUDE_DIRS "."
    EMBED_FILES "fonts/Inter-Medium.ttf" "fonts/Inter-SemiBold.ttf"
    EMBED_TXTFILES "web/shopping.html"
    REQUIRES esp_lcd esp_driver_i2c esp_driver_gpio esp_wifi esp_netif esp_event nvs_flash
             esp_http_server esp_https_server esp_http_client mbedtls cjson esp_timer app_update esp_app_format
             ${board_requires}
)

# LVGL calls lv_malloc_core() & co. from lv_mem_psram.c; nothing in main refers
# to them, so make the linker keep that object.
target_link_libraries(${COMPONENT_LIB} INTERFACE "-u lv_malloc_core")
