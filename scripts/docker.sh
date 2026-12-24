#!/usr/bin/env bash
# Bureau's Linux checks in containers, the same on any machine: Git Bash or WSL on Windows (Docker
# Desktop), Linux, macOS. Each command copies the tree into a volume, builds there and copies its
# outputs back where the native scripts put them (firmware/sim/build/sweep/, preview-en.ppm,
# renders*.sha256 after --bless, firmware/build-docker/).
#
#   scripts/docker.sh host-tests        firmware host tests + the Rust TLS handshakes (CI: firmware-host-tests)
#   scripts/docker.sh sim [ARGS]        build the simulator, then sweep.sh ARGS (e.g. --only REGEX, --bless)
#   scripts/docker.sh ui                CI's ui job: ASan build, preview image, ASan sweep, render sweep
#   scripts/docker.sh companion         cargo fmt --check (the tray app too), clippy -D warnings, test (Linux) in companion-rs
#   scripts/docker.sh firmware          idf.py build size in CI's pinned ESP-IDF 6.1.1 image (firmware/build-docker)
#   scripts/docker.sh firmware-signed   the signed-update profile, built unsigned (firmware/build-docker-signed)
#   scripts/docker.sh ci                host-tests, ui, companion, firmware: what CI runs on Linux
#   scripts/docker.sh shell             a shell in the dev image, in the volume's copy of the tree
#   scripts/docker.sh run CMD...         one command there
#   scripts/docker.sh image             (re)build the dev image only
#
# Not here: flashing (USB stays on the host: idf.py flash, with approval), the tray app and its
# Windows tests (app/win-build.sh, run the exes from Windows), anything with a device.
# The work tree, cargo's registry and target dir, ccache: volumes (bureau-work-*, bureau-cargo-*,
# bureau-idf-ccache); `docker volume rm` them to start clean.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# --- Docker -----------------------------------------------------------------------------------
# Docker Desktop on Windows doesn't put its CLI on Git Bash's or WSL's PATH unless asked; its
# credential helper (docker-credential-desktop) sits next to it and must be on PATH too.
win_docker=0
if command -v docker >/dev/null 2>&1; then
  DOCKER=docker
else
  for dir in "/c/Program Files/Docker/Docker/resources/bin" "/mnt/c/Program Files/Docker/Docker/resources/bin"; do
    if [ -x "$dir/docker.exe" ]; then DOCKER="$dir/docker.exe"; PATH="$dir:$PATH"; win_docker=1; break; fi
  done
  [ -n "${DOCKER:-}" ] || { echo "docker not found: install Docker Desktop (or Docker Engine) and start it" >&2; exit 1; }
fi
"$DOCKER" info >/dev/null 2>&1 || { echo "the Docker engine isn't running: start Docker Desktop" >&2; exit 1; }

# The path Docker is given for the bind mount, and who the container runs as.
#  Git Bash: a Windows path (C:/...); MSYS must not rewrite /src and friends into Windows paths.
#  WSL calling docker.exe: a Windows path too (\\wsl$\... or C:\...).
#  Linux/WSL with its own docker CLI: the path itself, and the caller's uid so files aren't root's.
USER_ARGS=()
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*'
    HOST_ROOT="$(pwd -W)" ;;
  *)
    if [ "$win_docker" = 1 ]; then HOST_ROOT="$(wslpath -w "$ROOT")"; else HOST_ROOT="$ROOT"; fi
    [ "$win_docker" = 1 ] || [ "$(uname -s)" = Darwin ] || USER_ARGS=(--user "$(id -u):$(id -g)") ;;
esac

TTY_ARGS=()
[ -t 0 ] && [ -t 1 ] && TTY_ARGS=(-it)

