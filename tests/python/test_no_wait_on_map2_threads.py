"""Nothing waits for map2 on a thread map2 owns, also outside callbacks.

User code can run on a map2 thread outside any callback: a value a callback returned is finalized after it
returned, the cyclic GC runs finalizers on whichever thread allocates. Such code must not wait for map2 (settle(),
map2.wait() and sync() raise RuntimeError, close() doesn't wait). Waits on the user's threads stay interruptible by Ctrl+C, and a
callback that blocks on its own is reported.
"""

import re
import subprocess
import sys
import textwrap
import threading
import time
import weakref

import pytest

import map2
from map2 import testing as t
from waiting import LIMIT, Waits, eventually

pytestmark = pytest.mark.timeout(300)


def finalizer_probe(call):
    """A class whose __del__ runs `call()` and records the result (or exception) and how often it waited."""
    out = {}

    class Probe:
        def __del__(self):
            with Waits() as waits:
                try:
                    out["res"] = call()
                except BaseException as e:  # noqa: BLE001
                    out["res"] = e
            out["waits"] = waits.count

    return Probe, out


def run_script(script, timeout=LIMIT):
    proc = subprocess.run([sys.executable, "-c", textwrap.dedent(script)], capture_output=True, text=True, timeout=timeout)
    return proc.stdout.split()


# --- values returned by user code are finalized on map2 threads -------------------------------------------------


def test_on_connect_return_value_finalizer_settle_raises_without_waiting():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    reader = map2.Reader(filter={"name": "Finalizer Keyboard"})
    reader.on_connect(lambda dev: Probe())
    t.add_device("Finalizer Keyboard")
    eventually(lambda: "waits" in out)
    assert out["waits"] == 0 and isinstance(out["res"], RuntimeError), out


def test_on_connect_return_value_finalizer_close_returns_without_waiting():
    holder = {}
    Probe, out = finalizer_probe(lambda: holder["r"].close())
    reader = map2.Reader(filter={"name": "Finalizer Keyboard 2"})
    holder["r"] = reader
    reader.on_connect(lambda dev: Probe())
    t.add_device("Finalizer Keyboard 2")
    eventually(lambda: "waits" in out)
    assert out["waits"] == 0 and out["res"] is None, out
    t.settle()
    assert reader.closed


def test_on_shutdown_hook_return_value_finalizer_settle_raises_without_waiting():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    map2.on_shutdown(lambda: Probe())
    m = map2.Mapper()
    m.map("a", lambda key, state: map2.shutdown() if state == "down" else None)
    t.push(m, "+a")
    eventually(lambda: "waits" in out)
    assert out["waits"] == 0 and isinstance(out["res"], RuntimeError), out


@pytest.mark.map2_session(errors="default")
def test_on_error_handler_return_value_finalizer_settle_raises_without_waiting():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    map2.on_error(lambda exc, ctx: Probe())
    try:
        m = map2.Mapper()
        m.map("a", lambda key, state: 1 / 0)
        t.push(m, "+a")
        eventually(lambda: "waits" in out)
        assert out["waits"] == 0 and isinstance(out["res"], RuntimeError), out
    finally:
        map2.on_error(None)


def test_on_shutdown_hook_return_value_finalizer_calling_wait_does_not_hang_shutdown():
    out = run_script(
        """
        import os, time, map2
        res = []
        class Probe:
            def __del__(self):
                try:
                    map2.wait()
                    res.append("returned")
                except RuntimeError:
                    res.append("RuntimeError")
        map2.on_shutdown(lambda: Probe())
        m = map2.Mapper()
        m.map("a", lambda key, state: map2.shutdown() if state == "down" else None)
        m.send("a")
        deadline = time.monotonic() + 30
        def names():
            out = []
            for t in os.listdir("/proc/self/task"):
                try:
                    out.append(open(f"/proc/self/task/{t}/comm").read().strip())
                except FileNotFoundError:
                    pass  # the thread ended meanwhile
            return out
        while (not res or "map2-shutdown" in names()) and time.monotonic() < deadline:
            time.sleep(0.01)
        print(res[0] if res else "none", "map2-shutdown" in names(), flush=True)
        os._exit(0)
        """
    )
    assert out == ["RuntimeError", "False"], out


# --- other user code map2 threads run outside callbacks -------------------------------------------------------


