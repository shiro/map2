"""``async def`` mapping callbacks (awaited).

The callback is called like a regular one (same arguments, arity adaptation and ``ctx``); the coroutine runs on
map2's asyncio loop in a background thread, the node awaits it and uses its return value like a regular callback's.
The node handles its next event only after the coroutine finished. settle() waits for running coroutines and
re-raises their exceptions.
"""

import asyncio
import threading

import pytest

import map2
from map2 import testing as t
from waiting import LIMIT, eventually


def loop_threads():
    return [th for th in threading.enumerate() if th.name == "map2-asyncio" and th.is_alive()]


def test_called_with_key_and_state(io):
    x = io(map2.Mapper())
    calls = []

    async def cb(key, state):
        await asyncio.sleep(0)
        calls.append((key, state, threading.current_thread().name))

    x.nodes[0].map("a", cb)
    assert x("+a =a -a b") == "b"  # None: nothing emitted for the mapped key
    assert calls == [("a", "down", "map2-asyncio"), ("a", "repeat", "map2-asyncio"), ("a", "up", "map2-asyncio")]


def test_arity_adaptation_and_ctx(io):
    x = io(map2.Mapper(name="m"))
    m = x.nodes[0]
    calls = []

    async def none():
        calls.append("none")

    async def one(key):
        calls.append(("one", key))

    async def with_ctx(key, state, *, ctx):
        calls.append(("ctx", ctx["node"], ctx["key"], ctx["state"]))

    m.map("a", none)
    m.map("b", one)
    m.map("c", with_ctx)
    x("+a +b +c")
    assert calls == ["none", ("one", "b"), ("ctx", "m", "c", "down")]


def test_settle_waits_for_real_time_sleep(io):
    x = io(map2.Mapper())
    done = []

    async def cb(key, state):
        await asyncio.sleep(0.05)  # real time: the virtual clock doesn't apply to asyncio
        done.append(state)

    x.nodes[0].map("a", cb)
    x("+a -a")
    assert done == ["down", "up"]


def test_exception_is_reraised_by_settle(io):
    x = io(map2.Mapper())

    async def boom(key, state):
        await asyncio.sleep(0)
        raise KeyError("async boom")

    x.nodes[0].map("a", boom)
    t.push(x.r, "+a")
    with pytest.raises(KeyError, match="async boom"):
        t.settle()
    # the node keeps working
    assert x("b") == "b"


def test_exception_goes_to_on_error():
    t._session_exit()
    t._session_enter(errors="default")
    try:
        seen = []
        map2.on_error(lambda exc, ctx: seen.append((exc, ctx)))
        r, m, w = map2.Reader(), map2.Mapper(name="m"), map2.Writer()
        map2.link([r, m, w])

        async def boom(key, state):
            raise ValueError("bad")

        m.map("a", boom)
        t.push(r, "+a")
        t.settle()
        assert len(seen) == 1
        exc, ctx = seen[0]
        assert isinstance(exc, ValueError)
        assert (ctx["node"], ctx["key"], ctx["state"]) == ("m", "a", "down")
    finally:
        map2.on_error(None)


def test_return_values_like_sync_callbacks(io):
    x = io(map2.Mapper())
    m = x.nodes[0]

    async def emit(key, state):
        await asyncio.sleep(0)
        return "xy" if state == "down" else None

    async def forward():
        await asyncio.sleep(0)
        return True

    async def drop_false():
        return False

    async def drop_none():
        return None

    m.map("a", emit)
    m.map("b", forward)
    m.map("c", drop_false)
    m.map("d", drop_none)
    assert x("+a -a") == "x y"
    assert x("+b -b") == "+b -b"
    assert x("+c -c +d -d") == ""


def test_invalid_return_value_is_reported(io):
    x = io(map2.Mapper())

    async def cb():
        return 5

    x.nodes[0].map("a", cb)
    t.push(x.r, "+a")
    with pytest.raises(TypeError, match="callback returned a value of type 'int'"):
        t.settle()
    assert t.drain(x.w) == ""


def test_order_preserved_through_the_node(io):
    """The node waits for each coroutine: a slow one for "a" holds back "b" behind it."""
    x = io(map2.Mapper())
    m = x.nodes[0]
    log = []

    async def slow(key, state):
        log.append(("start", state))
        await asyncio.sleep(0.03 if state == "down" else 0)
        log.append(("end", state))
        return "x" if state == "down" else None

    async def fast(key, state):
        log.append(("fast", state))
        return True

    m.map("a", slow)
    m.map("b", fast)
    assert x("+a +b -a -b") == "x +b -b"
    assert log == [
        ("start", "down"),
        ("end", "down"),
        ("fast", "down"),
        ("start", "up"),
        ("end", "up"),
        ("fast", "up"),
    ]


