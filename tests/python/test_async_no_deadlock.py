"""``async def`` callbacks can't deadlock map2 and can't leave a node stuck.

The asyncio loop thread (and its executor threads) run user code: map2 calls made from a coroutine never wait. A
node waits at most the async timeout for a coroutine (5000 ms; shortened here with ``t._set_async_timeout``); after that
the coroutine is cancelled, the event is dropped and an error is reported. A loop that goes away (stopped by user
code, died, shut down) finishes every job it had. Every test has a hard timeout and checks wall times.
"""

import asyncio
import contextlib
import gc
import random
import re
import subprocess
import sys
import textwrap
import threading
import time

import pytest

import map2
from map2 import testing as t
from test_callback_no_wait import BIG, PROMPT, Calls, Graph, _trigger_node, check_effects, eventually, exercise

pytestmark = pytest.mark.timeout(20)


@pytest.fixture
def g():
    return Graph()


def once_async(g, calls, self_node=None):
    """An async callback (any signature) that exercises every waiting call the first time it runs."""
    ran = []

    async def cb(*_args, **_kwargs):
        await asyncio.sleep(0)
        if not ran:
            ran.append(True)
            exercise(g, calls, self_node)
        await asyncio.sleep(0)
        return None

    return cb


async def forever(*_args, **_kwargs):
    await asyncio.Future()


def wall(fn):
    start = time.monotonic()
    fn()
    return time.monotonic() - start


def errors_of(fn):
    """Runs fn (usually settle()) and returns the messages of the background errors it raised."""
    try:
        fn()
    except Exception as e:  # noqa: BLE001
        return [str(x) for x in getattr(e, "errors", [e])]
    return []


# --- calls from a coroutine never wait ----------------------------------------------------------------------

@pytest.mark.parametrize("kind", ["key", "fallback", "relative", "absolute", "modifier", "chord", "text"])
def test_coroutine_calls_every_waiting_method(g, kind):
    calls = Calls()
    holder = {}

    async def trampoline(*a, **k):
        return await holder["cb"](*a, **k)

    node, events = _trigger_node(kind, trampoline)
    holder["cb"] = once_async(g, calls, self_node=node)
    t.push(node, events)
    t.settle()
    t.run_timers()
    check_effects(g, calls)


def test_coroutine_of_the_mapper_itself(g):
    calls = Calls()
    g.m.map("f1", once_async(g, calls, self_node=g.m))
    t.push(g.r, "+f1 -f1")
    check_effects(g, calls)


def test_coroutine_calls_into_a_node_that_is_awaiting_a_coroutine(g):
    """m2 is awaiting a coroutine while another coroutine calls every waiting method on it (and on m)."""
    gate = threading.Event()

    async def hold(key, state):
        while not gate.is_set():
            await asyncio.sleep(0.005)

    g.m2.map("f5", hold)
    t.push(g.m2, "+f5")
    calls = Calls()
    run = once_async(g, calls)

    async def trigger(key, state):
        await run()
        gate.set()

    g.m.map("f1", trigger)
    t.push(g.r, "+f1 -f1")
    t.push(g.m2, "-f5")
    check_effects(g, calls)


def test_coroutine_on_executor_threads_doesnt_wait(g):
    """asyncio.to_thread / run_in_executor(None, ...) run on executor threads, which are map2 threads too: calls
    that only wait raise RuntimeError there, calls that do something queue and return None."""
    took, raised, returned = [], [], []

    async def cb(key, state):
        if state != "down":
            return None
        start = time.monotonic()
        for call in (
            lambda: asyncio.to_thread(g.m.sync, BIG),  # the node is awaiting this very coroutine
            lambda: asyncio.get_running_loop().run_in_executor(None, lambda: g.w.flush(BIG)),
        ):
            try:
                await call()
            except RuntimeError as e:
                raised.append(str(e))
        returned.append(await asyncio.to_thread(lambda: g.m.reset(timeout=BIG)))
        returned.append(await asyncio.to_thread(lambda: map2.reset_all(timeout=BIG)))
        took.append(time.monotonic() - start)
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1 -f1")
    t.settle()
    assert took and took[0] < PROMPT, took
    assert len(raised) == 2 and all("map2 thread" in e for e in raised), raised
    assert returned == [None, None]


