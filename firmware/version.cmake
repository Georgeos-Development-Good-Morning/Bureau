# The firmware's version, MAJOR.MINOR.BUILD: sets PROJECT_VER. The OTA check compares it
# (main/ota.c: an image older than the running firmware is refused unless forced) and
# hello / diag / Settings > About report it.
#
# MAJOR.MINOR is BUREAU_VERSION, set by hand in CMakeLists.txt. BUILD is nobody's to
# remember: the whole hours from 2026-01-01 00:00 UTC to the commit timestamp. Commits in
# the same hour get equal versions, and timestamps need not follow commit ancestry. A
# shallow clone gives the same number as a full one. Firmware up to
# 0.2.1 takes at most 5 digits per part (hub_proto.c: version_parse): good until 2037.
#
# -DBUREAU_BUILD=N sets BUILD by hand for a test, a source archive, or a release that needs
# a strictly newer version. For a release, choose a number that makes MAJOR.MINOR.BUILD
# greater than every published firmware version. The override stays cached until removed (-UBUREAU_BUILD).
#
# -DBUREAU_COMMIT_TIME=SECONDS (git log -1 --format=%ct) is for a build that has no git checkout
# (scripts/docker.sh), so that the sum stays in this file alone.
#
# As a script it prints the version: cmake -DBUREAU_VERSION=0.2 -P version.cmake
set(BUREAU_EPOCH 1767225600)  # 2026-01-01T00:00:00Z

if(NOT BUREAU_VERSION MATCHES "^[0-9]+\\.[0-9]+$")
  message(FATAL_ERROR "BUREAU_VERSION must be MAJOR.MINOR, got \"${BUREAU_VERSION}\"")
endif()

if(DEFINED BUREAU_BUILD AND NOT BUREAU_BUILD STREQUAL "")
  set(bureau_build "${BUREAU_BUILD}")
  set(bureau_build_from "-DBUREAU_BUILD")
elseif(DEFINED BUREAU_COMMIT_TIME)
  if(NOT BUREAU_COMMIT_TIME MATCHES "^[0-9]+$")
    message(FATAL_ERROR "BUREAU_COMMIT_TIME must be seconds since 1970, got \"${BUREAU_COMMIT_TIME}\"")
  endif()
  math(EXPR bureau_build "(${BUREAU_COMMIT_TIME} - ${BUREAU_EPOCH}) / 3600")
  set(bureau_build_from "-DBUREAU_COMMIT_TIME")
elseif(NOT EXISTS "${CMAKE_CURRENT_LIST_DIR}/../.git")
  # A source archive: no commit to date it by. Lower than every dated build, so a board
  # running one refuses this image unless forced.
  message(WARNING "No git checkout here: the firmware's build number is 0. "
                  "Pass -DBUREAU_BUILD=N to give it one.")
  set(bureau_build 0)
  set(bureau_build_from "no git checkout")
else()
  find_program(BUREAU_GIT git)
  execute_process(COMMAND "${BUREAU_GIT}" log -1 --format=%ct HEAD
                  WORKING_DIRECTORY "${CMAKE_CURRENT_LIST_DIR}"
                  OUTPUT_VARIABLE bureau_commit_time OUTPUT_STRIP_TRAILING_WHITESPACE
                  ERROR_VARIABLE bureau_git_error ERROR_STRIP_TRAILING_WHITESPACE
                  RESULT_VARIABLE bureau_git_failed)
  if(bureau_git_failed OR NOT bureau_commit_time MATCHES "^[0-9]+$")
    # Never guess: an image with a made-up build number would look older or newer than it is.
    message(FATAL_ERROR "Can't read the commit's date for the firmware version "
                        "(git: ${bureau_git_failed} ${bureau_git_error}). "
                        "Fix git here (safe.directory?) or pass -DBUREAU_BUILD=N.")
  endif()
  math(EXPR bureau_build "(${bureau_commit_time} - ${BUREAU_EPOCH}) / 3600")
  set(bureau_build_from "the commit's date")
  # A new commit is a new version: configure again when HEAD moves.
  execute_process(COMMAND "${BUREAU_GIT}" rev-parse --git-path logs/HEAD
                  WORKING_DIRECTORY "${CMAKE_CURRENT_LIST_DIR}"
                  OUTPUT_VARIABLE bureau_head_log OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
  get_filename_component(bureau_head_log "${bureau_head_log}" ABSOLUTE BASE_DIR "${CMAKE_CURRENT_LIST_DIR}")
  if(EXISTS "${bureau_head_log}" AND NOT CMAKE_SCRIPT_MODE_FILE)
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${bureau_head_log}")
  endif()
endif()

if(NOT bureau_build MATCHES "^[0-9]+$" OR bureau_build GREATER 99999)
  message(FATAL_ERROR "The firmware's build number must be 0 to 99999, got \"${bureau_build}\" "
                      "(from ${bureau_build_from}).")
endif()

set(PROJECT_VER "${BUREAU_VERSION}.${bureau_build}")
if(CMAKE_SCRIPT_MODE_FILE)
  message("${PROJECT_VER}")
else()
  message(STATUS "Bureau firmware ${PROJECT_VER} (build number from ${bureau_build_from})")
endif()