def test_node_waits_for_the_coroutine(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    release = threading.Event()
    started = threading.Event()

    async def slow(key, state):
        if state == "down":
            started.set()
            await asyncio.get_running_loop().run_in_executor(None, release.wait, LIMIT)
            return "x"

    m.map("a", slow)
    t.push(x.r, "+a b")
    assert started.wait(LIMIT)
    assert t.peek(x.w) == "" and t.stats()[m.name]["queued"] > 0  # "b" is queued behind the pending coroutine
    release.set()
    t.settle()
    assert t.drain(x.w) == "x b"


def test_other_nodes_are_not_blocked(chain):
    """A pending coroutine delays only its own node; the runtime threads stay free."""
    r1, m1, w1 = chain(map2.Mapper())
    r2, m2, w2 = chain(map2.Mapper())
    release = threading.Event()

    async def slow():
        await asyncio.get_running_loop().run_in_executor(None, release.wait, LIMIT)

    m1.map("a", slow)
    t.push(r1, "+a")
    for k in "bcdefgh":  # more events than runtime threads
        t.push(r2, k)
    eventually(lambda: t.peek(w2) == "b c d e f g h")
    release.set()
    t.settle()


def test_coroutines_of_different_nodes_run_concurrently(chain):
    r1, m1, w1 = chain(map2.Mapper())
    r2, m2, w2 = chain(map2.Mapper())
    gate = {}

    async def first():
        # waits for the coroutine of the other node: both are pending on the loop at the same time
        await asyncio.wait_for(gate.setdefault("ev", asyncio.Event()).wait(), LIMIT)
        return "x"

    async def second():
        gate.setdefault("ev", asyncio.Event()).set()
        return "y"

    m1.map("a", first)
    m2.map("a", second)
    t.push(r1, "+a")
    t.push(r2, "+a")
    t.settle()
    assert t.drain(w1) == "x"
    assert t.drain(w2) == "y"


def test_map_from_inside_coroutine_does_not_deadlock(io):
    x = io(map2.Mapper())
    m = x.nodes[0]

    async def remap(key, state):
        if state == "down":
            m.map("b", "c")  # the node is awaiting us: map() must not wait for it
        await asyncio.sleep(0)

    m.map("a", remap)
    assert x("+a -a") == ""
    assert x("b") == "c"


def test_coroutine_can_send_keys(io):
    x = io(map2.Mapper())
    m = x.nodes[0]

    async def cb(key, state):
        if state == "down":
            await asyncio.sleep(0)
            m.send("x")

    m.map("a", cb)
    assert x("+a -a") == "x"


def test_return_value_on_every_press(io):
    x = io(map2.Mapper())
    m = x.nodes[0]

    async def cb(key, state):
        if state == "down":
            return "y"

    m.map("a", cb)
    assert x("+a -a +a -a") == "y y"


def test_settle_inside_coroutine_raises(io):
    x = io(map2.Mapper())

    async def cb():
        t.settle()

    x.nodes[0].map("a", cb)
    t.push(x.r, "+a")
    with pytest.raises(RuntimeError, match="from a map2 callback"):
        t.settle()


def test_chord_mapper(io):
    x = io(map2.ChordMapper())
    calls = []

    async def cb(key, state):
        calls.append((key, state))

    async def emit():
        await asyncio.sleep(0)
        return "z"

    x.nodes[0].map(["a", "b"], cb)
    x.nodes[0].map(["c", "d"], emit)
    assert x("+a +b") == ""
    assert x("-a -b", run_timers=True) == ""
    assert calls == [("a+b", "down")]
    assert x("+c +d") == "z"
    assert x("-c -d", run_timers=True) == ""


def test_text_mapper(io):
    x = io(map2.TextMapper())
    calls = []

    async def cb(text):
        await asyncio.sleep(0)
        calls.append(text)

    async def emit():
        await asyncio.sleep(0)
        return "ok"

    x.nodes[0].map("hi", cb)
    x.nodes[0].map("yo", emit)
    x("h i")
    t.run_timers()
    assert calls == ["hi"]
    x("y o")
    t.run_timers()
    assert list(t.drain(x.w))[-4:] == list(t.ev("o k"))  # "ok" typed after the backspaces


def test_modifier_mapper_and_handlers(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    calls = []

    async def fallback(key, state):
        calls.append(("fallback", key, state))
        return True

    async def rel(axis, value):
        calls.append(("rel", axis, value))
        return True

    m.map_fallback(fallback)
    m.map_relative(rel)
    assert x("+z rel:x:3") == "+z rel:x:3"
    assert calls == [("fallback", "z", "down"), ("rel", "rel_x", 3)]

    y = io(map2.ModifierMapper("ctrl"))
    mm = y.nodes[0]

    async def on_a(key, state):
        calls.append(("mod", key, state))
        return "b" if state == "down" else None

    mm.map("a", on_a)
    assert y("+left_ctrl +a -a -left_ctrl") == "b"  # the trigger is consumed
    assert ("mod", "a", "down") in calls


def test_shutdown_cancels_pending_and_stops_the_loop(io):
    x = io(map2.Mapper())
    started = threading.Event()
    cancelled = []

    async def forever():
        started.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            cancelled.append(True)
            raise

    x.nodes[0].map("a", forever)
    t.push(x.r, "+a b")
    assert started.wait(LIMIT)
    assert loop_threads()
    map2.shutdown(timeout=1000)  # it waits a quarter of that for the coroutine
    eventually(lambda: cancelled == [True] and not loop_threads())
    t.settle()  # the cancelled coroutine no longer counts, the node moved on
    assert "b" in str(t.drain(x.w))


def test_loop_restarts_after_shutdown(io):
    x = io(map2.Mapper())
    calls = []

    async def cb():
        calls.append(1)

    x.nodes[0].map("a", cb)
    x("+a")
    map2.shutdown()
    assert not loop_threads()
    y = io(map2.Mapper())
    y.nodes[0].map("a", cb)
    y("+a")
    assert calls == [1, 1]


def test_async_generator_rejected():
    async def gen(key, state):
        yield

    with pytest.raises(TypeError, match="async generator"):
        map2.Mapper().map("a", gen)


def test_sync_only_callbacks_reject_async():
    async def cb(*args):
        pass

    with pytest.raises(TypeError, match="async"):
        map2.on_shutdown(cb)
    with pytest.raises(TypeError, match="async"):
        map2.on_error(cb)
    with pytest.raises(TypeError, match="async"):
        map2.Reader(name="r2").on_connect(cb)
    with pytest.raises(TypeError, match="async"):
        map2.Reader(filter=cb)
