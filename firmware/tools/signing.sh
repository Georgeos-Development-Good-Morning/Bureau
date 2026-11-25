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
# The key never belongs in a repository: keygen refuses any path inside a git
# work tree (*.pem is git-ignored as a second line of defence). No eFuses are
# ever touched by any of this.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"   # firmware/

espsecure() {
  if command -v espsecure >/dev/null 2>&1; then command espsecure "$@";
  elif command -v espsecure.py >/dev/null 2>&1; then command espsecure.py "$@";
  else echo "espsecure not found: run . \$IDF_PATH/export.sh first" >&2; exit 1; fi
}

inside_a_repo() {
  git -C "$(cd "$(dirname "$1")" && pwd)" rev-parse --is-inside-work-tree >/dev/null 2>&1
}

cmd="${1:-}"; shift || true
case "$cmd" in
  keygen)
    key="${1:?usage: keygen <key.pem>}"
    [ -e "$key" ] && { echo "$key already exists; not overwriting a signing key" >&2; exit 1; }
    mkdir -p "$(dirname "$key")"
    if inside_a_repo "$key"; then
      echo "refusing: $key is inside a git work tree. Keep signing keys outside any repository." >&2; exit 1
    fi
    (umask 077; espsecure generate_signing_key --version 2 --scheme rsa3072 "$key")
    chmod 600 "$key"
    echo "Back this key up somewhere safe. Boards running firmware signed with it accept"
    echo "updates over Wi-Fi only if they are signed with it too (USB flashing always works)."
    ;;
  pubkey)
    espsecure extract_public_key --version 2 --keyfile "${1:?key}" "${2:?pub.pem}" ;;
  sign)
    espsecure sign_data --version 2 --keyfile "${1:?key}" --output "${3:?out.bin}" "${2:?in.bin}" ;;
  verify)
    espsecure verify_signature --version 2 --keyfile "${1:?key or public key}" "${2:?image.bin}" ;;
  build)
    key="$(cd "$(dirname "${1:?usage: build <key.pem>}")" && pwd)/$(basename "$1")"
    cd "$here"
    idf.py -B build-signed -D SDKCONFIG=build-signed/sdkconfig \
      -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.signed" set-target esp32s3 build
    espsecure sign_data --version 2 --keyfile "$key" --output build-signed/bureau-signed.bin build-signed/bureau.bin
    espsecure verify_signature --version 2 --keyfile "$key" build-signed/bureau-signed.bin
    # The same flash layout as `idf.py flash`, with the signed app in place of the unsigned one.
    sed 's#bureau\.bin$#bureau-signed.bin#' build-signed/flash_args > build-signed/flash_args_signed
    echo
    echo "Signed image: $here/build-signed/bureau-signed.bin"
    echo "First time on a board, over USB (never 'idf.py flash' here: it writes the unsigned app,"
    echo "and a board running an unsigned build of this profile refuses every update over Wi-Fi):"
    echo "  cd $here/build-signed && esptool.py --chip esp32s3 -p PORT write_flash @flash_args_signed"
    echo "After that, over Wi-Fi: bureau update build-signed/bureau-signed.bin"
    ;;
  *)
    sed -n '2,14p' "$0"; exit 2 ;;
esac
