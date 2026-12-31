"""Without XKB data on the system, creating a node raises instead of crashing the process."""

import os
import subprocess
import sys

SCRIPT = """
import map2

try:
    map2.Mapper()
except ValueError as e:
    print(e)
"""


def test_missing_xkb_data_raises(tmp_path):
    missing = str(tmp_path / "missing")
    env = {k: v for k, v in os.environ.items() if not k.startswith("XKB_")}
    env |= {name: missing for name in ("HOME", "XDG_CONFIG_HOME", "XKB_CONFIG_ROOT", "XKB_CONFIG_EXTRA_PATH")}
    result = subprocess.run([sys.executable, "-c", SCRIPT], env=env, capture_output=True, text=True, timeout=60)
    assert result.returncode == 0, result.stderr
    # newer versions of libxkbcommon fall back to the directory they were built with
    assert result.stdout == "" or "no XKB keyboard data found" in result.stdout
