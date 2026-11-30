cmake_minimum_required(VERSION 3.16)
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
# The firmware version is MAJOR.MINOR.BUILD. This is MAJOR.MINOR, changed by hand when a
# release deserves it; BUILD follows the commit being built (version.cmake), so an older
# build is always a lower version and the OTA check (main/ota.c) can refuse it.
set(BUREAU_VERSION "0.2")
include(${CMAKE_CURRENT_LIST_DIR}/version.cmake)
project(bureau)
