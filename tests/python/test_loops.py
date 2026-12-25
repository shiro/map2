"""The hop limit (``map2.default(max_hops=...)``, ``map2.LoopError``).

Every event carries a hop count (+1 per node, events sent from a callback continue the count of the event that
triggered it) and a node drops events that reached the limit, reporting ``LoopError`` once per burst. Key releases are never dropped, so nothing stays stuck. Every test has a hard timeout and checks
wall times: a loop the limit didn't stop would hang or take long.
"""

import asyncio
import threading
import time

import pytest

import map2
from map2 import testing as t

pytestmark = pytest.mark.timeout(20)


def wall(fn):
    start = time.monotonic()
    fn()
    return time.monotonic() - start


def errors_of(fn):
    """Runs fn (usually settle()) and returns the background errors it raised."""
    try:
        fn()
    except Exception as e:  # noqa: BLE001
        return list(getattr(e, "errors", [e]))
    return []


def loop_errors(fn=t.settle):
    errs = errors_of(fn)
    assert all(isinstance(e, map2.LoopError) for e in errs), [repr(e) for e in errs]
    return errs


def held_after(events):
    """Keys left down by an event stream (no stuck keys: empty)."""
    down = set()
    for e in events:
        s = str(e)
        if s.startswith("+"):
            down.add(s[1:])
        elif s.startswith("-"):
            assert s[1:] in down, f"release without press: {s}"
            down.discard(s[1:])
    return down


# --- callbacks continue the hop count ---------------------------------------------------------------------------

def ping_pong(make_cb):
    """a's callback on f1 sends f2 to b, b's callback on f2 sends f1 to a: endless without the limit."""
    a, b = map2.Mapper(name="a"), map2.Mapper(name="b")
    rounds = []
    a.map("f1", make_cb(rounds, lambda: b.send("{f2}")))
    b.map("f2", make_cb(rounds, lambda: a.send("{f1}")))
    return a, b, rounds


def sync_cb(rounds, send):
    def cb(key, state):
        if state == "down":
            rounds.append(key)
            send()

    return cb


def async_cb(rounds, send):
    async def cb(key, state):
        if state == "down":
            rounds.append(key)
            await asyncio.sleep(0)
            send()

    return cb


def task_cb(rounds, send):
    async def later():
        await asyncio.sleep(0)
        send()

    async def cb(key, state):
        if state == "down":
            rounds.append(key)
            asyncio.create_task(later())

    return cb


def thread_cb(rounds, send):
    async def cb(key, state):
        if state == "down":
            rounds.append(key)
            await asyncio.to_thread(send)

    return cb


@pytest.mark.parametrize("make_cb", [sync_cb, async_cb, task_cb, thread_cb], ids=["sync", "async", "task", "to_thread"])
def test_callback_ping_pong_is_cut(make_cb):
    a, b, rounds = ping_pong(make_cb)
    errs = []
    deadline = time.monotonic() + 10

    def run():
        t.push(a, "+f1 -f1")
        # tasks started with create_task() aren't tracked by settle(): wait for the report
        while not errs:
            assert time.monotonic() < deadline, f"no LoopError after {len(rounds)} rounds"
            errs.extend(loop_errors())
            if not errs:
                time.sleep(0.01)

    assert wall(run) < 10
    time.sleep(0.05)
    errs.extend(loop_errors())
    assert len(errs) == 1, [str(e) for e in errs]
    # the push is hop 0; each callback's send is one hop further
    assert 60 <= len(rounds) <= 66, len(rounds)
    assert "f1" in str(errs[0]) or "f2" in str(errs[0])
    assert a.pressed_keys == frozenset() and b.pressed_keys == frozenset()


def chain_of(n, prefix):
    nodes = [map2.Mapper(name=f"{prefix}{i}") for i in range(n)]
    w = map2.Writer(name=f"{prefix}w")
    map2.link([*nodes, w])
    return nodes, w


