# Board files: board.c is shared, plus one expander file per board (Kconfig: BUREAU_BOARD).
# board_43b.c drives the CH422G, which the 4.3B and the 7 inch share; board_43c.c the 4.3C.
set(board_srcs "board.c" "board_logic.c")
set(board_requires esp_driver_sdmmc sdmmc)
if(CONFIG_BUREAU_BOARD_43C)
    list(APPEND board_srcs "board_43c.c" "board_audio_43c.c")
    list(APPEND board_requires esp_driver_i2s esp_codec_dev)
else()
    list(APPEND board_srcs "board_43b.c")
endif()

idf_component_register(
    SRCS "main.c" ${board_srcs} "display.c" "net.c" "hub_server.c" "ui.c" "ui_theme.c" "ui_comp.c" "ui_nav.c" "ui_home.c" "ui_system.c" "ui_music.c" "ui_shortcuts.c" "ui_lights.c" "ui_shopping.c" "ui_transit.c" "ui_agenda.c" "ui_github.c" "ui_claude.c" "ui_settings.c" "ui_ambient.c" "settings.c" "shopping.c" "shopping_web.c" "weather.c" "ota.c" "lv_mem_psram.c" "wifi_store.c" "pair.c" "ui_setup.c" "ui_layout.c" "ui_sound.c" "ui_selftest.c"
    INCLUDE_DIRS "."
    EMBED_FILES "fonts/Inter-Medium.ttf" "fonts/Inter-SemiBold.ttf"
    EMBED_TXTFILES "web/shopping.html"
    REQUIRES esp_lcd esp_driver_i2c esp_driver_gpio esp_wifi esp_netif esp_event nvs_flash
             esp_http_server esp_http_client mbedtls json esp_timer app_update esp_app_format
             ${board_requires}
)

# LVGL calls lv_malloc_core() & co. from lv_mem_psram.c; nothing in main refers
# to them, so make the linker keep that object.
target_link_libraries(${COMPONENT_LIB} INTERFACE "-u lv_malloc_core")