# --- Images -----------------------------------------------------------------------------------
# The dev image's tag follows its Dockerfile and the Rust toolchain, so a change to either builds
# a new one by itself.
RUST_TOOLCHAIN="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' companion-rs/rust-toolchain.toml)"
[ -n "$RUST_TOOLCHAIN" ] || { echo "no channel in companion-rs/rust-toolchain.toml" >&2; exit 1; }
DEV_IMAGE="bureau-dev:$RUST_TOOLCHAIN-$(sha256sum docker/dev.Dockerfile | cut -c1-12)"
# ESP-IDF v6.1.1, the image CI's signed-profile job and the release build read too.
IDF_IMAGE="$(tr -d '\r\n' < firmware/tools/idf-image.txt)"
[[ "$IDF_IMAGE" =~ ^espressif/idf@sha256:[0-9a-f]{64}$ ]] || { echo "firmware/tools/idf-image.txt: not a pinned image" >&2; exit 1; }

dev_image() {
  if [ "${1:-}" = force ] || ! "$DOCKER" image inspect "$DEV_IMAGE" >/dev/null 2>&1; then
    echo "building $DEV_IMAGE (once, a few minutes)..."
    "$DOCKER" build -t "$DEV_IMAGE" --build-arg RUST_TOOLCHAIN="$RUST_TOOLCHAIN" -f docker/dev.Dockerfile docker
  fi
}

# Builds run in a volume, not in the mounted tree: through Docker Desktop's mount of a Windows
# drive a firmware build or a render sweep is ~10x slower. Each command first copies the tree
# into the volume (rsync: only what changed, the same files git sees, never .git or what
# .gitignore names, so the volume's build dirs survive), runs there, then copies its outputs back.
# One volume per checkout, so worktrees don't share one.
WORK_VOLUME="bureau-work-$(printf '%s' "$HOST_ROOT" | sha256sum | cut -c1-12)"
# (app/dist is tracked: companion-rs/app/.gitignore takes it back from the top dist/ rule, which rsync can't read.)
SYNC_IN='rsync -a --delete --exclude=/.git/ --include=/companion-rs/app/dist/ --filter=":- .gitignore" /src/ /work/'

# Runs a bash script in the dev image, in /work after the copy in; /src is the repository.
dev() {
  dev_image
  "$DOCKER" run --rm --init ${TTY_ARGS[@]+"${TTY_ARGS[@]}"} ${USER_ARGS[@]+"${USER_ARGS[@]}"} \
    -v "$HOST_ROOT:/src" -v "$WORK_VOLUME:/work" -w /work \
    -v bureau-cargo-registry:/usr/local/cargo/registry \
    -v bureau-cargo-git:/usr/local/cargo/git \
    -v bureau-cargo-target:/cache/target \
    -e HOME=/tmp -e CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-auto}" \
    -e BUREAU_KEYRING_SERVICE=bureau-docker-test \
    "$DEV_IMAGE" bash -euo pipefail -c "$SYNC_IN; $1" bash "${@:2}"
}

# Runs idf.py in the ESP-IDF image in /work/firmware (after dev's copy in), with its own build
# dir. The build number is the commit's: firmware/version.cmake is given its time, since the
# volume has no .git (and an empty BUREAU_BUILD: an older run may have left one in the cache).
# Root inside; on Linux the volume's files go back to the caller's uid.
idf() {
  local build_dir=$1; shift
  local owner="" commit_time
  [ "${#USER_ARGS[@]}" -gt 0 ] && owner="$(id -u):$(id -g)"
  commit_time="$(git log -1 --format=%ct HEAD)"
  dev true
  "$DOCKER" run --rm --init ${TTY_ARGS[@]+"${TTY_ARGS[@]}"} \
    -v "$WORK_VOLUME:/work" -w /work/firmware \
    -v bureau-idf-ccache:/cache/ccache -e CCACHE_DIR=/cache/ccache \
    -e IDF_TARGET=esp32s3 -e OWNER="$owner" \
    "$IDF_IMAGE" bash -euc '
      trap "[ -z \"\$OWNER\" ] || chown -R \"\$OWNER\" /work/firmware" EXIT
      idf.py "$@"' bash -B "$build_dir" -DBUREAU_BUILD= -DBUREAU_COMMIT_TIME="$commit_time" "$@"
}