def test_two_chained_async_mappers_calling_each_other():
    a, b, w = map2.Mapper(name="a"), map2.Mapper(name="b"), map2.Writer()
    map2.link([a, b, w])
    calls = Calls()
    order = []

    async def on_a(key, state):
        if state != "down":
            return None
        order.append("a")
        calls("a->b.sync", lambda: b.sync(timeout=BIG))
        calls("a->b.send", lambda: b.send("{f2}"))
        calls("a->b.reset", lambda: b.reset(timeout=BIG))
        await asyncio.sleep(0.01)
        return "{f3}"  # through b, whose callback for f3 is async too

    async def on_b2(key, state):
        if state != "down":
            return None
        order.append("b2")
        calls("b->a.sync", lambda: a.sync(timeout=BIG))
        calls("b->a.reset", lambda: a.reset(timeout=BIG))
        calls("b->a.tap", lambda: a.tap("y"))
        return None

    async def on_b3(key, state):
        if state != "down":
            return None
        order.append("b3")
        calls("b->a.release_all", lambda: a.release_all(timeout=BIG))
        await asyncio.sleep(0)
        return "x"

    a.map("f1", on_a)
    b.map("f2", on_b2)
    b.map("f3", on_b3)
    assert wall(lambda: (t.push(a, "+f1 -f1"), t.settle())) < 2
    calls.check()
    assert sorted(order) == ["a", "b2", "b3"]
    assert sorted(map(str, t.drain(w))) == sorted(map(str, t.ev("x y")))


def test_feedback_between_async_callbacks_terminates():
    """Coroutines sending keys back and forth, bounded by the script (the hop limit isn't reached)."""
    a, b = map2.Mapper(name="a"), map2.Mapper(name="b")
    rounds = []

    async def ping(key, state):
        if state == "down" and len(rounds) < 20:
            rounds.append("a")
            b.send("{f2}")
            b.reset(timeout=BIG)  # queued, returns at once

    async def pong(key, state):
        if state == "down" and len(rounds) < 20:
            rounds.append("b")
            a.send("{f1}")
            a.reset(timeout=BIG)

    a.map("f1", ping)
    b.map("f2", pong)
    assert wall(lambda: (t.push(a, "+f1 -f1"), t.settle())) < 3
    assert len(rounds) == 20


def test_sync_callback_waits_on_node_whose_coroutine_calls_back():
    """Sync callback on x calls waiting methods on y while y awaits a coroutine that calls into x."""
    x, y, w = map2.Mapper(name="x"), map2.Mapper(name="y"), map2.Writer()
    x.link_to(w)
    y.link_to(w)
    calls = Calls()
    gate = threading.Event()

    async def on_y(key, state):
        if state != "down":
            return None
        while not gate.is_set():
            await asyncio.sleep(0.005)
        calls("y->x.sync", lambda: x.sync(timeout=BIG))
        calls("y->x.tap", lambda: x.tap("z"))
        return None

    def on_x(key, state):
        if state != "down":
            return None
        calls("x->y.sync", lambda: y.sync(timeout=BIG))
        calls("x->y.reset", lambda: y.reset(timeout=BIG))
        calls("x->y.release_all", lambda: y.release_all(timeout=BIG))
        gate.set()
        return None

    y.map("f2", on_y)
    x.map("f1", on_x)
    t.push(y, "+f2 -f2")
    t.push(x, "+f1 -f1")
    t.settle()
    calls.check()
    assert t.drain(w) == "z"


# --- module-level calls from a coroutine ---------------------------------------------------------------------

def test_coroutine_calls_shutdown(g):
    calls = Calls()

    async def cb(key, state):
        if state == "down":
            calls("w2.send", lambda: g.w2.send("{y down}"))
            calls("shutdown", lambda: map2.shutdown(timeout=BIG))
            await asyncio.sleep(0)
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1")
    assert wall(t.settle) < 3
    calls.check()
    assert g.r.closed and g.w.closed and g.w2.closed
    assert t.drain(g.w2) == "+y -y"


def test_coroutine_calls_exit_wait_settle_reset_all(g):
    calls = Calls()

    async def cb(key, state):
        if state == "down":
            calls("exit", lambda: map2.exit(3))
            calls("wait", lambda: map2.wait(timeout=BIG))
            calls("settle", lambda: t.settle(timeout=BIG))
            calls("reset_all", lambda: map2.reset_all(timeout=BIG))
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1 -f1")
    t.settle()
    calls.check()
    assert t._exit_requests() == [3]