def test_sends_from_the_main_thread_and_user_threads_start_at_zero():
    """With max_hops=3, a 3-node chain passes an event that starts at 0, and drops one that starts at 1."""
    map2.default(max_hops=3)
    (b, _, _), w = chain_of(3, "t")
    a = map2.Mapper(name="trigger")
    mode = {}

    def cb(key, state):
        if state != "down":
            return
        if mode["how"] == "direct":
            b.send("x")
        else:
            th = threading.Thread(target=b.send, args=("x",))
            th.start()
            th.join()

    a.map("f1", cb)
    b.send("q")
    assert loop_errors() == [] and t.drain(w) == "+q -q"
    mode["how"] = "thread"
    t.push(a, "+f1 -f1")
    assert loop_errors() == [] and t.drain(w) == "+x -x"
    mode["how"] = "direct"
    t.push(a, "+f1 -f1")
    errs = loop_errors()
    assert len(errs) == 1 and "'x' (press)" in str(errs[0])
    assert t.drain(w) == ""


def test_sends_in_one_callback_start_at_the_same_hop():
    map2.default(max_hops=3)
    (b, _), w = chain_of(2, "s")
    a = map2.Mapper(name="trigger")

    def cb(key, state):
        if state == "down":
            b.send("x")
            b.send("y")
            b.press("z")
            b.release("z")
            b.tap("q")

    a.map("f1", cb)
    t.push(a, "+f1 -f1")
    assert loop_errors() == []
    assert t.drain(w) == "+x -x +y -y +z -z +q -q"


# --- the limit --------------------------------------------------------------------------------------------------

def test_releases_are_never_dropped():
    """A key pressed below the limit is released by a release sent at the limit; output requests at the limit
    (press, tap, the presses of a sequence) are dropped, releases, release_all() and reset() still work."""
    map2.default(max_hops=3)
    (p1, p2, a), _ = chain_of(3, "p")
    b, w = map2.Mapper(name="b"), map2.Writer(name="bw")
    b.link_to(w)
    b.send("{x down}")
    b.press("h")
    assert loop_errors() == [] and t.drain(w) == "+x +h"

    def cb(key, state):
        if state == "down":
            # a handles f1 at hop 2: what it sends starts at 3, the limit
            b.send("{x up}{y down}{y up}")
            b.press("z")
            b.tap("q")
            b.send_after("{k down}{h up}")
            b.release("h")

    a.map("f1", cb)
    t.push(p1, "+f1 -f1")
    errs = loop_errors()
    assert len(errs) >= 1 and all("dropped at Mapper 'b'" in str(e) for e in errs)
    assert t.drain(w) == "-x -h"
    assert b.output_keys == frozenset() and b.pressed_keys == frozenset()

    def cb2(key, state):
        if state == "down":
            b.reset()

    a.map("f2", cb2)
    b.press("r")
    t.settle()
    t.push(p1, "+f2 -f2")
    assert loop_errors() == []
    assert t.drain(w) == "+r -r"


@pytest.mark.parametrize("limit, passes", [(3, True), (2, False)])
def test_timers_inherit_the_hop_count(limit, passes):
    """A key a ChordMapper holds back is pressed by its timer as output of the press that started the window."""
    map2.default(max_hops=limit)
    p1, cm, p3, w = map2.Mapper(name="p1"), map2.ChordMapper(name="cm"), map2.Mapper(name="p3"), map2.Writer()
    map2.link([p1, cm, p3, w])
    cm.map(["j", "k"], "x")
    t.push(p1, "+j")  # cm handles it at hop 1, its output (also the timer's) is hop 2
    t.settle()
    assert t.drain(w) == ""
    errs = loop_errors(lambda: t.advance(100))
    t.push(p1, "-j")
    errs += loop_errors()
    if passes:
        assert errs == [] and t.drain(w) == "+j -j"
    else:
        assert len(errs) == 1 and "dropped at Mapper 'p3'" in str(errs[0]) and t.drain(w) == ""
    assert p3.pressed_keys == frozenset()


