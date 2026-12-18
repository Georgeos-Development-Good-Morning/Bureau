#!/usr/bin/env bash
# Builds Bureau-Setup-<version>.exe in WSL (never on Windows itself: cargo's build scripts are
# blocked there, and nothing here runs the installer):
#   1. the tray app (app/win-build.sh, gnu target) -> Bureau.exe + WebView2Loader.dll
#   2. the command-line program (release, gnu) -> bureau-cli.exe (cargo calls it bureau.exe; the
#      installer ships it as bureau-cli.exe because Windows file names ignore case)
#   3. makensis installer/bureau.nsi (apt install nsis)
# Output: target/installer/Bureau-Setup-<version>.exe and .sha256 (target/ is not committed).
# Usage: installer/build.sh
set -euo pipefail
cd "$(dirname "$0")/.."
base="${CARGO_TARGET_DIR:-$HOME/bureau-target-installer}"
triple=x86_64-pc-windows-gnu
command -v makensis >/dev/null || { echo "makensis not found: sudo apt install nsis" >&2; exit 1; }
# The script needs NSIS 3.09 or newer (earlier ones had installer security fixes missing).
nsis=$(makensis -VERSION | sed 's/^v//')
[ "$(printf '%s\n3.09\n' "$nsis" | sort -V | head -1)" = "3.09" ] ||
  { echo "makensis $nsis is older than 3.09" >&2; exit 1; }

version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' Cargo.toml | head -1 | tr -d '\r')
[ -n "$version" ] || { echo "no workspace version in Cargo.toml" >&2; exit 1; }

# The publisher's signing side and the test fakes (bureau-core's `testing`) never ship: refuse to
# build if a shipped program would carry either.
for manifest in Cargo.toml app/src-tauri/Cargo.toml; do
  tree=$(cargo tree --locked --manifest-path "$manifest" --target $triple -e features,normal -i bureau-core)
  if grep -q 'release-signing' <<<"$tree"; then
    echo "release-signing is on in a shipped program ($manifest)" >&2; exit 1
  fi
  if grep -q 'feature "testing"' <<<"$tree"; then
    echo "bureau-core's testing is on in a shipped program ($manifest)" >&2; exit 1
  fi
done

CARGO_TARGET_DIR="$base/app" app/win-build.sh --no-tests
CARGO_TARGET_DIR="$base/cli" cargo build --locked --release --target $triple -p bureau-cli

stage=target/installer/stage
rm -rf "$stage"
mkdir -p "$stage" target/installer
cp target/win/app/Bureau.exe "$stage/Bureau.exe"
[ -f target/win/app/WebView2Loader.dll ] && cp target/win/app/WebView2Loader.dll "$stage/"
cp "$base/cli/$triple/release/bureau.exe" "$stage/bureau-cli.exe"

makensis -V2 \
  -DVERSION="$version" -DSTAGE="$PWD/$stage" -DOUTDIR="$PWD/target/installer" \
  -DICON="$PWD/app/src-tauri/icons/icon.ico" installer/bureau.nsi
(cd target/installer && sha256sum "Bureau-Setup-$version.exe" > "Bureau-Setup-$version.exe.sha256")
ls -l target/installer