def test_coroutine_closes_creates_links_and_unlinks(g):
    calls = Calls()
    t.add_device("Late Keyboard")
    made = {}

    async def cb(key, state):
        if state != "down":
            return None
        calls("w2.send", lambda: g.w2.send("{y down}"))
        calls("w2.close", lambda: g.w2.close(timeout=BIG))
        calls("dev.close", g.dev.close)
        made["m"] = calls("Mapper()", lambda: map2.Mapper(name="new"))
        made["w"] = calls("Writer()", lambda: map2.Writer(name="new w"))
        made["r"] = calls("Reader()", lambda: map2.Reader(filter={"name": "Late Keyboard"}))
        calls("Window()", lambda: map2.Window().close())
        calls("link", lambda: map2.link([made["r"], made["m"], made["w"]]))
        calls("unlink", lambda: g.m2.unlink_to(g.w))
        calls("relink", lambda: g.m2.link_to(g.w))
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1 -f1")
    t.settle()
    calls.check()
    assert g.w2.closed and t.drain(g.w2) == "+y -y"
    eventually(lambda: not g.dev.connected)
    eventually(lambda: [d.name for d in made["r"].devices] == ["Late Keyboard"])
    t.push(made["m"], "q")
    t.settle()
    assert t.drain(made["w"]) == "q"


# --- coroutines that never finish, block the loop, or kill it --------------------------------------------------

def test_never_finishing_coroutine_is_cancelled_after_the_timeout(io):
    t._set_async_timeout(300)
    x = io(map2.Mapper())
    x.nodes[0].map("a", forever)
    t.push(x.r, "+a")
    start = time.monotonic()
    errs = errors_of(t.settle)
    assert time.monotonic() - start < 2
    assert any("still running after 300 ms" in e for e in errs), errs
    assert x("b") == "b", "the node goes on with its next event"


def test_coroutine_waiting_for_its_own_node_is_cancelled(io):
    """A coroutine that waits for its node's next event can never finish: the timeout resolves it."""
    t._set_async_timeout(300)
    x = io(map2.Mapper())
    m = x.nodes[0]

    async def wait_for_b(key, state):
        if state == "down":
            while not m.is_held("b"):
                await asyncio.sleep(0.01)

    m.map("a", wait_for_b)
    t.push(x.r, "+a +b -b -a")
    errs = errors_of(t.settle)
    assert any("still running" in e for e in errs), errs
    assert x() == "+b -b"


def test_shutdown_with_a_never_finishing_coroutine_finishes_in_time(io):
    t._set_async_timeout(30000)
    x = io(map2.Mapper())
    x.nodes[0].map("a", forever)
    t.push(x.r, "+a")
    time.sleep(0.05)
    assert wall(lambda: map2.shutdown(timeout=1000)) < 1.6
    assert x.w.closed


def test_settle_from_main_with_a_never_finishing_coroutine_times_out():
    t._set_async_timeout(30000)
    m, w = map2.Mapper(), map2.Writer()
    m.link_to(w)
    m.map("a", forever)
    t.push(m, "+a")
    start = time.monotonic()
    with pytest.raises(t.SettleTimeout):
        t.settle(timeout=300)
    assert time.monotonic() - start < 1.5
    map2.shutdown(timeout=500)  # cancels it, so the session ends cleanly


def test_ctrl_c_during_shutdown_with_a_stuck_coroutine_exits():
    script = textwrap.dedent(
        """
        import asyncio, os, signal, threading, time
        import map2
        from map2 import testing as t
        t.session().__enter__()
        t._set_async_timeout(30000)
        m, w = map2.Mapper(), map2.Writer()
        m.link_to(w)
        async def forever(*a):
            await asyncio.Future()
        m.map("a", forever)
        t.push(m, "+a")
        time.sleep(0.1)
        threading.Timer(0.3, lambda: os.kill(os.getpid(), signal.SIGINT)).start()
        map2.shutdown(timeout=20000)
        print("shutdown returned")
        """
    )
    start = time.monotonic()
    proc = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=10)
    assert time.monotonic() - start < 8
    assert proc.returncode == 130, (proc.returncode, proc.stdout, proc.stderr)


