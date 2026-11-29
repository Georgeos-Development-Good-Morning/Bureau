cmake_minimum_required(VERSION 3.16)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
# The one firmware version: the OTA check compares it (firmware/main/ota.c) and hello/diag
# report it (hub_server.c, via esp_app_get_description()). Bump it on EVERY release. The OTA
# check refuses only images with a LOWER version, so an old build that still says this
# version is accepted (docs/SECURITY.md, "Older firmware"). Pinned: IDF would otherwise take
# it from git, which doesn't order.
set(PROJECT_VER "0.2.1")
project(bureau)
