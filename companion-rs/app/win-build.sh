#!/usr/bin/env bash
# Builds the tray app in WSL for Windows (docs/adr/0006-tauri-build.md, Path A) and copies what
# runs into companion-rs/target/win/app/, the folder the antivirus leaves alone:
#   Bureau.exe             the release build (the cargo binary is bureau-app: bureau.exe is the CLI)
#   WebView2Loader.dll     must sit beside it (the gnu build links the loader dynamically)
#   app-unit.exe, app-<test>.exe   the app's unit and integration tests; run them from that folder
# Usage: app/win-build.sh [--no-tests]      then run target\win\app\<name>.exe
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/bureau-target-app}"
triple=x86_64-pc-windows-gnu
out=../target/win/app
mkdir -p "$out"

cargo build --locked --release --target $triple
cp "$CARGO_TARGET_DIR/$triple/release/bureau-app.exe" "$out/Bureau.exe"
cp "$CARGO_TARGET_DIR/$triple/release/WebView2Loader.dll" "$out/WebView2Loader.dll"

[ "${1:-}" = "--no-tests" ] && exit 0
cargo test --locked --target $triple --no-run --message-format=json |
  python3 -c '
import json, shutil, sys
out = sys.argv[1]
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["profile"]["test"]:
        kind = m["target"]["kind"][0]
        name = "unit" if kind == "lib" else m["target"]["name"].replace("-", "_")
        if kind == "bin":
            continue  # the exe has no unit tests of its own
        dest = f"{out}/app-{name}.exe"
        shutil.copy(m["executable"], dest)
        print("copied", dest)
' "$out"
