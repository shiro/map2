#!/usr/bin/env python3
"""Writes dist/aur/PKGBUILD for the wheels in ./wheels.

usage: generate-pkgbuild.py VERSION [PKGREL]
"""

import hashlib
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
WHEELS = pathlib.Path("wheels")
OUT = pathlib.Path("dist/aur/PKGBUILD")


def find_wheel(version, arch):
    wheels = sorted(WHEELS.glob(f"map2-{version}-cp310-abi3-*_{arch}.whl"))
    if len(wheels) != 1:
        sys.exit(f"error: expected one {arch} wheel for {version} in {WHEELS}/, found {[w.name for w in wheels]}")
    return wheels[0]


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit("usage: generate-pkgbuild.py VERSION [PKGREL]")
    version = sys.argv[1]
    values = {"@VERSION@": version, "@PKGREL@": sys.argv[2] if len(sys.argv) == 3 else "1"}
    for arch in ("x86_64", "i686", "aarch64"):
        wheel = find_wheel(version, arch)
        values[f"@WHEEL_{arch}@"] = wheel.name
        values[f"@SHA256_{arch}@"] = hashlib.sha256(wheel.read_bytes()).hexdigest()

    text = (ROOT / "ci/templates/PKGBUILD").read_text()
    for placeholder, value in values.items():
        if placeholder not in text:
            sys.exit(f"error: ci/templates/PKGBUILD has no {placeholder}")
        text = text.replace(placeholder, value)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(text)
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
