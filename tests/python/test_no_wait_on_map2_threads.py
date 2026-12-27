"""Nothing waits for map2 on a thread map2 owns, also outside callbacks.

User code can run on a map2 thread outside any callback: a value a callback returned is finalized after it
returned, the cyclic GC runs finalizers on whichever thread allocates. Such code must not wait for map2 (settle(),
map2.wait() and sync() raise RuntimeError, close() doesn't wait). Waits on the user's threads stay interruptible by Ctrl+C, and a
callback that blocks on its own is reported. Every test measures wall time and has a hard timeout.
"""

import subprocess
import sys
import textwrap
import threading
import time
import weakref

import pytest

import map2
from map2 import testing as t

pytestmark = pytest.mark.timeout(40)

PROMPT = 0.5


def eventually(cond, timeout=10.0):
    deadline = time.monotonic() + timeout
    while not cond():
        assert time.monotonic() < deadline, "condition not reached"
        time.sleep(0.01)


def finalizer_probe(call):
    """A class whose __del__ runs `call()` and records the result (or exception) and how long it took."""
    out = {}

    class Probe:
        def __del__(self):
            start = time.monotonic()
            try:
                out["res"] = call()
            except BaseException as e:  # noqa: BLE001
                out["res"] = e
            out["took"] = time.monotonic() - start

    return Probe, out


def run_script(script, timeout=30):
    proc = subprocess.run([sys.executable, "-c", textwrap.dedent(script)], capture_output=True, text=True, timeout=timeout)
    return proc.stdout.split()


# --- values returned by user code are finalized on map2 threads -------------------------------------------------


def test_on_connect_return_value_finalizer_settle_raises_at_once():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    reader = map2.Reader(filter={"name": "Finalizer Keyboard"})
    reader.on_connect(lambda dev: Probe())
    t.add_device("Finalizer Keyboard")
    eventually(lambda: "took" in out, timeout=15)
    assert out["took"] < PROMPT and isinstance(out["res"], RuntimeError), out


def test_on_connect_return_value_finalizer_close_returns_at_once():
    holder = {}
    Probe, out = finalizer_probe(lambda: holder["r"].close())
    reader = map2.Reader(filter={"name": "Finalizer Keyboard 2"})
    holder["r"] = reader
    reader.on_connect(lambda dev: Probe())
    t.add_device("Finalizer Keyboard 2")
    eventually(lambda: "took" in out, timeout=15)
    assert out["took"] < PROMPT and out["res"] is None, out
    t.settle(timeout=5000)
    assert reader.closed


def test_on_shutdown_hook_return_value_finalizer_settle_raises_at_once():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    map2.on_shutdown(lambda: Probe())
    m = map2.Mapper()
    m.map("a", lambda key, state: map2.shutdown() if state == "down" else None)
    t.push(m, "+a")
    eventually(lambda: "took" in out, timeout=15)
    assert out["took"] < PROMPT and isinstance(out["res"], RuntimeError), out


@pytest.mark.map2_session(errors="default")
def test_on_error_handler_return_value_finalizer_settle_raises_at_once():
    Probe, out = finalizer_probe(lambda: t.settle(timeout=4000))
    map2.on_error(lambda exc, ctx: Probe())
    try:
        m = map2.Mapper()
        m.map("a", lambda key, state: 1 / 0)
        t.push(m, "+a")
        eventually(lambda: "took" in out, timeout=15)
        assert out["took"] < PROMPT and isinstance(out["res"], RuntimeError), out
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
        deadline = time.monotonic() + 10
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
            start = time.monotonic()
            try:
                res = call()
            except BaseException as e:  # noqa: BLE001
                res = e
            seen.append((name, res, time.monotonic() - start, threading.current_thread() is threading.main_thread()))

    m = map2.Mapper()
    other = map2.Reader(filter={"name": "Other Keyboard"})
    ref = weakref.ref(map2.Reader(filter={"name": "Weak Keyboard"}), on_collect)
    m.map("a", lambda key, state: map2.shutdown() if state == "down" else None)
    t.push(m, "+a")
    eventually(lambda: len(seen) == 4, timeout=15)
    assert ref() is None
    for name, res, took, on_main in seen:
        assert not on_main and took < PROMPT, (name, res, took)
        if name in ("settle", "wait", "sync"):
            assert isinstance(res, RuntimeError), (name, res)