@pytest.mark.parametrize("work", ["sleep", "never_returns"])
@pytest.mark.parametrize("how", ["sys_exit", "sigterm"])
def test_exit_doesnt_wait_for_executor_work_of_a_cancelled_coroutine(how, work):
    """R3: work left on the loop's executor (asyncio.to_thread) doesn't hold up the script's exit or map2's atexit
    shutdown. The executor's threads are daemon threads: threading._shutdown() (which runs before atexit hooks)
    doesn't join them."""
    call = "time.sleep, 8" if work == "sleep" else "threading.Event().wait"
    end = "sys.exit(0)" if how == "sys_exit" else "os.kill(os.getpid(), signal.SIGTERM); time.sleep(20)"
    script = textwrap.dedent(
        f"""
        import asyncio, os, signal, sys, threading, time
        import map2
        start = time.monotonic()
        @map2.on_shutdown
        def hook():
            print(f"shutdown-at {{time.monotonic() - start:.2f}}", flush=True)
        r = map2.Reader(filter="/dev/input/by-id/none-such-device")  # installs map2's SIGTERM handler
        m = map2.Mapper()
        async def cb(key, state):
            if state == "down":
                await asyncio.to_thread({call})
        m.map("a", cb)
        m.send("a")
        time.sleep(0.5)
        print(f"exit-at {{time.monotonic() - start:.2f}}", flush=True)
        {end}
        """
    )
    begin = time.monotonic()
    proc = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=15)
    total = time.monotonic() - begin
    lines = dict(line.split() for line in proc.stdout.split("\n") if line.strip())
    assert "shutdown-at" in lines, (proc.stdout, proc.stderr)
    gap = float(lines["shutdown-at"]) - float(lines["exit-at"])
    assert gap < 1.0, f"map2 shutdown started {gap:.1f}s after the script exited"
    assert total < 5, f"the process took {total:.1f}s to exit"
    assert proc.returncode == (0 if how == "sys_exit" else 128 + 15), (proc.returncode, proc.stderr)


# --- the slow-callback watchdog ------------------------------------------------------------------------------------
#
# The watchdog reports user code running on a map2 thread for more than 2000 ms. A coroutine has its own bound (the node
# gives up after the async timeout and reports it), so coroutine bodies (on the loop thread) and executor work aren't
# watched: no second, irrelevant report. The synchronous part of a callback (up to returning the coroutine) is.


@pytest.mark.timeout(20)
def test_watchdog_ignores_a_coroutine_running_longer_than_2s(io):
    t._set_async_timeout(4000)
    x = io(map2.Mapper())

    async def slow(key, state):
        if state == "down":
            await asyncio.sleep(2.3)
        return True

    x.nodes[0].map("a", slow)
    t.push(x.r, "+a -a")
    assert errors_of(lambda: t.settle(timeout=10000)) == []
    assert x() == "+a -a"


@pytest.mark.timeout(20)
def test_watchdog_ignores_a_coroutine_blocking_the_loop_longer_than_2s(io):
    t._set_async_timeout(4000)
    x = io(map2.Mapper())

    async def blocking(key, state):
        if state == "down":
            time.sleep(2.3)
        return True

    x.nodes[0].map("a", blocking)
    t.push(x.r, "+a")
    assert errors_of(lambda: t.settle(timeout=10000)) == []
    assert x() == "+a"


@pytest.mark.timeout(20)
def test_watchdog_ignores_executor_work_of_a_timed_out_coroutine(io):
    """Only the node's timeout is reported, not the executor work that outlives the cancelled coroutine."""
    t._set_async_timeout(300)
    x = io(map2.Mapper())

    async def slow(key, state):
        if state == "down":
            await asyncio.to_thread(time.sleep, 2.5)

    x.nodes[0].map("a", slow)
    t.push(x.r, "+a")
    errs = errors_of(t.settle)
    time.sleep(2.7)
    errs += errors_of(t.settle)
    assert len(errs) == 1 and "still running after 300 ms" in errs[0], errs


@pytest.mark.timeout(20)
def test_watchdog_reports_the_synchronous_part_of_an_async_callback(io):
    x = io(map2.Mapper(name="half"))

    async def body():
        return True

    def cb(key, state):
        if state == "down":
            time.sleep(2.4)  # before handing over the coroutine: runs on the node's thread
        return body()

    x.nodes[0].map("a", cb)
    t.push(x.r, "+a")
    errs = errors_of(lambda: t.settle(timeout=10000))
    assert len(errs) == 1 and re.search(r"callback of 'half' for 'a' \(down\) has been running for 2\d{3} ms", errs[0]), errs
    assert x() == "+a"