def test_weakref_callback_run_by_the_shutdown_thread_never_waits():
    """An open Reader is kept alive by map2; a shutdown started from a callback releases it on the map2-shutdown
    thread, outside any callback, which runs weakref callbacks (and __del__ of whatever only the Reader kept
    alive) there. The same goes for finalizers the cyclic GC or a deferred decref runs on any map2 thread."""
    seen = []

    def on_collect(_ref):
        for name, call in (
            ("settle", lambda: t.settle(timeout=4000)),
            ("wait", lambda: map2.wait(timeout=4000)),
            ("sync", lambda: m.sync(timeout=4000)),
            ("close", lambda: other.close()),
        ):
            with Waits() as waits:
                try:
                    res = call()
                except BaseException as e:  # noqa: BLE001
                    res = e
            seen.append((name, res, waits.count, threading.current_thread() is threading.main_thread()))

    m = map2.Mapper()
    other = map2.Reader(filter={"name": "Other Keyboard"})
    ref = weakref.ref(map2.Reader(filter={"name": "Weak Keyboard"}), on_collect)
    m.map("a", lambda key, state: map2.shutdown() if state == "down" else None)
    t.push(m, "+a")
    eventually(lambda: len(seen) == 4)
    assert ref() is None
    for name, res, waits, on_main in seen:
        assert not on_main and waits == 0, (name, res, waits)
        if name in ("settle", "wait", "sync"):
            assert isinstance(res, RuntimeError), (name, res)


# --- Ctrl+C interrupts waits for map2 -----------------------------------------------------------------------------

SIGINT_SCRIPT = """
import os, signal, threading
import map2
m = map2.Mapper()  # no Writer: this runs outside a testing session, so that would need /dev/uinput
busy = threading.Event()
m.map("a down", lambda: (busy.set(), threading.Event().wait()) and None)
m.send("a")
busy.wait()
calling = threading.Event()
threading.Thread(target=lambda: (calling.wait(), os.kill(os.getpid(), signal.SIGINT))).start()
try:
    calling.set()
    {call}
except KeyboardInterrupt:
    print("interrupted", flush=True)
os._exit(0)
"""


@pytest.mark.parametrize("call", ["m.sync({t})", "map2.reset_all({t})", "m.reset({t})"])
def test_sigint_interrupts_a_wait_for_a_busy_node(call):
    # not interrupted, the call would run into the time limit of the script
    assert run_script(SIGINT_SCRIPT.format(call=call.format(t="timeout=3_600_000"))) == ["interrupted"]


# --- the watchdog reports callbacks that run too long ---------------------------------------------------------------


@pytest.mark.map2_session(errors="default")
# the configured limit is above the default, which would pass for a shorter one
@pytest.mark.parametrize("limit", [None, 3000], ids=["default", "configured"])
def test_slow_callback_is_reported_once_without_interrupting_it(limit):
    map2.default(slow_callback=limit)
    reports = []
    map2.on_error(lambda exc, ctx: reports.append((exc, ctx["context"])))
    try:
        m, later, w = map2.Mapper(name="slow"), map2.Mapper(name="later"), map2.Writer()
        m.link_to(w)
        # both run until the second one is reported too: by then the first one could have been reported twice
        done = threading.Event()
        m.map("a down", lambda: "b" if done.wait(LIMIT) else "c")
        later.map("a down", lambda: done.wait(LIMIT) and None)
        t.push(m, "+a")
        eventually(lambda: reports)
        map2.default(slow_callback=1)
        t.push(later, "+a")
        eventually(lambda: any("'later'" in context for _, context in reports))
        done.set()
        t.settle()
    finally:
        map2.on_error(None)
    (exc, context), (_, context2) = reports
    assert isinstance(exc, map2.Error) and context == "callback of 'slow' for 'a' (down)"
    assert context2 == "callback of 'later' for 'a' (down)"
    took = re.fullmatch(rf"{re.escape(context)} has been running for (\d+) ms and hasn't returned yet; .*", str(exc))
    assert int(took[1]) >= (limit or 2000), exc
    assert t.drain(w) == "b"


def test_fast_callbacks_are_not_reported():
    m = map2.Mapper(name="fast")
    m.map("a", lambda: time.sleep(0.2))
    t.push(m, "+a -a")
    t.settle()
