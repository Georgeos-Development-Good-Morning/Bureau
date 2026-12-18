#!/usr/bin/env bash
# Checks that what is pinned in more than one place is the same everywhere. Run by
# firmware/tests/build.sh (so by CI); needs no git, network or Docker.
#
#  - The ESP-IDF image: only firmware/tools/idf-image.txt names its digest; CI, the release build
#    and scripts/docker.sh read it.
#  - The firmware signer's packages: the job that holds the key has no checkout, so it can't read
#    firmware/tools/signing-requirements.txt and carries a copy (the LOCK block).
#    The app's signer (release-app-draft.yml) needs only some of them: what it names must agree.
#  - The signer's Python image, named by each workflow that signs.
set -euo pipefail
cd "$(dirname "$0")/.."
fail() { echo "check-pins: $*" >&2; exit 1; }
workflows=(.github/workflows/*.yml)

idf="$(tr -d '\r\n' < firmware/tools/idf-image.txt)"
[[ "$idf" =~ ^espressif/idf@sha256:[0-9a-f]{64}$ ]] || fail "firmware/tools/idf-image.txt is not one pinned ESP-IDF image"
if grep -nE 'espressif/idf(:|@sha256:[0-9a-f]{8})' "${workflows[@]}" scripts/docker.sh docker/*.Dockerfile; then
  fail "the ESP-IDF image belongs in firmware/tools/idf-image.txt alone"
fi

# Package lines only: every one must carry its hash.
packages() { sed 's/\r$//; s/^ *//' | grep -vE '^(#|$)' || true; }
want="$(packages < firmware/tools/signing-requirements.txt)"
[ -n "$want" ] || fail "firmware/tools/signing-requirements.txt is empty"
if grep -vE '^[A-Za-z0-9_.-]+==[^ ]+ --hash=sha256:[0-9a-f]{64}$' <<<"$want"; then
  fail "firmware/tools/signing-requirements.txt: a package without its hash"
fi
copies=0
images=()
for w in "${workflows[@]}"; do
  locks="$(grep -c "<<'LOCK'" "$w" || true)"
  image="$(sed -nE 's/\r$//; s/^ *SIGNER_IMAGE: *(.*)$/\1/p' "$w")"
  if [ "$locks" = 0 ]; then
    [ -z "$image" ] || fail "$w has a signer image but no LOCK block"
    continue
  fi
  [ "$locks" = 1 ] || fail "$w has $locks LOCK blocks, expected one"
  [[ "$image" =~ ^python@sha256:[0-9a-f]{64}$ ]] || fail "$w: the signer's image is not pinned: $image"
  images+=("$image")
  got="$(sed 's/\r$//' "$w" | sed -n "/<<'LOCK'/,/^ *LOCK\$/p" | sed '1d;$d' | packages)"
  if [ "$w" = .github/workflows/release-app-draft.yml ]; then
    [ -n "$got" ] || fail "$w: an empty LOCK block"
    if grep -vxFf <(echo "$want") <<<"$got"; then
      fail "$w: a signer's package that is not firmware/tools/signing-requirements.txt's"
    fi
  elif [ "$got" != "$want" ]; then
    diff <(echo "$want") <(echo "$got") >&2 || true
    fail "$w: the signer's packages differ from firmware/tools/signing-requirements.txt"
  fi
  copies=$((copies + 1))
done
[ "$copies" -gt 0 ] || fail "no workflow carries the signer's LOCK block: is this check still needed?"
[ "$(printf '%s\n' "${images[@]}" | sort -u | wc -l)" -eq 1 ] || fail "the workflows sign in different images: ${images[*]}"
echo "pins agree: the ESP-IDF image; the signer's image and packages in $copies workflow(s)"