def test_blocked_loop_keeps_map2_responsive(io):
    t._set_async_timeout(300)
    x = io(map2.Mapper())
    blocker, sync_node, async_node = map2.Mapper(), map2.Mapper(), map2.Mapper()
    out = map2.Writer()
    for n in (blocker, sync_node, async_node):
        n.link_to(out)

    async def block(key, state):
        if state == "down":
            time.sleep(2)  # blocks the whole loop

    async def ok(key, state):
        return True

    blocker.map("a", block)
    sync_node.map("s", lambda key, state: "q" if state == "down" else None)
    async_node.map("c", ok)
    t.push(blocker, "+a")
    time.sleep(0.05)
    # nodes without async work are unaffected while the loop is blocked
    start = time.monotonic()
    t.push(sync_node, "+s -s")
    t.push(x.r, "k")
    eventually(lambda: t.peek(x.w) == "k" and "q" in str(t.peek(out)), timeout=0.25)
    assert time.monotonic() - start < 0.25
    # async work fails fast once the loop is known to be blocked: one timeout, then immediate drops
    t.push(async_node, "+c -c +c -c +c -c")
    errs = errors_of(t.settle)
    assert time.monotonic() - start < 1.2
    assert any("still running after 300 ms" in e for e in errs), errs  # the blocker
    assert any("blocked" in e for e in errs), errs
    assert wall(lambda: map2.shutdown(timeout=1000)) < 1.7


@pytest.mark.parametrize(
    "body, message",
    [
        ("asyncio.get_running_loop().stop(); await asyncio.Future()", "stopped by a callback"),
        (
            "asyncio.get_running_loop().call_soon(_raise_kbi); await asyncio.Future()",
            "died",
        ),
    ],
    ids=["loop.stop", "loop dies"],
)
def test_loop_stopped_or_killed_by_user_code(io, body, message):
    t._set_async_timeout(30000)  # resolved by the loop going away, not by the timeout
    x = io(map2.Mapper())
    ns = {"asyncio": asyncio}
    exec(
        "def _raise_kbi():\n    raise KeyboardInterrupt\n"
        f"async def kill(key, state):\n    if state == 'down':\n        {body}\n",
        ns,
    )
    x.nodes[0].map("a", ns["kill"])
    t.push(x.r, "+a")
    start = time.monotonic()
    errs = errors_of(t.settle)
    assert time.monotonic() - start < 3
    assert any(message in e for e in errs), errs

    async def fine(key, state):
        await asyncio.sleep(0)
        return True

    x.nodes[0].map("b", fine)
    assert x("b") == "b", "the next coroutine starts a new loop"


@pytest.mark.filterwarnings("ignore:coroutine 'sleep' was never awaited:RuntimeWarning")
@pytest.mark.parametrize(
    "body, exc",
    [
        ("asyncio.get_event_loop().close()", RuntimeError),
        ("asyncio.run(asyncio.sleep(0))", RuntimeError),
        ("with contextlib.closing(asyncio.new_event_loop()) as lp: lp.run_until_complete(asyncio.sleep(0))", RuntimeError),
        ("raise KeyboardInterrupt", KeyboardInterrupt),
        ("raise SystemExit(4)", SystemExit),
    ],
    ids=["loop.close", "asyncio.run", "nested loop", "KeyboardInterrupt", "SystemExit"],
)
def test_hostile_loop_calls_are_reported_and_the_loop_survives(io, body, exc):
    t._set_async_timeout(30000)
    x = io(map2.Mapper())
    ns = {"asyncio": asyncio, "contextlib": contextlib}
    exec(f"async def bad(key, state):\n    if state == 'down':\n        {body}\n", ns)
    x.nodes[0].map("a", ns["bad"])
    t.push(x.r, "+a -a")
    start = time.monotonic()
    with pytest.raises(exc):
        t.settle()
    assert time.monotonic() - start < 2
    gc.collect()  # the unawaited asyncio.sleep(0) of the hostile call warns here, where it's filtered

    async def fine(key, state):
        return True

    x.nodes[0].map("b", fine)
    assert x("b") == "b"


# --- results: cancellation, odd return values --------------------------------------------------------------

def test_task_cancelled_by_user_code_drops_the_event(io):
    x = io(map2.Mapper())

    async def cancel_me(key, state):
        asyncio.current_task().cancel()
        await asyncio.sleep(0)
        return "x"

    x.nodes[0].map("a", cancel_me)
    assert x("a") == ""
    assert x("b") == "b"


