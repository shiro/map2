"""Cycles in the node graph and the hop limit (``map2.default(max_hops=...)``, ``map2.LoopError``).

Links may form cycles; every event carries a hop count (+1 per node, events sent from a callback continue the
count of the event that triggered it) and a node drops events that reached the limit, reporting ``LoopError``
once per burst. Key releases are never dropped, so nothing stays stuck. Every test has a hard timeout and checks
wall times: a loop the limit didn't stop would hang or take long.
"""

import asyncio
import logging
import re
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


def tapper(m, src, dst):
    """`src` typed (down+up) makes `m` type `dst` once, on the release: one tap in, one tap out (a linear loop)."""
    m.nop(f"{src} down")
    m.map(f"{src} up", dst)


# --- loops that end on their own -------------------------------------------------------------------------------

def test_remap_loop_terminates_before_the_limit():
    """1 -> 2 (a) -> 3 (b) -> 4 (a) ... -> 9 (b), 9 is dropped by a: 9 hops, no error, every key released."""
    a, b, w = map2.Mapper(name="a"), map2.Mapper(name="b"), map2.Writer(name="w")
    map2.link([a, b, a])
    b.link_to(w)
    for src in "1357":
        a.map(src, str(int(src) + 1))
    for src in "2468":
        b.map(src, str(int(src) + 1))
    a.nop("9")
    assert wall(lambda: (t.push(a, "+1"), t.settle(), t.push(a, "-1"), t.settle())) < 2
    assert t.drain(w) == "+3 +5 +7 +9 -3 -5 -7 -9"
    assert a.output_keys == frozenset() and b.output_keys == frozenset()


def test_held_key_in_a_forwarding_cycle_stops_at_the_duplicate_press():
    """A self-linked node that forwards a held key sees it again as a press it already holds: ignored."""
    m, w = map2.Mapper(name="m"), map2.Writer(name="w")
    m.link_to(m)
    m.link_to(w)
    t.push(m, "+q")
    assert loop_errors() == [] and t.drain(w) == "+q"
    # the release goes around as a release of a key the node no longer holds: ignored
    t.push(m, "-q")
    assert loop_errors() == [] and t.drain(w) == "-q"


def test_tapped_key_in_a_forwarding_cycle_is_cut():
    """A tap that arrives as one burst goes around a forwarding cycle until the limit: one report."""
    m, w = map2.Mapper(name="m"), map2.Writer(name="w")
    m.link_to(m)
    m.link_to(w)
    m.map("x down", lambda: time.sleep(0.05))  # keeps the node busy until the whole tap is queued
    errs = []
    assert wall(lambda: (t.push(m, "+x +q -q"), errs.extend(loop_errors()))) < 3
    assert len(errs) == 1 and "'q' (press)" in str(errs[0])
    out = t.drain(w)
    assert len(out) >= 2 and held_after(out) == set()


# --- endless loops are cut at the limit -------------------------------------------------------------------------

def test_self_link_loop_is_cut():
    m, w = map2.Mapper(name="m"), map2.Writer(name="w")
    m.link_to(m)
    m.link_to(w)
    tapper(m, "a", "b")
    tapper(m, "b", "a")
    errs = []
    took = wall(lambda: (t.push(m, "+a -a"), errs.extend(loop_errors())))
    assert took < 3
    assert len(errs) == 1, [str(e) for e in errs]
    msg = str(errs[0])
    assert "Mapper 'm'" in msg and "64" in msg and "'m' -> 'm'" in msg
    out = t.drain(w)
    # one tap per hop up to the limit
    assert 60 <= len(out) // 2 <= 66 and held_after(out) == set()
    assert m.output_keys == frozenset() and m.pressed_keys == frozenset()


def test_three_node_cycle_is_cut_and_the_nodes_keep_working():
    a, b, c = map2.Mapper(name="ca"), map2.Mapper(name="cb"), map2.Mapper(name="cc")
    w = map2.Writer(name="w")
    map2.link([a, b, c, a])
    c.link_to(w)
    tapper(a, "a", "b")
    tapper(b, "b", "c")
    tapper(c, "c", "a")
    a.map("x", "y")
    b.map("y", "z")
    c.nop("z")
    errs = []
    assert wall(lambda: (t.push(a, "+a -a"), errs.extend(loop_errors()))) < 3
    assert len(errs) == 1
    msg = str(errs[0])
    assert "'a'" in msg or "'b'" in msg or "'c'" in msg
    # the last nodes, in cycle order
    assert any(p in msg for p in ("'ca' -> 'cb' -> 'cc'", "'cb' -> 'cc' -> 'ca'", "'cc' -> 'ca' -> 'cb'")), msg
    assert held_after(t.drain(w)) == set()
    # the nodes keep working: x -> y -> z, which c drops (c's output reaches the writer, so nothing does)
    b.link_to(w)
    t.push(a, "+x -x")
    assert loop_errors() == []
    assert t.drain(w) == "+z -z"
    for n in (a, b, c):
        assert n.output_keys == frozenset() and n.pressed_keys == frozenset()


