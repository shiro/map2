"""Calls that wait for map2 raise map2.Timeout when the node doesn't finish in time, and return None otherwise."""

import threading

import pytest

import map2
from map2 import testing as t
from waiting import LIMIT

TINY = 50  # ms


@pytest.fixture
def blocked():
    """A mapper `nav` whose callback blocks its queue until the test releases it, and a writer `out` after it.

    Real time (not the virtual clock) blocks the callback: it waits for a threading.Event.
    """
    release = threading.Event()
    entered = threading.Event()
    nav = map2.Mapper(name="nav")
    out = map2.Writer(name="out")
    nav.link_to(out)

    def block(key, state):
        if state == "down":
            entered.set()
            release.wait(LIMIT)

    nav.map("a", block)
    nav.send("a")
    assert entered.wait(LIMIT)
    try:
        yield nav, out
    finally:
        release.set()
        t.settle()


@pytest.mark.parametrize("call", ["reset", "release_all", "sync"])
def test_node_call_raises_timeout(blocked, call):
    nav, _ = blocked
    with pytest.raises(map2.Timeout, match=rf"Mapper 'nav' didn't finish {call}\(\) within 50 ms"):
        getattr(nav, call)(timeout=TINY)


def test_timeout_is_a_map2_error_and_a_timeout_error(blocked):
    nav, _ = blocked
    with pytest.raises(map2.Error):
        nav.sync(timeout=TINY)
    with pytest.raises(TimeoutError):
        nav.sync(timeout=TINY)
    assert issubclass(map2.Timeout, map2.Error) and issubclass(map2.Timeout, TimeoutError)
    assert map2.Timeout.__module__ == "map2"


def test_wait_false_does_not_raise(blocked):
    nav, _ = blocked
    assert nav.reset(wait=False) is None
    assert nav.release_all(wait=False) is None


def test_reset_all_raises_timeout(blocked):
    # names the first node that didn't finish: on a busy machine that can be one of an earlier test
    with pytest.raises(map2.Timeout, match=r"'.+' didn't finish reset\(\) \(map2\.reset_all\(\)\) within 50 ms"):
        map2.reset_all(timeout=TINY)


def test_shutdown_returns_after_its_timeout():
    release, returned = threading.Event(), []
    m, started = map2.Mapper(), threading.Event()
    m.map("a down", lambda: (started.set(), release.wait(LIMIT), returned.append(1)) and None)
    m.send("a")
    assert started.wait(LIMIT)
    map2.shutdown(timeout=TINY)
    assert not returned
    release.set()


@pytest.mark.parametrize("call", ["flush", "release_all"])
def test_writer_call_raises_timeout(call):
    """A timeout of 0 with a long queue in front: the writer can't have written it all by the time it is checked."""
    w = map2.Writer(name="slowout")
    w.send("{a down}{a up}" * 20000)
    with pytest.raises(map2.Timeout, match=rf"Writer 'slowout' didn't finish {call}\(\) within 0 ms"):
        getattr(w, call)(timeout=0)
    t.settle()


def test_every_changed_call_returns_none_on_success():
    m = map2.Mapper(name="ok")
    w = map2.Writer(name="okw")
    m.link_to(w)
    assert m.reset() is None
    assert m.release_all() is None
    assert m.sync() is None
    assert m.reset(wait=False) is None
    assert map2.reset_all() is None
    assert w.flush() is None
    assert w.release_all() is None


def test_settle_timeout_is_a_timeout():
    assert issubclass(t.SettleTimeout, map2.Timeout)
    assert t.SettleTimeout.__module__ == "map2.testing"


def test_sync_and_flush_raise_in_a_callback():
    m = map2.Mapper(name="cb")
    w = map2.Writer(name="cbw")
    m.link_to(w)
    seen = {}

    def cb(key, state):
        if state != "down":
            return None
        for name, call in (("sync", lambda: m.sync(timeout=30000)), ("flush", lambda: w.flush(timeout=30000))):
            try:
                call()
                seen[name] = None
            except RuntimeError as e:
                seen[name] = str(e)
        return None

    m.map("a", cb)
    t.push(m, "+a -a")
    t.settle()
    assert seen["sync"].startswith("sync() can't wait inside a callback")
    assert seen["flush"].startswith("flush() can't wait inside a callback")


def test_reset_in_a_callback_returns_none_and_takes_effect():
    m = map2.Mapper(name="cbreset")
    w = map2.Writer(name="cbresetw")
    m.link_to(w)
    seen = []

    def cb(key, state):
        if state == "down":
            m.press("x")
            seen.append(m.reset(timeout=30000))
            seen.append(m.release_all(timeout=30000))
            seen.append(map2.reset_all(timeout=30000))
            seen.append(w.release_all(timeout=30000))
        return None

    m.map("a", cb)
    t.push(m, "+a -a")
    t.settle()
    assert seen == [None, None, None, None]
    assert t.drain(w) == "+x -x"
    assert m.output_keys == frozenset()