def test_coroutine_returning_a_coroutine_is_an_error(io):
    x = io(map2.Mapper())

    async def inner():
        return "x"

    async def outer(key, state):
        return inner()

    x.nodes[0].map("a", outer)
    t.push(x.r, "+a")
    with pytest.raises(TypeError, match="awaitable"):
        t.settle()


def test_sync_callback_returning_a_non_coroutine_awaitable_is_an_error(io):
    x = io(map2.Mapper())

    class Awaitable:
        def __await__(self):
            yield
            return "x"

    x.nodes[0].map("a", lambda key, state: Awaitable())
    t.push(x.r, "+a")
    with pytest.raises(TypeError, match="isn't a coroutine"):
        t.settle()


# --- state changes while a coroutine is awaited ----------------------------------------------------------------

def test_unplug_while_awaiting_leaves_no_stuck_keys():
    kbd = t.add_device("Async Keyboard")
    r, m, w = map2.Reader(filter={"name": "Async Keyboard"}), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    gate = threading.Event()

    async def slow(key, state):
        while not gate.is_set():
            await asyncio.sleep(0.005)
        return True

    m.map("a", slow)
    kbd.write("+b +a")
    eventually(lambda: m.pressed_keys == frozenset({"b"}) and "a" in r.pressed_keys)
    time.sleep(0.02)
    kbd.unplug()
    time.sleep(0.05)
    gate.set()
    t.settle()
    assert w.pressed_keys == frozenset()
    assert m.output_keys == frozenset()


def test_unplug_while_a_coroutine_never_finishes_leaves_no_stuck_keys():
    t._set_async_timeout(300)
    kbd = t.add_device("Async Keyboard")
    r, m, w = map2.Reader(filter={"name": "Async Keyboard"}), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    started = threading.Event()

    async def stuck(key, state):
        started.set()
        await asyncio.Future()

    m.map("a", stuck)
    kbd.write("+b +a")
    assert started.wait(2)
    kbd.unplug()  # the releases queue up behind the stuck coroutine
    errs = errors_of(t.settle)
    assert errs and all("still running" in e for e in errs), errs
    assert w.pressed_keys == frozenset()


def test_reset_all_and_snapshot_restore_while_awaiting():
    m, w = map2.Mapper(), map2.Writer()
    m.link_to(w)
    gate = threading.Event()

    async def slow(key, state):
        while not gate.is_set():
            await asyncio.sleep(0.005)

    m.map("a", slow)
    m.map("x", "y")
    t.push(m, "+a")
    time.sleep(0.05)
    # from the main thread: bounded by the timeout, reports that the node didn't finish
    start = time.monotonic()
    with pytest.raises(map2.Timeout):
        map2.reset_all(timeout=300)
    assert time.monotonic() - start < 1
    # the mapping table isn't locked while a coroutine is awaited
    snap = m.snapshot()
    assert wall(lambda: (m.clear_mappings(), m.snapshot(snap), m.map("z", "q"))) < PROMPT
    gate.set()
    t.push(m, "-a x z")
    t.settle()
    assert t.drain(w) == "y q"


# --- sessions -----------------------------------------------------------------------------------------------

def test_session_teardown_with_pending_coroutines_many_times():
    t._session_exit()  # this test manages its own sessions
    try:
        for i in range(12):
            start = time.monotonic()

            class Teardown(Exception):
                pass

            with pytest.raises(Teardown), t.session():
                t._set_async_timeout(30000)
                m, w = map2.Mapper(), map2.Writer()
                m.link_to(w)
                if i % 3 == 2:
                    async def stuck(key, state):
                        time.sleep(0.6)  # blocks the loop: abandoned at teardown
                else:
                    stuck = forever
                m.map("a", stuck)
                t.push(m, "+a")
                time.sleep(0.02)
                raise Teardown  # skips settle(): the coroutine is still pending
            assert time.monotonic() - start < 1.5, i
            with t.session():
                ok_m, ok_w = map2.Mapper(), map2.Writer()
                ok_m.link_to(ok_w)

                async def fine(key, state):
                    return True

                ok_m.map("b", fine)
                t.push(ok_m, "b")
                t.settle()
                assert t.drain(ok_w) == "b"
    finally:
        t._session_enter()


# --- random stress --------------------------------------------------------------------------------------------