def test_a_new_burst_is_reported_again():
    m, w = map2.Mapper(name="m"), map2.Writer(name="w")
    m.link_to(m)
    m.link_to(w)
    tapper(m, "a", "b")
    tapper(m, "b", "a")
    t.push(m, "+a -a +a -a")
    assert len(loop_errors()) == 1, "one burst, one report"
    t.advance(499)
    t.push(m, "+a -a")
    assert loop_errors() == [], "the same burst"
    t.advance(500)
    t.push(m, "+a -a")
    assert len(loop_errors()) == 1


@pytest.mark.map2_session(errors="default")
def test_on_error_gets_loop_error():
    """With the production error policy the error goes through map2.on_error, with the node in ctx."""
    m = map2.Mapper(name="m")
    m.link_to(m)
    tapper(m, "a", "b")
    tapper(m, "b", "a")
    got = []
    map2.on_error(lambda exc, ctx: got.append((exc, ctx)))
    try:
        t.push(m, "+a -a")
        t.settle()
    finally:
        map2.on_error(None)
    assert len(got) == 1
    exc, ctx = got[0]
    assert isinstance(exc, map2.LoopError) and isinstance(exc, map2.Error)
    assert ctx["node"] == "m" and ctx["context"] == "Mapper 'm'"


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

def test_limit_change():
    def graph():
        a, b, w = map2.Mapper(), map2.Mapper(), map2.Writer()
        map2.link([a, b, a])
        b.link_to(w)
        for src in "1357":
            a.map(src, str(int(src) + 1))
        for src in "2468":
            b.map(src, str(int(src) + 1))
        a.nop("9")
        return a, w

    def run(a):
        t.push(a, "+1")
        errs = loop_errors()
        t.push(a, "-1")
        return errs + loop_errors()

    map2.default(max_hops=5)
    a, w = graph()
    errs = run(a)
    assert len(errs) == 1 and "'6' (press)" in str(errs[0]) and "is 5" in str(errs[0])
    out = t.drain(w)
    assert out == "+3 +5 -3 -5" and held_after(out) == set()

    map2.default(max_hops=None)
    a, w = graph()
    assert run(a) == [] and t.drain(w) == "+3 +5 +7 +9 -3 -5 -7 -9"

    for bad, exc in ((0, ValueError), (-3, ValueError), ("8", TypeError), (True, TypeError), (1.5, TypeError)):
        with pytest.raises(exc, match="max_hops"):
            map2.default(max_hops=bad)
    # a failed call changes nothing
    with pytest.raises(ValueError):
        map2.default(max_hops=4, layout="no-such-layout")
    a, w = graph()
    assert run(a) == []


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


def test_trace_shows_hops_near_the_limit(caplog):
    caplog.set_level(logging.DEBUG, logger="map2.trace")
    map2.default(max_hops=4)
    m = map2.Mapper(name="m")
    m.link_to(m)
    tapper(m, "a", "b")
    tapper(m, "b", "a")
    map2.trace()
    t.push(m, "+a -a")
    assert len(loop_errors()) == 1
    lines = [rec.getMessage() for rec in caplog.records if rec.name == "map2.trace"]
    assert any("hop 3 of max_hops=4" in line for line in lines), lines
    dropped = [line for line in lines if "dropped: hop limit reached" in line]
    assert dropped and all(line.startswith("[Mapper 'm'] +") for line in dropped), dropped
    assert not any("hop 1 " in line for line in lines if "max_hops=4" not in line)


# --- the breadth guard (map2.default(max_loop_events=...)) -------------------------------------------------------

def fan_out_cycle():
    """a -> b -> a and a -> c -> a (b, c forward): every tap a emits comes back twice, so the taps double per round."""
    a, b, c, w = map2.Mapper(name="fa"), map2.Mapper(name="fb"), map2.Mapper(name="fc"), map2.Writer(name="fw")
    a.link_to(b)
    a.link_to(c)
    b.link_to(a)
    c.link_to(a)
    a.link_to(w)
    tapper(a, "a", "b")
    tapper(a, "b", "a")
    return a, b, c, w


def test_fan_out_cycle_is_cut_by_the_budget():
    """Without the guard this is 2^32 taps (the hop limit bounds depth only): it ends fast, once reported."""
    a, b, c, w = fan_out_cycle()
    errs = []
    took = wall(lambda: (t.push(a, "+a -a"), errs.extend(loop_errors())))
    assert took < 5, took
    # one report per node; which of the nodes go over the budget varies, see test_the_budget_applies_per_burst
    over_budget = [str(e) for e in errs if "max_loop_events" in str(e)]
    nodes = [re.search(r"Mapper '(\w+)'", msg).group(1) for msg in over_budget]
    assert 1 <= len(nodes) == len(set(nodes)), over_budget
    assert all("1000" in msg for msg in over_budget)
    # on a busy machine a few events are quick enough to reach the hop limit first
    assert all("max_hops" in str(e) for e in errs if str(e) not in over_budget)
    assert held_after(t.drain(w)) == set()
    for n in (a, b, c):
        assert n.output_keys == frozenset() and n.pressed_keys == frozenset()


