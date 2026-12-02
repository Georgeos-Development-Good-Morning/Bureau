#!/usr/bin/env bash
# Signed OTA updates (opt-in; see docs/SECURITY.md and firmware/sdkconfig.signed).
#
#   tools/signing.sh keygen  <key.pem>                    new RSA-3072 signing key (keep it secret)
#   tools/signing.sh pubkey  <key.pem> <pub.pem>          its public half (safe to share, to verify)
#   tools/signing.sh sign    <key.pem> <in.bin> <out.bin> sign a firmware image
#   tools/signing.sh verify  <key-or-pub.pem> <image.bin> check an image's signature
#   tools/signing.sh build   <key.pem>                    build the signed profile and sign it
#                                                         (writes build-signed/bureau-signed.bin)
#
# Needs ESP-IDF's environment (. $IDF_PATH/export.sh) for espsecure and idf.py.
# The key never belongs in a repository: keygen refuses work trees and bare repos
# (*.pem is git-ignored as a second line of defence). No eFuses are
# ever touched by any of this.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"   # firmware/

espsecure() {
  if command -v espsecure >/dev/null 2>&1; then command espsecure "$@";
  elif command -v espsecure.py >/dev/null 2>&1; then command espsecure.py "$@";
  else echo "espsecure not found: run . \$IDF_PATH/export.sh first" >&2; exit 1; fi
}

cmd="${1:-}"; shift || true
case "$cmd" in
  keygen) (
    output="${1:?usage: keygen <key.pem>}"
    parent="$(dirname -- "$output")"
    key="./$(basename -- "$output")"
    mkdir -p -- "$parent"
    cd -P -- "$parent"
    parent="$(pwd -P)"
    if [ -L "$key" ] || [ -e "$key" ]; then
      echo "$parent/${key#./} already exists" >&2
      exit 1
    fi
    git_vars="$(git rev-parse --local-env-vars)" || exit 1
    if diagnostic=$(
      unset $git_vars GIT_CEILING_DIRECTORIES
      export LC_ALL=C GIT_DISCOVERY_ACROSS_FILESYSTEM=1
      git rev-parse --absolute-git-dir 2>&1
    ); then
      echo "refusing: $parent is inside a Git repository. Keep signing keys outside any repository." >&2
      exit 1
    elif [ "$diagnostic" != "fatal: not a git repository (or any of the parent directories): .git" ]; then
      echo "could not check $parent for a Git repository: $diagnostic" >&2
      exit 1
    fi

    umask 077
    temp="$(mktemp -d .bureau-signing.XXXXXXXX)"
    trap 'rm -f -- "$temp/key.pem"; rmdir -- "$temp"' EXIT
    espsecure generate_signing_key --version 2 --scheme rsa3072 "$temp/key.pem"
    chmod 600 "$temp/key.pem"
    # A no-clobber hard link publishes the completed key. macOS ln lacks -T.
    if ln --version >/dev/null 2>&1; then
      ln -T -- "$temp/key.pem" "$key"
    else
      python3 -c 'import os, sys; os.link(sys.argv[1], sys.argv[2])' "$temp/key.pem" "$key"
    fi
    echo "Back this key up somewhere safe. Boards running firmware signed with it accept"
    echo "updates over Wi-Fi only if they are signed with it too (USB flashing always works)."
    ) ;;
  pubkey)
    espsecure extract_public_key --version 2 --keyfile "${1:?key}" "${2:?pub.pem}" ;;
  sign)
    espsecure sign_data --version 2 --keyfile "${1:?key}" --output "${3:?out.bin}" "${2:?in.bin}" ;;
  verify)
    espsecure verify_signature --version 2 --keyfile "${1:?key or public key}" "${2:?image.bin}" ;;
  build)
    key="$(cd "$(dirname "${1:?usage: build <key.pem>}")" && pwd)/$(basename "$1")"
    cd "$here"
    unsigned=build-signed/unsigned
    idf.py -B "$unsigned" -D SDKCONFIG="$unsigned/sdkconfig" \
      -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.signed" set-target esp32s3 build
    espsecure sign_data --version 2 --keyfile "$key" --output "$unsigned/bureau-signed.bin" "$unsigned/bureau.bin"
    espsecure verify_signature --version 2 --keyfile "$key" "$unsigned/bureau-signed.bin"
    # Preserve the flash offsets. Keep the app and the USB flash arguments above the build tree.
    awk '
      $1 ~ /^0x[[:xdigit:]]+$/ && NF == 2 {
        if ($2 == "bureau.bin") {
          $2 = "bureau-signed.bin"
          found_app = 1
        } else {
          $2 = "unsigned/" $2
        }
      }
      { print }
      END { if (!found_app) exit 1 }
    ' "$unsigned/flash_args" > "$unsigned/flash_args_signed"
    mv "$unsigned/bureau-signed.bin" "$unsigned/flash_args_signed" build-signed/
    echo
    echo "Signed image: $here/build-signed/bureau-signed.bin"
    echo "First time on a board, over USB (use these signed flash arguments. The unsigned app aborts at boot):"
    echo "  cd $here/build-signed && esptool.py --chip esp32s3 -p PORT write_flash @flash_args_signed"
    echo "After that, over Wi-Fi: bureau update build-signed/bureau-signed.bin"
    ;;
  *)
    sed -n '2,14p' "$0"; exit 2 ;;
esac
