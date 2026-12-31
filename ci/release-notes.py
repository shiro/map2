#!/usr/bin/env python3
"""Prints the CHANGELOG.md section of a version, the text of its GitHub release.

usage: release-notes.py [VERSION]

Fails if VERSION isn't the one in Cargo.toml (the wheels are named after that) or has no notes. Without VERSION, the
one in Cargo.toml is used.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def main():
    cargo = re.search(r'^version = "(.+)"$', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    version = sys.argv[1] if len(sys.argv) > 1 else cargo
    if version != cargo:
        sys.exit(f"error: the tag is {version}, but Cargo.toml has version {cargo}")

    # [preamble, heading, body, heading, body, ...]
    parts = re.split(r"^## \[(.+?)\].*\n", (ROOT / "CHANGELOG.md").read_text(), flags=re.M)
    notes = dict(zip(parts[1::2], parts[2::2])).get(version, "").strip()
    if not notes:
        sys.exit(f"error: CHANGELOG.md has no notes for {version}")
    print(notes)


if __name__ == "__main__":
    main()
