"""Callbacks run on map2's runtime threads: a blocked callback must not stall other nodes, and every node keeps
its event order while callbacks of several nodes run at the same time."""

import threading
import time

import map2
from map2 import testing as t


def wait_for(cond, timeout=5.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if cond():
            return True
        time.sleep(0.002)
    return cond()


def test_blocked_callbacks_dont_stall_other_nodes():
    # more blocked callbacks than the runtime has worker threads
    release = threading.Event()
    started = []
    blocked = []
    for i in range(12):
        m = map2.Mapper(name=f"blocked {i}")

        def cb(key, state, i=i):
            if state == "down":
                started.append(i)
                release.wait(10)

        m.map("x", cb)
        blocked.append(m)
        t.push(m, "+x")

    m, w = map2.Mapper(), map2.Writer()
    m.map("a", "b")
    map2.link([m, w])
    try:
        assert wait_for(lambda: len(started) == len(blocked)), started
        t.push(m, "+a -a")
        assert wait_for(lambda: t.peek(w) == "+b -b"), t.peek(w)
    finally:
        release.set()
    t.settle()
    assert t.drain(w) == "+b -b"


def test_parallel_callbacks_keep_per_node_order():
    chains = []
    for i in range(4):
        m, w = map2.Mapper(name=f"m{i}"), map2.Writer(name=f"w{i}")
        calls = []

        def cb(key, state, calls=calls):
            calls.append((key, state))
            # give the other nodes' callbacks a chance to interleave
            time.sleep(0)
            return True

        for k in "abcd":
            m.map(k, cb)
        map2.link([m, w])
        chains.append((m, w, calls))

    seq = " ".join(f"+{k} -{k}" for k in "abcd" * 10)
    for m, _, _ in chains:
        t.push(m, seq)
    t.settle()
    for _, w, calls in chains:
        assert t.drain(w) == seq
        assert calls == [(e[1:], "down" if e[0] == "+" else "up") for e in seq.split()]


def test_callback_waiting_for_the_gil():
    # the main thread holds the GIL (busy in Python) while events arrive: the callbacks wait and run afterwards
    m, w = map2.Mapper(), map2.Writer()
    m.map("a", lambda key, state: "x" if state == "down" else None)
    map2.link([m, w])
    t.push(m, "+a -a " * 20)
    end = time.monotonic() + 0.05
    n = 0
    while time.monotonic() < end:
        n += 1
    t.settle()
    assert t.drain(w) == "+x -x " * 20