@pytest.mark.timeout(60)
@pytest.mark.parametrize("seed", [1, 2, 3])
def test_random_graph_with_sync_and_async_callbacks(seed):
    rng = random.Random(seed)
    t._set_async_timeout(2000)
    keys = list("abcdef")
    r = map2.Reader(name="r")
    nodes = [map2.Mapper(name=f"m{i}") for i in range(4)]
    writers = [map2.Writer(name=f"w{i}") for i in range(2)]
    # r -> m0 -> m1 -> w0, m0 -> m2 -> w1, m3 (fed by send()) -> w0
    map2.link([r, nodes[0], nodes[1], writers[0]])
    map2.link([nodes[0], nodes[2], writers[1]])
    nodes[3].link_to(writers[0])
    errors = []

    def random_op():
        node = rng.choice(nodes)
        op = rng.choice(["sync", "reset", "release_all", "flush", "reset_all", "snapshot", "tap", "send", "settle"])
        if op == "sync":
            return lambda: node.sync(timeout=BIG)
        if op == "reset":
            return lambda: node.reset(timeout=BIG)
        if op == "release_all":
            return lambda: node.release_all(timeout=BIG)
        if op == "flush":
            w = rng.choice(writers)
            return lambda: w.flush(timeout=BIG)
        if op == "reset_all":
            return lambda: map2.reset_all(timeout=BIG)
        if op == "snapshot":
            return lambda: node.snapshot(node.snapshot())
        if op == "tap":
            return lambda: node.tap("z")
        if op == "send":
            return lambda: nodes[3].send("z")
        return lambda: t.settle(timeout=BIG)

    def make_callback():
        ops = [random_op() for _ in range(rng.randint(0, 3))]
        ret = rng.choice([None, True, "x", False])
        is_async = rng.random() < 0.5
        delay = rng.choice([0, 0, 0.001, 0.003])

        def run_ops():
            for op in ops:
                start = time.monotonic()
                try:
                    op()
                except RuntimeError:
                    pass  # settle() raises in callbacks
                if time.monotonic() - start >= PROMPT:
                    errors.append("a call waited in a callback")

        if is_async:
            async def cb(key, state):
                run_ops()
                await asyncio.sleep(delay)
                return ret
        else:
            def cb(key, state):
                run_ops()
                return ret
        return cb

    for node in nodes:
        for k in rng.sample(keys, 3):
            if rng.random() < 0.7:
                node.map(k, make_callback())
            else:
                node.map(k, rng.choice(keys))

    held = set()
    seq = []
    for _ in range(150):
        k = rng.choice(keys)
        if k in held:
            seq.append(f"-{k}")
            held.discard(k)
        else:
            seq.append(f"+{k}")
            held.add(k)
    seq += [f"-{k}" for k in sorted(held)]
    start = time.monotonic()
    for i in range(0, len(seq), 10):
        t.push(r, " ".join(seq[i:i + 10]))
    t.settle(timeout=30000)
    assert time.monotonic() - start < 30
    assert not errors, errors
    for w in writers:
        assert w.pressed_keys == frozenset(), (w.name, w.pressed_keys)
    for n in nodes:
        assert n.output_keys == frozenset(), (n.name, n.output_keys)


def test_async_timeout_is_set_with_default(io):
    map2.default(async_timeout=300)
    x = io(map2.Mapper())
    x.nodes[0].map("a", forever)
    t.push(x.r, "+a")
    errs = errors_of(t.settle)
    assert any("still running after 300 ms" in e for e in errs), errs


@pytest.mark.parametrize("key", ["async_timeout", "slow_callback", "shutdown_timeout"])
def test_default_timeouts_are_validated(key):
    for bad in (0, -1, float("nan"), float("inf")):
        with pytest.raises(ValueError, match=key):
            map2.default(**{key: bad})
    for bad in ("1", True):
        with pytest.raises(TypeError, match=key):
            map2.default(**{key: bad})
    map2.default(**{key: 1.5})
    map2.default(**{key: None})


def test_default_rejects_a_bad_timeout_without_changing_anything(io):
    with pytest.raises(ValueError):
        map2.default(async_timeout=300, slow_callback=-1000)
    x = io(map2.Mapper())

    async def short(key, state):
        await asyncio.sleep(0.5)
        return True

    x.nodes[0].map("a", short)
    t.push(x.r, "+a")
    assert errors_of(lambda: t.settle(timeout=5000)) == []  # async_timeout is still 5000 ms
    assert x() == "+a"