# Copies a firmware build's outputs back (images, ELF, map, flash args, sdkconfig, the project
# description) and fails if the component manager rewrote dependencies.lock, as CI does.
idf_out() {
  dev 'rsync -a --delete --prune-empty-dirs --include="*/" --include="*.bin" --include="*.elf" \
         --include="*.map" --include="flash*args" --include="project_description.json" \
         --include="sdkconfig" --exclude="*" "firmware/$1/" "/src/firmware/$1/"
       if ! cmp -s firmware/dependencies.lock /src/firmware/dependencies.lock; then
         echo "the component manager changed firmware/dependencies.lock (CI fails on that):" >&2
         diff /src/firmware/dependencies.lock firmware/dependencies.lock >&2 || true
         exit 1
       fi
       python3 -c "import json; print(\"image version\", json.load(open(\"firmware/$1/project_description.json\"))[\"project_version\"])"' "$1"
}

# Copies the simulator's outputs back: the sweep's images and logs, and renders*.sha256 (changed
# only by --bless).
SIM_OUT='mkdir -p /src/firmware/sim/build/sweep; rsync -a --delete firmware/sim/build/sweep/ /src/firmware/sim/build/sweep/
         for s in firmware/sim/renders*.sha256; do cmp -s "$s" "/src/$s" || cp "$s" "/src/$s"; done'

# --- Commands ---------------------------------------------------------------------------------
host_tests() { dev 'BUREAU_REQUIRE_CARGO=1 bash firmware/tests/build.sh'; }

sim() {
  dev 'bash firmware/sim/build.sh; rc=0; bash firmware/sim/sweep.sh "$@" || rc=$?
       '"$SIM_OUT"'
       exit $rc' "$@"
}

ui() {
  dev 'SIM_ASAN=1 bash firmware/sim/build.sh
       firmware/sim/build/sim preview-en.ppm && cp preview-en.ppm /src/
       bash firmware/sim/asan_sweep.sh
       rc=0; bash firmware/sim/sweep.sh || rc=$?
       '"$SIM_OUT"'
       exit $rc'
}

companion() {
  dev 'cd companion-rs
       cargo fmt --all --check
       cargo fmt --all --check --manifest-path app/Cargo.toml
       cargo clippy --locked --workspace --all-targets -- -D warnings
       cargo test --locked --workspace'
}

firmware() {
  idf build-docker build size
  idf_out build-docker
  echo "image: firmware/build-docker/bureau.bin"
}

firmware_signed() {
  idf build-docker-signed -D SDKCONFIG=build-docker-signed/sdkconfig \
    -D 'SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.signed' build
  idf_out build-docker-signed
  for flag in SECURE_SIGNED_APPS_NO_SECURE_BOOT SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT SECURE_SIGNED_APPS_RSA_SCHEME; do
    grep -qFx "CONFIG_${flag}=y" firmware/build-docker-signed/sdkconfig || { echo "signed profile: CONFIG_$flag is not set" >&2; exit 1; }
  done
  echo "image (unsigned): firmware/build-docker-signed/bureau.bin"
}

ci() {
  local failed=() rc
  for step in host_tests ui companion firmware; do
    echo "=== $step ==="
    # Its own shell, not `"$step" || ...`: there `set -e` is off inside the step, which then goes
    # on past a failing build and answers for its last command only.
    set +e; (set -e; "$step"); rc=$?; set -e
    [ "$rc" = 0 ] || failed+=("$step")
  done
  if [ "${#failed[@]}" -gt 0 ]; then echo "failed: ${failed[*]}" >&2; exit 1; fi
  echo "all passed: host-tests ui companion firmware"
}

cmd="${1:-}"; [ $# -gt 0 ] && shift
case "$cmd" in
  host-tests) host_tests ;;
  sim) sim "$@" ;;
  ui) ui ;;
  companion) companion ;;
  firmware) firmware ;;
  firmware-signed) firmware_signed ;;
  ci) ci ;;
  shell) TTY_ARGS=(-it); dev 'exec bash' ;;
  run) [ $# -gt 0 ] || { echo "run needs a command" >&2; exit 2; }; dev 'exec "$@"' "$@" ;;
  image) dev_image force ;;
  *) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//' >&2; exit 2 ;;
esac
