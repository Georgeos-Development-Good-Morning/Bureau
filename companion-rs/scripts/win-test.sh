#!/usr/bin/env bash
# Cross-compile a package's test executables in WSL and copy them to target/win/, the folder the
# antivirus leaves alone, so they can be run on Windows (never run cargo on Windows itself).
# Usage: scripts/win-test.sh <package>      then run target\win\<package>-<test>.exe
set -euo pipefail
pkg="${1:?package name}"
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/bureau-target}"
mkdir -p target/win
cargo test -p "$pkg" --target x86_64-pc-windows-gnu --no-run --message-format=json |
  python3 -c '
import json, shutil, sys
pkg, out = sys.argv[1], "target/win"
for line in sys.stdin:
    m = json.loads(line)
    kind = m.get("target", {}).get("kind", [""])[0]
    # lib and bin unit tests, and integration tests (a bin built only to be run by them is not a test)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and (
            kind in ("lib", "test") or (kind == "bin" and m["profile"]["test"])):
        name = pkg.replace("-", "_") if kind == "lib" else m["target"]["name"]
        dest = f"{out}/{pkg}-{name}.exe"
        shutil.copy(m["executable"], dest)
        print("copied", dest)
    # the program itself, for the integration tests that start it (run them with the crate folder
    # as the working directory; they look for ../../target/win/<name>.exe)
    elif m.get("reason") == "compiler-artifact" and m.get("executable") and kind == "bin":
        dest = out + "/" + m["target"]["name"] + ".exe"
        shutil.copy(m["executable"], dest)
        print("copied", dest)
' "$pkg"