def test_the_budget_applies_per_burst():
    """A burst ends after 500 ms without looping events: the budget starts afresh, and is reported again.

    The guard is per node and the three nodes of the cycle run concurrently, so how many of them go over the budget
    (1 to 3) varies: what's fixed is that each node reports at most once per burst, and that every burst reports.
    """

    def reported_nodes(errs):
        nodes = [re.search(r"Mapper '(\w+)'", str(e)).group(1) for e in errs]
        assert len(nodes) == len(set(nodes)), [str(e) for e in errs]  # once per node and burst
        assert all("50" in str(e) for e in errs)
        return nodes

    map2.default(max_loop_events=50)
    a, b, c, w = fan_out_cycle()
    t.push(a, "+a -a")
    assert reported_nodes(loop_errors())
    t.advance(500)
    t.drain(w)
    t.push(a, "+a -a")
    assert reported_nodes(loop_errors()), "the second burst is reported again"
    assert held_after(t.drain(w)) == set()
    assert a.pressed_keys == frozenset() and a.output_keys == frozenset()


def test_callback_sending_two_keys_back_into_a_cycle():
    a = map2.Mapper(name="cba")
    calls = []

    def cb(key, state):
        if state == "down":
            calls.append(key)
            a.send("{f2}")
            a.send("{f2}")

    def cb2(key, state):
        if state == "down":
            a.send("{f1}")
            a.send("{f1}")

    a.map("f1", cb)
    a.map("f2", cb2)
    errs = []
    took = wall(lambda: (t.push(a, "+f1 -f1"), errs.extend(loop_errors())))
    assert took < 10, took
    assert len(errs) == 1 and "max_loop_events" in str(errs[0]), [str(e) for e in errs]
    # the calls double each round; the budget stops them long before the hop limit (2^32)
    assert len(calls) < 20000, len(calls)
    assert a.pressed_keys == frozenset() and a.output_keys == frozenset()


def test_budget_change_and_off():
    def run():
        m, w = map2.Mapper(name="m"), map2.Writer(name="w")
        m.link_to(m)
        m.link_to(w)
        tapper(m, "a", "b")
        tapper(m, "b", "a")
        t.push(m, "+a -a")
        errs = loop_errors()
        assert held_after(t.drain(w)) == set()
        return errs, m

    # a linear loop of 64 hops: the hop limit ends it, the default budget doesn't interfere
    errs, _ = run()
    assert len(errs) == 1 and "max_hops" in str(errs[0]) and "max_loop_events" not in str(errs[0])

    map2.default(max_loop_events=20)
    errs, m = run()
    assert len(errs) == 1 and "max_loop_events" in str(errs[0]) and "20" in str(errs[0]), [str(e) for e in errs]
    assert m.pressed_keys == frozenset() and m.output_keys == frozenset()

    map2.default(max_loop_events=None)
    errs, _ = run()
    assert len(errs) == 1 and "max_hops" in str(errs[0])

    # the fan-out loop is stopped by the budget only: bounded by the hop limit at 6 nodes (2^3 rounds)
    map2.default(max_hops=6, max_loop_events=None)
    a, b, c, w = fan_out_cycle()
    t.push(a, "+a -a")
    assert len(loop_errors()) >= 1
    assert held_after(t.drain(w)) == set()

    for bad, exc in ((0, ValueError), (-3, ValueError), ("8", TypeError), (True, TypeError), (1.5, TypeError)):
        with pytest.raises(exc, match="max_loop_events"):
            map2.default(max_loop_events=bad)
    # a failed call changes nothing
    map2.default(max_hops=None, max_loop_events=None)
    with pytest.raises(ValueError):
        map2.default(max_loop_events=5, layout="no-such-layout")
    errs, _ = run()
    assert len(errs) == 1 and "max_hops" in str(errs[0])


def test_normal_deep_chain_is_unaffected():
    nodes, w = chain_of(30, "d")
    for _ in range(40):
        t.push(nodes[0], "+q -q")
    assert loop_errors() == []
    out = str(t.drain(w)).split()
    assert len(out) == 80 and held_after(out) == set()


def test_legit_loop_under_budget_is_unaffected():
    """A loop of 24 hops that ends on its own passes events beyond the guard's threshold, far below the budget."""
    a, b, w = map2.Mapper(name="la"), map2.Mapper(name="lb"), map2.Writer(name="lw")
    map2.link([a, b, a])
    b.link_to(w)
    for i in range(1, 24, 2):
        a.map(f"f{i}", f"{{f{i + 1}}}")
    for i in range(2, 24, 2):
        b.map(f"f{i}", f"{{f{i + 1}}}")
    a.nop("f24")
    for _ in range(5):
        t.push(a, "+f1 -f1")
        assert loop_errors() == []
    out = str(t.drain(w)).split()
    assert len(out) == 5 * 2 * 12 and held_after(out) == set()