# --- Ctrl+C interrupts waits for map2 -----------------------------------------------------------------------------

SIGINT_SCRIPT = """
import os, signal, threading, time
import map2
m = map2.Mapper()  # no Writer: this runs outside a testing session, so that would need /dev/uinput
def cb(key, state):
    if state == "down":
        time.sleep(6)
m.map("a", cb)
m.send("a")
time.sleep(0.2)
start = time.monotonic()
threading.Timer(0.3, lambda: os.kill(os.getpid(), signal.SIGINT)).start()
try:
    {call}
    print("no-interrupt", flush=True)
except KeyboardInterrupt:
    print(f"interrupted-after {{time.monotonic() - start:.2f}}", flush=True)
os._exit(0)
"""


@pytest.mark.parametrize("call", ["m.sync(timeout=5000)", "map2.reset_all(timeout=5000)", "m.reset(timeout=5000)"])
def test_sigint_interrupts_a_wait_for_a_busy_node(call):
    out = run_script(SIGINT_SCRIPT.format(call=call))
    assert out[0] == "interrupted-after", out
    assert float(out[1]) < 1.0, f"Ctrl+C took {out[1]}s to interrupt {call}"


# --- the watchdog reports callbacks that run too long ---------------------------------------------------------------


@pytest.mark.timeout(20)
def test_callback_running_longer_than_2s_is_reported_once():
    m = map2.Mapper(name="slow")
    m.map("a", lambda key, state: time.sleep(2.6) if state == "down" else None)
    start = time.monotonic()
    with pytest.raises(map2.Error, match=r"callback of 'slow' for 'a' \(down\) has been running for 2\d{3} ms") as info:
        t.push(m, "+a")
        t.settle(timeout=10000)
    assert time.monotonic() - start < 6
    assert len(getattr(info.value, "errors", [info.value])) == 1


@pytest.mark.timeout(20)
@pytest.mark.map2_session(errors="default")
def test_slow_callback_report_goes_to_on_error_without_interrupting_it():
    reports = []
    done = threading.Event()
    map2.on_error(lambda exc, ctx: reports.append((time.monotonic(), str(exc), ctx["context"])))
    try:
        m = map2.Mapper(name="slow2")

        def cb(key, state):
            if state == "down":
                time.sleep(2.4)
                done.set()

        m.map("a", cb)
        start = time.monotonic()
        m.send("a")
        assert done.wait(10), "the callback was interrupted"
        eventually(lambda: reports, timeout=5)
        when, msg, context = reports[0]
        assert 1.9 < when - start < 2.4 + PROMPT, when - start
        assert "has been running" in msg and context == "callback of 'slow2' for 'a' (down)"
        t.settle(timeout=5000)
        assert len(reports) == 1
    finally:
        map2.on_error(None)


def test_fast_callbacks_are_not_reported():
    m = map2.Mapper(name="fast")
    m.map("a", lambda key, state: time.sleep(0.2) if state == "down" else None)
    t.push(m, "+a -a")
    t.settle(timeout=5000)


@pytest.mark.timeout(20)
def test_slow_callback_threshold_is_configurable():
    map2.default(slow_callback=300)
    m = map2.Mapper(name="slowish")
    m.map("a", lambda key, state: time.sleep(0.8) if state == "down" else None)
    start = time.monotonic()
    with pytest.raises(map2.Error, match=r"callback of 'slowish' for 'a' \(down\) has been running for [3-7]\d\d ms"):
        t.push(m, "+a")
        t.settle(timeout=10000)
    assert time.monotonic() - start < 2
