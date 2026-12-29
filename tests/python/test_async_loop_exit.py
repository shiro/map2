"""A plain script (no map2.testing session) ends cleanly: map2's atexit shutdown prints nothing and the exit code is
the script's. In particular it doesn't set up the asyncio machinery of async callbacks if no async callback ever ran
(importing asyncio/concurrent.futures during interpreter shutdown fails: "can't register atexit after shutdown")."""

import os
import subprocess
import sys
import textwrap

import pytest

import map2
from waiting import LIMIT

pytestmark = pytest.mark.timeout(300)

PRELUDE = """
import asyncio, sys, threading, time
import map2
"""

ASYNC_CB = """
m = map2.Mapper()
reached = threading.Event()
async def cb():
    {body}
m.map("a down", cb)
m.send("a")
reached.wait()
"""

SCRIPTS = {
    "nothing": "m = map2.Mapper()\n",
    "nothing_mapped": "m = map2.Mapper()\nm.map('a', 'b')\nm.send('a')\n",
    "async_finished": ASYNC_CB.format(body="await asyncio.sleep(0); reached.set()"),
    "async_running": ASYNC_CB.format(body="reached.set(); await asyncio.sleep(3600)"),
    "async_to_thread": ASYNC_CB.format(body="await asyncio.to_thread(lambda: (reached.set(), time.sleep(3600)))"),
}
ENDS = {"end_of_script": "", "sys_exit": "sys.exit(0)", "sys_exit_3": "sys.exit(3)"}


@pytest.mark.parametrize("end", ENDS)
@pytest.mark.parametrize("script", SCRIPTS)
def test_script_exits_cleanly(script, end):
    code = PRELUDE + SCRIPTS[script] + ENDS[end] + "\n"
    env = dict(os.environ)
    env["PYTHONPATH"] = os.path.dirname(os.path.dirname(map2.__file__))
    proc = subprocess.run(
        [sys.executable, "-c", textwrap.dedent(code)], capture_output=True, text=True, env=env, timeout=LIMIT
    )
    assert proc.returncode == (3 if end == "sys_exit_3" else 0), (proc.returncode, proc.stderr)
    assert proc.stderr == "", proc.stderr


@pytest.mark.parametrize("callback", ["cb", "Callable()", "partial(Callable())", "Property()", "Partial()"])
def test_first_async_callback_after_the_main_thread_ended(callback):
    """Other threads can keep a script running. Importing asyncio fails by then, so map() does it."""
    code = """
import threading, warnings, map2
from functools import partial
# from Python 3.13 on, calling Partial() warns by itself
warnings.filterwarnings("ignore", "functools.partial will be a method descriptor", FutureWarning)
m = map2.Mapper()
called = threading.Event()
async def cb(*args):
    print("called", flush=True)
    called.set()
class Callable:
    async def __call__(self):
        await cb()
class Property:
    __call__ = property(lambda self: cb)
class Partial:
    __call__ = partial(cb)
m.map("a down", CALLBACK)
def later():
    threading.main_thread().join()
    m.send("a")
    called.wait(20)
threading.Thread(target=later).start()
""".replace("CALLBACK", callback)
    proc = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, timeout=LIMIT)
    assert (proc.stdout, proc.stderr) == ("called\n", ""), proc
