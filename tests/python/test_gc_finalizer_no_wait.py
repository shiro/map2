"""Finalizers run by the cyclic GC don't wait for map2, on any thread.

The GC runs `__del__` wherever the thread happens to be, possibly while that code holds a lock map2's threads need
(threading's `_active_limbo_lock` while a thread exits, an import lock, any user lock). A map2 call in such a
finalizer that waited for a node would only end by its timeout, and a run of such finalizers would hold the lock for
as long (the stress test saw a thread stuck in `Thread._delete()` this way while map2 threads queued for the lock).
So in a GC finalizer map2 calls behave as in a callback: doing-calls are queued and return at once, wait-only calls
raise RuntimeError. Every test measures wall time and has a hard timeout.
"""

import gc
import threading
import time

import pytest

import map2
from map2 import testing as t

pytestmark = pytest.mark.timeout(30)

BIG = 10_000  # timeouts passed to the calls (ms): a call that waits for it fails the test by far
PROMPT = 0.5


class Cyclic:
    """Collected by the cyclic GC only; runs `call()` from `__del__` and records how it went."""

    def __init__(self, call, out):
        self.call, self.out, self.cycle = call, out, self

    def __del__(self):
        start = time.monotonic()
        try:
            res, err = self.call(), None
        except Exception as e:  # noqa: BLE001 - checked by the test
            res, err = None, e
        self.out.append((time.monotonic() - start, res, err))


def blocked_node(lock):
    """A Mapper whose callback for "a" blocks on `lock` (held by the test): the node is busy until it's released."""
    m = map2.Mapper(name="busy")
    entered = threading.Event()

    def cb(key, state):
        entered.set()
        with lock:
            pass

    m.map("a", cb)
    return m, entered


@pytest.mark.parametrize(
    "call, only_waits",
    [
        ("reset", False),
        ("release_all", False),
        # resets every node of the session, so what other nodes still had queued counts as dropped
        pytest.param("reset_all", False, marks=pytest.mark.map2_session(strict=False)),
        ("sync", True),
    ],
)
def test_gc_finalizer_while_holding_a_lock_the_node_needs(call, only_waits):
    lock = threading.Lock()
    with lock:
        m, entered = blocked_node(lock)
        m.send("a")
        assert entered.wait(5), "the callback never ran"
        fns = {
            "reset": lambda: m.reset(timeout=BIG),
            "release_all": lambda: m.release_all(timeout=BIG),
            "reset_all": lambda: map2.reset_all(timeout=BIG),
            "sync": lambda: m.sync(timeout=BIG),
        }
        out = []
        Cyclic(fns[call], out)
        start = time.monotonic()
        gc.collect()
        took = time.monotonic() - start
    assert len(out) == 1, "the finalizer didn't run"
    spent, res, err = out[0]
    assert took < PROMPT and spent < PROMPT, f"{call}() waited in a GC finalizer ({spent:.2f} s)"
    if only_waits:
        assert isinstance(err, RuntimeError), err
    else:
        assert err is None and res is None, (res, err)
    t.settle()


def test_gc_finalizer_on_another_user_thread():
    """Same on a thread the script started (the stress test's case: a worker's GC run while the worker held
    `_active_limbo_lock` in `Thread._delete()`, and map2 threads needed that lock)."""
    lock = threading.Lock()
    with lock:
        m, entered = blocked_node(lock)
        m.send("a")
        assert entered.wait(5)
        out = []

        def worker():
            Cyclic(lambda: m.reset(timeout=BIG), out)
            gc.collect()

        start = time.monotonic()
        th = threading.Thread(target=worker)
        th.start()
        th.join(BIG)
        took = time.monotonic() - start
    assert not th.is_alive()
    assert out and out[0][2] is None, out
    assert took < PROMPT, f"the finalizer waited ({took:.2f} s)"
    t.settle()


def test_waits_outside_gc_still_wait():
    """Outside a collection the same thread waits as before (the GC flag is cleared when the collection ends)."""
    gc.collect()
    m = map2.Mapper(name="m")
    m.send("a")
    m.sync(timeout=BIG)
    m.reset(timeout=BIG)
