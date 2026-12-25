"""Stress: user threads, GC finalizers that call map2, callbacks, hotplug and shutdown, all at once. Must not hang.

If it hangs, faulthandler dumps every thread's stack to stderr before the pytest timeout."""

import asyncio
import faulthandler
import gc
import random
import threading
import time

import pytest

import map2
from map2 import testing as t

pytestmark = pytest.mark.timeout(60)


class Fin:
    """Calls random map2 methods from __del__, wherever the GC or a decref happens to run it."""

    nodes = []

    def __init__(self, rnd):
        self.rnd = rnd
        self.cycle = self  # needs the cyclic GC

    def __del__(self):
        poke(self.rnd, self.nodes)


def poke(rnd, nodes):
    if not nodes:
        return
    a, b = rnd.choice(nodes), rnd.choice(nodes)
    op = rnd.randrange(18)
    try:
        if op == 0:
            a.link_to(b)
        elif op == 1:
            a.unlink_to(b)
        elif op == 2:
            a.map("a", make_cb(rnd))
        elif op == 3:
            a.clear_mappings()
        elif op == 4:
            a.sync(timeout=0.2)
        elif op == 5:
            a.reset(timeout=0.2)
        elif op == 6:
            map2.reset_all(timeout=0.2)
        elif op == 7:
            a.send("a")
        elif op == 8:
            _ = a.next, a.prev, a.state()
        elif op == 9:
            a.unlink_all()
        elif op == 10:
            a.insert_after(b)
        elif op == 11:
            Fin(rnd)
            gc.collect()
        elif op == 12:
            a.map("b", make_async_cb(rnd) if ASYNC[0] else make_cb(rnd))
            a.send("b")
        elif op == 13:
            dev = t.add_device(f"Stress {rnd.randrange(3)}")
            DEVS.append(dev)
        elif op == 14 and DEVS:
            DEVS.pop(rnd.randrange(len(DEVS))).unplug()
        elif op == 15 and CREATED.append(1) is None and len(CREATED) < 40:
            r = map2.Reader(filter=lambda info: (Fin(rnd), poke(rnd, nodes), True)[2])
            r.on_connect(lambda dev: (poke(rnd, nodes), Fin(rnd))[1])
            r.link_to(a)
            READERS.append(r)
            if len(READERS) > 4:
                READERS.pop(0).close()
        elif op == 16:
            map2.shutdown(timeout=0.3)
        else:
            if DEVS:
                t.push(rnd.choice(READERS) if READERS else a, "+a -a")
    except (ValueError, TypeError, map2.Error, RuntimeError):
        pass


DEVS = []
CREATED = []  # caps Readers: a filter that creates Readers would fork-bomb threads
READERS = []
ASYNC = [False]  # whether op 12 maps async def callbacks


def make_async_cb(rnd):
    """Pokes from the coroutine (loop thread) and from the loop's executor."""
    fin = Fin(rnd)

    async def cb(key, state):
        _ = fin
        poke(rnd, Fin.nodes)
        await asyncio.sleep(0)
        if rnd.random() < 0.3:
            await asyncio.to_thread(poke, rnd, Fin.nodes)
        Fin(rnd)
        return None

    return cb


def make_cb(rnd):
    fin = Fin(rnd)

    def cb(key, state):
        _ = fin
        poke(rnd, Fin.nodes)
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

        threads = [threading.Thread(target=worker, args=(i,), daemon=True) for i in range(4)]
        for th in threads:
            th.start()
        for th in threads:
            th.join(timeout=25)
        assert not any(th.is_alive() for th in threads), f"a worker hung (progress {progress})"
        Fin.nodes = []
        for r in READERS:
            r.close()
        READERS.clear()
        DEVS.clear()
        gc.collect()
    finally:
        ASYNC[0] = False
        faulthandler.cancel_dump_traceback_later()
        gc.set_threshold(*old)
