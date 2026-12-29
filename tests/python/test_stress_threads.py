"""Stress: user threads, GC finalizers that call map2, callbacks, hotplug and shutdown, all at once. Must not hang.

If a worker hangs, the failure shows each thread's ops in flight, Python stacks and kernel wait channels; run with
MAP2_DEBUG_STACKS=1 to add every thread's Rust stack."""

import asyncio
import faulthandler
import gc
import os
import random
import tempfile
import threading
import time

import pytest

import map2
from map2 import testing as t
from waiting import LIMIT

pytestmark = pytest.mark.timeout(300)


class Fin:
    """Calls random map2 methods from __del__, wherever the GC or a decref happens to run it."""

    nodes = []

    def __init__(self, rnd):
        self.rnd = rnd
        self.cycle = self  # needs the cyclic GC

    def __del__(self):
        poke(self.rnd, self.nodes, nested=True)


OPS = {}  # thread name -> stack of (op, start time) currently executing in it (nested: finalizers/callbacks)
POKES = [0]  # pokes started, on any thread


def poke(rnd, nodes, nested=False):
    if not nodes or (nested and rnd.random() < 0.7):  # callbacks/finalizers poke only some of the time: links form cycles
        return
    a, b = rnd.choice(nodes), rnd.choice(nodes)
    op = rnd.randrange(18)
    stack = OPS.setdefault(threading.current_thread().name, [])
    stack.append((op, time.monotonic()))
    POKES[0] += 1
    time.sleep(0.001)  # pacing: every op (worker, callback, finalizer) yields; this tests hangs, not throughput
    try:
        _poke(rnd, nodes, a, b, op)
    finally:
        stack.pop()


def take(items, rnd):
    """Removes a random item (the oldest without `rnd`) of a list shared between threads; None if it's empty.

    A lock alone doesn't do: a GC finalizer running between the length check and the pop, on this very thread
    (the lock is reentrant for that), may empty the list, so the IndexError is what says "nothing to take"."""
    with SHARED:
        try:
            return items.pop(rnd.randrange(len(items)) if rnd else 0)
        except (IndexError, ValueError):  # empty (randrange(0) is a ValueError)
            return None


def _poke(rnd, nodes, a, b, op):
    try:
        if op == 0:
            a.unlink_all()  # one outgoing link per node, so cycles stay but events don't multiply per hop
            a.link_to(b)
        elif op == 1:
            a.unlink_to(b)
        elif op == 2:
            a.map("a", make_cb(rnd))
        elif op == 3:
            a.clear_mappings()
        elif op == 4:
            a.sync(timeout=200)
        elif op == 5:
            a.reset(timeout=200)
        elif op == 6:
            map2.reset_all(timeout=200)
        elif op == 7:
            a.send("a")
        elif op == 8:
            _ = a.next, a.prev, a.state()
        elif op == 9:
            a.unlink_all()
        elif op == 10:
            a.unlink_all()
            a.insert_after(b)
        elif op == 11:
            Fin(rnd)
            gc.collect()
        elif op == 12:
            a.map("b", make_async_cb(rnd) if ASYNC[0] else make_cb(rnd))
            a.send("b")
        elif op == 13:
            dev = t.add_device(f"Stress {rnd.randrange(3)}")
            with SHARED:
                DEVS.append(dev)
        elif op == 14:
            dev = take(DEVS, rnd)
            if dev:
                dev.unplug()
        elif op == 15 and CREATED.append(1) is None and len(CREATED) < 40:
            r = map2.Reader(filter=lambda info: (Fin(rnd), poke(rnd, nodes), True)[2])
            r.on_connect(lambda dev: (poke(rnd, nodes), Fin(rnd))[1])
            r.link_to(a)
            with SHARED:
                READERS.append(r)
            old = take(READERS, None) if len(READERS) > 4 else None
            if old:
                old.close()
        elif op == 16:
            map2.shutdown(timeout=300)
        else:
            with SHARED:
                target = rnd.choice(READERS) if READERS else a
                have_devs = bool(DEVS)
            if have_devs:
                t.push(target, "+a -a")
    except (ValueError, TypeError, map2.Error, RuntimeError):
        pass


