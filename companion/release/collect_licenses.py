"""Collects the licenses of the Python packages the Windows release bundles.

Run by build.ps1 with the build environment's python, after PyInstaller:

    python release/collect_licenses.py --out <folder> [--extra tray --extra art ...]

Starts from the `bureau` distribution with the given extras and follows its requirements
(markers evaluated for this machine), so build-only tools such as PyInstaller and the
dev group are left out. For each package it copies the license files the wheel ships
and writes THIRD_PARTY_LICENSES.txt, an index with name, version and license. CPython's
own LICENSE.txt is copied too. Uses `packaging`, which PyInstaller already depends on.
"""

from __future__ import annotations

import argparse
import re
import shutil
import sys
from importlib import metadata
from pathlib import Path

from packaging.requirements import Requirement
from packaging.utils import canonicalize_name

ROOT = "bureau"
LICENSE_NAME = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|AUTHORS)", re.IGNORECASE)
INDEX = "THIRD_PARTY_LICENSES.txt"
# Standard texts, fetched verbatim, for packages whose wheel ships no license file.
STANDARD = {"Apache-2.0": Path(__file__).parent / "license-texts" / "Apache-2.0.txt"}
APACHE_2 = re.compile(r"Apache.*2\.0", re.IGNORECASE)


def bundled(extras: list[str]) -> tuple[list[metadata.Distribution], list[str]]:
    """The runtime closure of bureau[extras], and requirements that are not installed."""
    found: dict[str, metadata.Distribution] = {}
    missing: list[str] = []
    seen: set[tuple[str, str]] = set()
    todo: list[tuple[str, frozenset[str]]] = [(ROOT, frozenset(extras))]
    while todo:
        name, active = todo.pop()
        key = canonicalize_name(name)
        if (key, ",".join(sorted(active))) in seen:
            continue
        seen.add((key, ",".join(sorted(active))))
        try:
            dist = metadata.distribution(name)
        except metadata.PackageNotFoundError:
            missing.append(name)
            continue
        found.setdefault(key, dist)
        for text in dist.requires or []:
            req = Requirement(text)
            envs = [{"extra": e} for e in sorted(active)] or [{"extra": ""}]
            if req.marker is None or any(req.marker.evaluate(env) for env in envs):
                todo.append((req.name, frozenset(req.extras)))
    found.pop(canonicalize_name(ROOT), None)
    return sorted(found.values(), key=lambda d: canonicalize_name(d.metadata["Name"])), missing


def license_of(dist: metadata.Distribution) -> str:
    meta = dist.metadata
    expr = meta.get("License-Expression")
    if expr:
        return expr.strip()
    text = (meta.get("License") or "").strip()
    # Some packages put the whole license text in this field; keep the first line only.
    if text and text.upper() != "UNKNOWN" and len(text.splitlines()) == 1 and len(text) <= 80:
        return text
    classifiers = [c.split("::")[-1].strip() for c in meta.get_all("Classifier") or []
                   if c.startswith("License ::")]
    if classifiers:
        return "; ".join(classifiers)
    return text.splitlines()[0][:80] if text else "not stated in the package metadata"


def license_files(dist: metadata.Distribution) -> list[Path]:
    out = []
    for f in dist.files or []:
        parts = Path(str(f)).parts
        in_info = any(p.endswith(".dist-info") for p in parts)
        if (in_info and "licenses" in parts) or LICENSE_NAME.match(parts[-1]):
            path = Path(str(dist.locate_file(f)))
            if path.is_file():
                out.append(path)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--extra", action="append", default=[])
    args = ap.parse_args()

    out: Path = args.out
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)

    dists, missing = bundled(args.extra)
    lines = [
        "Third-party software in Bureau for Windows",
        "",
        "This program bundles the Python packages below and the CPython runtime.",
        "Each package's license files are in the folder named after it. Source code for",
        "every package is on its PyPI page (https://pypi.org/project/<name>/<version>/).",
        "",
    ]
    copied = 0

    cpython = Path(sys.base_prefix) / "LICENSE.txt"
    version = ".".join(map(str, sys.version_info[:3]))
    lines += [f"CPython {version}", "  License: PSF-2.0 (with third-party notices)",
              "  Source: https://www.python.org/downloads/source/"]
    if cpython.is_file():
        dest = out / f"CPython-{version}"
        dest.mkdir()
        shutil.copy2(cpython, dest / "LICENSE.txt")
        lines.append(f"  Files: {dest.name}/LICENSE.txt")
        copied += 1
    else:
        lines.append("  Files: none found; see https://docs.python.org/3/license.html")
        print(f"warning: no {cpython}", file=sys.stderr)
    lines.append("")

    for dist in dists:
        name, ver = dist.metadata["Name"], dist.version
        files = license_files(dist)
        license = license_of(dist)
        lines += [f"{name} {ver}", f"  License: {license}",
                  f"  Source: https://pypi.org/project/{name}/{ver}/"]
        if files:
            dest = out / f"{name}-{ver}"
            dest.mkdir()
            names = []
            for src in files:
                target = dest / src.name
                n = 2
                while target.exists():  # two files with one name, e.g. licenses/LICENSE and LICENSE
                    target = dest / f"{src.stem}-{n}{src.suffix}"
                    n += 1
                shutil.copy2(src, target)
                names.append(f"{dest.name}/{target.name}")
                copied += 1
            lines.append("  Files: " + ", ".join(names))
        elif APACHE_2.search(license):
            dest = out / f"{name}-{ver}"
            dest.mkdir()
            shutil.copy2(STANDARD["Apache-2.0"], dest / "LICENSE-Apache-2.0.txt")
            lines.append(f"  Files: {dest.name}/LICENSE-Apache-2.0.txt"
                         " (standard text, the package ships none)")
            copied += 1
        else:
            lines.append("  Files: none in the package; see its PyPI page")
            print(f"warning: no license file in {name} {ver}", file=sys.stderr)
        lines.append("")

    (out / INDEX).write_text("\n".join(lines), encoding="utf-8")
    print(f"{len(dists)} packages, {copied} license files -> {out}")
    # A requirement that is not installed means this is not the environment build.ps1
    # syncs, so the index would be incomplete.
    for name in missing:
        print(f"error: required but not installed: {name}", file=sys.stderr)
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
