"""Every ```python code block in the docs runs against the real API.

Each block from docs/src/content/docs (the current 3.x pages; the frozen 2.x archive and the
unversioned release notes are skipped) is executed on its own inside a map2.testing session with these
fake devices plugged in:

- "My Keyboard" at /dev/input/by-id/my-keyboard (kind keyboard, vendor 0x046d, product 0xc31c)
- "My Mouse" at /dev/input/by-id/my-mouse (kind mouse)
- "My Gamepad" at /dev/input/by-id/my-gamepad (kind joystick)

map2.wait() returns at once in a testing session, and map2.exit() is allowed. Blocks written as ```py
(fragments, shell sessions, code that needs a real desktop) are not run.
"""

import logging
import pathlib
import re
import textwrap

import pytest

from map2 import testing as t

DOCS = pathlib.Path(__file__).resolve().parents[2] / "docs" / "src" / "content" / "docs"
SKIP_DIRS = {"2.x", "releases"}

FENCE = re.compile(r"^(?P<indent>[ \t]*)(?P<fence>`{3,}|~{3,})(?P<info>[^\n]*)$")


def iter_blocks(path: pathlib.Path):
    """Yields (line number, code) for every ```python block of a Markdown/MDX page."""
    lines = path.read_text().splitlines()
    i = 0
    while i < len(lines):
        m = FENCE.match(lines[i])
        if not m:
            i += 1
            continue
        fence, info, indent = m["fence"], m["info"].strip(), m["indent"]
        start = i + 1
        j = start
        while j < len(lines) and not (lines[j].strip().startswith(fence) and lines[j].strip().strip(fence[0]) == ""):
            j += 1
        if info.split(" ", 1)[0] == "python":
            body = [ln[len(indent):] if ln.startswith(indent) else ln for ln in lines[start:j]]
            yield start, textwrap.dedent("\n".join(body))
        i = j + 1


def collect():
    if not DOCS.is_dir():
        return []
    out = []
    for path in sorted(DOCS.rglob("*.md*")):
        rel = path.relative_to(DOCS)
        if rel.parts[0] in SKIP_DIRS:
            continue
        for line, code in iter_blocks(path):
            out.append(pytest.param(path, line, code, id=f"{rel}:{line}"))
    return out


BLOCKS = collect()


def test_docs_have_runnable_examples():
    assert len(BLOCKS) > 50, "expected the docs to contain many runnable ```python blocks"


@pytest.mark.parametrize("path, line, code", BLOCKS)
def test_docs_example_runs(path, line, code, capsys):
    t.add_device("My Keyboard", path="/dev/input/by-id/my-keyboard", kind="keyboard", vendor=0x046D, product=0xC31C)
    t.add_device("My Mouse", path="/dev/input/by-id/my-mouse", kind="mouse")
    t.add_device("My Gamepad", path="/dev/input/by-id/my-gamepad", kind="joystick")
    compiled = compile(code, f"{path}:{line}", "exec")
    logger = logging.getLogger("map2")
    level = logger.level
    try:
        exec(compiled, {"__name__": "__main__"})
    except SystemExit:
        pass
    finally:
        logger.setLevel(level)
    t.settle()