def os_threads():
    """Every OS thread of the process (Rust ones too) with what the kernel says it's waiting in (no ptrace needed)."""
    names = {th.native_id: th.name for th in threading.enumerate()}
    lines = []
    for tid in sorted(os.listdir("/proc/self/task"), key=int):
        try:
            with open(f"/proc/self/task/{tid}/comm") as f:
                comm = f.read().strip()
            with open(f"/proc/self/task/{tid}/wchan") as f:
                wchan = f.read()
            with open(f"/proc/self/task/{tid}/stat") as f:
                state = f.read().rsplit(")", 1)[1].split()[0]
        except OSError:
            continue
        lines.append(f"  {tid} {names.get(int(tid), comm)} {state} {wchan}")
    return "OS threads:\n" + "\n".join(lines)


def hang_report():
    """What every thread is doing: ops in flight (sampled twice), Python stacks, kernel wait channels and, with
    MAP2_DEBUG_STACKS=1 set before map2 was imported, the Rust stacks."""

    def in_flight():
        now = time.monotonic()
        return {n: [(op, round(now - t, 2)) for op, t in list(s)] for n, s in list(OPS.items()) if s}

    ops, pokes = in_flight(), POKES[0]
    time.sleep(1)
    out = [f"ops in flight (op, seconds): {ops}; 1 s later: {in_flight()}; pokes meanwhile: {POKES[0] - pokes}"]
    with tempfile.TemporaryFile("w+") as f:
        faulthandler.dump_traceback(f, all_threads=True)
        f.seek(0)
        out.append(f.read())
    out.append(os_threads())
    if os.environ.get("MAP2_DEBUG_STACKS"):
        from map2 import map2 as native

        out.append("Rust stacks:\n" + native._debug_dump_stacks())
    return "\n".join(out)


SHARED = threading.RLock()  # guards DEVS and READERS (every worker and finalizer touches them; reentrant: a GC finalizer can run inside the block)
DEVS = []
CREATED = []  # caps Readers: a filter that creates Readers would fork-bomb threads
READERS = []
ASYNC = [False]  # whether op 12 maps async def callbacks


def make_async_cb(rnd):
    """Pokes from the coroutine (loop thread) and from the loop's executor."""
    fin = Fin(rnd)

    async def cb(key, state):
        _ = fin
        poke(rnd, Fin.nodes, nested=True)
        await asyncio.sleep(0)
        if rnd.random() < 0.3:
            await asyncio.to_thread(poke, rnd, Fin.nodes, True)
        Fin(rnd)
        return None

    return cb


def make_cb(rnd):
    fin = Fin(rnd)

    def cb(key, state):
        _ = fin
        poke(rnd, Fin.nodes, nested=True)
        Fin(rnd)
        return None

    return cb


# strict=False: events sent to nodes the random map2.shutdown() closed count as dropped
@pytest.mark.map2_session(errors="default", strict=False)
@pytest.mark.parametrize("callbacks", ["sync", "async"])
def test_threads_finalizers_and_callbacks_together(callbacks):
    old = gc.get_threshold()
    gc.set_threshold(3, 2, 2)
    faulthandler.dump_traceback_later(45, exit=False)
    ASYNC[0] = callbacks == "async"
    CREATED.clear()
    OPS.clear()
    # random links form fan-out cycles: with the default limit (64 hops) one event can multiply into millions
    map2.default(max_hops=8)
    try:
        Fin.nodes = [map2.Mapper(name=f"n{i}") for i in range(6)]
        for i, n in enumerate(Fin.nodes):
            rnd = random.Random(id(n))
            n.map("a", make_async_cb(rnd) if ASYNC[0] and i % 2 else make_cb(rnd))
        stop = time.monotonic() + 6
        progress = [0] * 4

        def worker(i):
            rnd = random.Random(i)
            while time.monotonic() < stop:
                poke(rnd, Fin.nodes)
                progress[i] += 1

        threads = [threading.Thread(target=worker, args=(i,), name=f"worker{i}", daemon=True) for i in range(4)]
        for th in threads:
            th.start()
        for th in threads:
            th.join(LIMIT)
        if any(th.is_alive() for th in threads):
            pytest.fail(f"a worker hung (progress {progress})\n{hang_report()}")
        Fin.nodes = []
        for r in READERS:
            r.close()
        READERS.clear()
        DEVS.clear()
        gc.collect()
    finally:
        ASYNC[0] = False
        map2.default(max_hops=None)
        faulthandler.cancel_dump_traceback_later()
        gc.set_threshold(*old)
