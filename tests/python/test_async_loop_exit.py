"""A plain script (no map2.testing session) ends cleanly: map2's atexit shutdown prints nothing and the exit code is
the script's. In particular it doesn't set up the asyncio machinery of async callbacks if no async callback ever ran
(importing asyncio/concurrent.futures during interpreter shutdown fails: "can't register atexit after shutdown")."""

import os
import subprocess
import sys
import textwrap

import pytest

import map2

pytestmark = pytest.mark.timeout(30)

PRELUDE = """
import asyncio, sys, time
import map2
"""

ASYNC_CB = """
m = map2.Mapper()
async def cb(key, state):
    {body}
m.map("a", cb)
m.send("a")
time.sleep(0.5)
"""

SCRIPTS = {
    "nothing": "m = map2.Mapper()\n",
    "nothing_mapped": "m = map2.Mapper()\nm.map('a', 'b')\nm.send('a')\n",
    "async_finished": ASYNC_CB.format(body="await asyncio.sleep(0)"),
    "async_running": ASYNC_CB.format(body="await asyncio.sleep(30)"),
    "async_to_thread": ASYNC_CB.format(body="await asyncio.to_thread(time.sleep, 30)"),
}
ENDS = {"end_of_script": "", "sys_exit": "sys.exit(0)", "sys_exit_3": "sys.exit(3)"}


@pytest.mark.parametrize("end", ENDS)
@pytest.mark.parametrize("script", SCRIPTS)
def test_script_exits_cleanly(script, end):
    code = PRELUDE + SCRIPTS[script] + ENDS[end] + "\n"
    env = dict(os.environ)
    env["PYTHONPATH"] = os.path.dirname(os.path.dirname(map2.__file__))
    proc = subprocess.run(
        [sys.executable, "-c", textwrap.dedent(code)], capture_output=True, text=True, env=env, timeout=20
    )
    assert proc.returncode == (3 if end == "sys_exit_3" else 0), (proc.returncode, proc.stderr)
    assert proc.stderr == "", proc.stderr
