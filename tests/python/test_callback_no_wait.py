"""In a callback, map2 calls never wait: they are applied in order and return at once.

For every kind of code map2 calls (mapping callbacks, hotplug callbacks, window callbacks, device filters,
on_shutdown hooks, the on_error handler, logging handlers), every call that waits outside a callback is made from
inside it with a large timeout. No call may wait for a map2 thread (`Waits` counts that), and its effects must show
up in order once the callback returned. Calls that do something return None. Calls that only wait (sync(), Writer.flush(),
settle(), map2.wait()) raise RuntimeError.
"""

import errno
import logging
import time

import pytest

import map2
from map2 import testing as t
from waiting import Waits, eventually

# timeouts passed to the calls (ms); above Calls.LONGEST, or a call that waits after all gives up before it is noticed
BIG = 120_000

RETURNS_NONE = {
    "m.release_all", "m.reset", "m2.release_all", "m2.reset", "self.reset", "self.release_all", "w2.release_all",
    "reset_all",
}
ONLY_WAIT = {"settle", "wait", "m.sync", "m2.sync", "self.sync", "w2.flush", "w.flush", "a->b.sync", "a->a.sync", "b->a.sync", "b->b.sync",
             "x->y.sync", "y->x.sync"}


class Calls:
    """Records (name, waits, result, exception) of each call."""

    LONGEST = 60  # seconds, for a wait that isn't counted; no call takes that long, also on a very busy machine

    def __init__(self):
        self.log = []
        self.slow = []

    def __call__(self, name, fn):
        start = time.monotonic()
        with Waits() as waits:
            try:
                res, err = fn(), None
            except Exception as e:  # noqa: BLE001 - recorded and checked by the test
                res, err = None, e
        if time.monotonic() - start > self.LONGEST:
            self.slow.append(name)
        self.log.append((name, waits.count, res, err))
        return res

    def check(self):
        assert self.log, "the callback never ran"
        waited = [n for n, waits, _, _ in self.log if waits]
        assert not waited, f"calls waited in a callback: {waited}"
        assert not self.slow, f"calls took more than {self.LONGEST} s in a callback: {self.slow}"
        by_name = {n: (r, e) for n, _, r, e in self.log}
        for name in ONLY_WAIT & by_name.keys():
            _, err = by_name[name]
            assert isinstance(err, RuntimeError) and "callback" in str(err), (name, err)
        unexpected = [(n, e) for n, _, _, e in self.log if e is not None and n not in ONLY_WAIT]
        assert not unexpected, unexpected
        wrong = [(n, r) for n, _, r, _ in self.log if n in RETURNS_NONE and r is not None]
        assert not wrong, wrong


class Graph:
    """kbd -> r -> m -> w; m2 -> w; a separate writer w2 for direct sends."""

    def __init__(self):
        self.kbd = t.add_device("Graph Keyboard", path="/dev/input/event900")
        self.r = map2.Reader(name="r", filter=self.kbd.path)
        self.m, self.m2 = map2.Mapper(name="m"), map2.Mapper(name="m2")
        self.w, self.w2 = map2.Writer(name="w"), map2.Writer(name="w2")
        map2.link([self.r, self.m, self.w])
        self.m2.link_to(self.w)
        self.m2.map("z", "q")
        t.settle()
        self.dev = self.r.devices[0]
        self.dev.ungrab()
        t.settle()
        assert not self.kbd.grabbed


@pytest.fixture
def g():
    return Graph()


def exercise(g, calls, self_node=None):
    """Every waiting call, aimed at the node running the callback (`self_node`), at other nodes, writers,
    devices and readers. Effects checked by `check_effects`."""
    calls("m.press", lambda: g.m.press("x"))
    calls("m.release_all", lambda: g.m.release_all(timeout=BIG))
    calls("m.sync", lambda: g.m.sync(timeout=BIG))
    calls("m.reset", lambda: g.m.reset(timeout=BIG))
    calls("m2.release_all", lambda: g.m2.release_all(timeout=BIG))
    calls("m2.sync", lambda: g.m2.sync(timeout=BIG))
    calls("m2.reset", lambda: g.m2.reset(timeout=BIG))
    if self_node is not None:
        calls("self.sync", lambda: self_node.sync(timeout=BIG))
        calls("self.reset", lambda: self_node.reset(timeout=BIG))
        calls("self.release_all", lambda: self_node.release_all(timeout=BIG))
    for name, node in (("m", g.m), ("m2", g.m2)):
        snap = calls(f"{name}.snapshot", node.snapshot)
        calls(f"{name}.clear_mappings", node.clear_mappings)
        calls(f"{name}.restore", lambda node=node, snap=snap: node.snapshot(snap))
    calls("w2.send", lambda: g.w2.send("{y down}"))
    calls("w2.release_all", lambda: g.w2.release_all(timeout=BIG))
    calls("w2.flush", lambda: g.w2.flush(timeout=BIG))
    calls("w.flush", lambda: g.w.flush(timeout=BIG))
    calls("reset_all", lambda: map2.reset_all(timeout=BIG))
    calls("dev.grab", lambda: g.dev.grab())
    calls("dev.ungrab", lambda: g.dev.ungrab())
    calls("r.grab", lambda: g.r.grab(immediately=True))
    calls("r.ungrab", lambda: g.r.ungrab())
    calls("dev.grab_immediately", lambda: g.dev.grab(immediately=True))
    calls("settle", lambda: t.settle(timeout=BIG))
    calls("wait", lambda: map2.wait(timeout=BIG))


def check_effects(g, calls):
    t.settle()
    calls.check()
    assert t.drain(g.w) == "+x -x", "press then release_all of m, in order"
    assert t.drain(g.w2) == "+y -y", "send then release_all of w2, in order"
    assert g.kbd.grabbed and g.dev.grabbed, "the last grab call wins"
    assert g.m2.snapshot() is not None
    t.push(g.m2, "z")
    t.settle()
    assert t.drain(g.w) == "q", "the restored mappings are in place"


def once(g, calls, self_node=None):
    """A callback (any signature) that exercises everything the first time it runs."""
    ran = []

    def cb(*_args, **_kwargs):
        if not ran:
            ran.append(True)
            exercise(g, calls, self_node)
        return None

    return cb


# --- mapping callbacks ----------------------------------------------------------------------------------

def _trigger_node(kind, cb):
    """A node with `cb` mapped (`kind`), linked to its own writer; returns (node, events that call cb)."""
    if kind == "key":
        node = map2.Mapper()
        node.map("f1", cb)
        events = "+f1 -f1"
    elif kind == "fallback":
        node = map2.Mapper()
        node.map_fallback(cb)
        events = "+q -q"
    elif kind == "relative":
        node = map2.Mapper()
        node.map_relative(cb)
        events = "rel:x:5"
    elif kind == "absolute":
        node = map2.Mapper()
        node.map_absolute(cb)
        events = "abs:x:5"
    elif kind == "modifier":
        node = map2.ModifierMapper("tab")
        node.map("a", cb)
        events = "+tab +a -a -tab"
    elif kind == "chord":
        node = map2.ChordMapper()
        node.map(["c", "d"], cb)
        events = "+c +d -c -d"
    elif kind == "text":
        node = map2.TextMapper()
        node.map("btw", cb)
        events = "b t w"
    else:
        raise AssertionError(kind)
    node.link_to(map2.Writer())
    return node, events


@pytest.mark.parametrize("kind", ["key", "fallback", "relative", "absolute", "modifier", "chord", "text"])
def test_mapping_callbacks(g, kind):
    calls = Calls()
    holder = {}
    node, events = _trigger_node(kind, lambda *a, **k: holder["cb"](*a, **k))
    holder["cb"] = once(g, calls, self_node=node)
    t.push(node, events)
    t.settle()
    t.run_timers()
    check_effects(g, calls)


def test_callback_of_the_mapper_itself(g):
    calls = Calls()
    g.m.map("f1", once(g, calls, self_node=g.m))
    t.push(g.r, "+f1 -f1")
    check_effects(g, calls)


def test_two_nodes_whose_callbacks_call_each_other(g):
    a, b = map2.Mapper(name="a"), map2.Mapper(name="b")
    out = map2.Writer()
    a.link_to(out)
    b.link_to(out)
    calls = Calls()
    order = []

    def on_a(key, state):
        if state != "down":
            return None
        order.append("a")
        calls("a->b.send", lambda: b.send("{f2}"))
        calls("a->b.sync", lambda: b.sync(timeout=BIG))
        calls("a->b.reset", lambda: b.reset(timeout=BIG))
        calls("a->a.sync", lambda: a.sync(timeout=BIG))
        calls("a->b.tap", lambda: b.tap("x"))
        return None

    def on_b(key, state):
        if state != "down":
            return None
        order.append("b")
        calls("b->a.sync", lambda: a.sync(timeout=BIG))
        calls("b->a.reset", lambda: a.reset(timeout=BIG))
        calls("b->a.tap", lambda: a.tap("y"))
        calls("b->b.sync", lambda: b.sync(timeout=BIG))
        return None

    a.map("f1", on_a)
    b.map("f2", on_b)
    t.push(a, "+f1 -f1")
    t.settle()
    calls.check()
    assert order == ["a", "b"]
    assert sorted(t.drain(out), key=str) == sorted(t.ev("x y"), key=str)


# --- hotplug callbacks ------------------------------------------------------------------------------------

def test_reader_on_connect(g):
    calls = Calls()
    other = map2.Reader(filter={"name": "Hotplug Keyboard"})
    other.on_connect(once(g, calls))
    plugged = t.add_device("Hotplug Keyboard")
    t.settle()
    check_effects(g, calls)
    assert [d.path for d in other.devices] == [plugged.path]


def test_reader_on_connect_for_devices_already_open(g):
    """on_connect() calls the callback right away (on the calling thread) for devices already open."""
    calls = Calls()
    g.r.on_connect(once(g, calls, self_node=None))
    check_effects(g, calls)


def test_reader_on_disconnect(g):
    calls = Calls()
    plugged = t.add_device("Hotplug Keyboard")
    other = map2.Reader(filter={"name": "Hotplug Keyboard"})
    other.on_disconnect(once(g, calls))
    plugged.unplug()
    t.settle()
    check_effects(g, calls)


def test_device_on_disconnect(g):
    calls = Calls()
    plugged = t.add_device("Hotplug Keyboard")
    other = map2.Reader(filter={"name": "Hotplug Keyboard"})
    other.devices[0].on_disconnect(once(g, calls))
    plugged.unplug()
    t.settle()
    check_effects(g, calls)


def test_watcher_on_connect_and_on_disconnect(g):
    for which in ("on_connect", "on_disconnect"):
        calls = Calls()
        watcher = map2.Watcher(filter={"name": "Watched"})
        getattr(watcher, which)(once(g, calls))
        plugged = t.add_device("Watched")
        t.settle()
        plugged.unplug()
        t.settle()
        check_effects(g, calls)
        watcher.close()
        g.dev.ungrab()
        t.settle()


def test_device_grab_in_on_connect_does_not_wait():
    """Regression: device.grab() in Reader.on_connect waited (2 s) for the device task, which holds the device's
    events back until on_connect returns."""
    reader = map2.Reader(filter={"name": "Grab Me"}, grab=False)
    w = map2.Writer()
    reader.link_to(w)
    calls = Calls()

    def on_connect(device):
        calls("device.grab", lambda: device.grab(immediately=True))

    reader.on_connect(on_connect)
    kbd = t.add_device("Grab Me")
    t.settle()
    calls.check()
    assert kbd.grabbed
    kbd.write("a")
    t.settle()
    assert t.drain(w) == "a"


def test_readers_whose_on_connect_grab_each_others_devices():
    ra = map2.Reader(name="ra", filter={"name": "Kbd A"}, grab=False)
    rb = map2.Reader(name="rb", filter={"name": "Kbd B"}, grab=False)
    calls = Calls()

    def grab_all(device):
        for reader in (ra, rb):
            for d in reader.devices:
                calls(f"{reader.name}.grab", lambda d=d: d.grab(immediately=True))
            calls(f"{reader.name}.reader_grab", lambda reader=reader: reader.grab(immediately=True))

    ra.on_connect(grab_all)
    rb.on_connect(grab_all)
    a = t.add_device("Kbd A")
    b = t.add_device("Kbd B")
    t.settle()
    calls.check()
    assert a.grabbed and b.grabbed


# --- window callbacks -------------------------------------------------------------------------------------

@pytest.mark.parametrize("event", ["focus", "blur"])
def test_window_callbacks(g, event):
    calls = Calls()
    win = map2.Window()
    win.on(event, once(g, calls))
    t.focus("kitty")
    t.settle()
    t.blur()
    check_effects(g, calls)
    win.close()


# --- device filters ---------------------------------------------------------------------------------------

def test_device_filter_callable(g):
    calls = Calls()
    seen = []
    run = once(g, calls)

    def device_filter(info):
        seen.append(info.name)
        run()
        return info.name == "Filtered"

    reader = map2.Reader(filter=device_filter)  # called for the devices present, on the reader thread
    t.add_device("Filtered")  # and on hotplug
    t.settle()
    check_effects(g, calls)
    assert "Filtered" in seen and [d.name for d in reader.devices] == ["Filtered"]


# --- on_shutdown hooks, on_error handler, logging handlers ------------------------------------------------

def test_on_shutdown_hook(g):
    calls = Calls()
    active = [True]
    run = once(g, calls)

    @map2.on_shutdown
    def hook():  # hooks can't be removed: it does nothing after this test
        if active[0]:
            run()

    try:
        map2.shutdown()
    finally:
        active[0] = False
    t.settle()
    calls.check()
    assert t.drain(g.w2) == "+y -y"
    assert g.w2.closed and g.r.closed


@pytest.mark.map2_session(errors="default")
def test_on_error_handler(g):
    calls = Calls()
    handled = []
    run = once(g, calls)

    def handler(exc, ctx):
        handled.append(str(exc))
        run()

    previous = map2.on_error(handler)
    try:
        g.m.map("f9", lambda key, state: 1 / 0 if state == "down" else None)
        t.push(g.r, "+f9 -f9")
        check_effects(g, calls)
    finally:
        map2.on_error(previous)
    assert handled and "division" in handled[0]


def test_logging_handler(g):
    calls = Calls()
    run = once(g, calls)
    records = []

    class Handler(logging.Handler):
        def emit(self, record):
            records.append(record.getMessage())
            run()

    handler = Handler()
    logger = logging.getLogger("map2")
    logger.addHandler(handler)
    try:
        map2.Reader(filter={"name": "Busy"})
        t.add_device("Busy", open_errno=errno.EBUSY)  # opening fails on the reader thread: a warning
        t.settle()
        check_effects(g, calls)
    finally:
        logger.removeHandler(handler)
    assert any("Busy" in r or "event" in r for r in records), records


# --- calls that end things ----------------------------------------------------------------------------------

def test_close_calls_in_a_callback(g):
    calls = Calls()
    plugged = t.add_device("Closable")
    other = map2.Reader(filter={"name": "Closable"})
    other.link_to(g.w)
    other_dev = other.devices[0]

    def cb(key, state):
        if state != "down":
            return None
        calls("w2.send", lambda: g.w2.send("{y down}"))
        calls("w2.close", lambda: g.w2.close(timeout=BIG))
        calls("dev.close", g.dev.close)
        calls("other.close", other.close)
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1 -f1")
    t.settle()
    calls.check()
    assert g.w2.closed
    assert t.drain(g.w2) == "+y -y", "close releases what the writer holds, after what was queued"
    assert not g.dev.connected and not other_dev.connected
    assert other.closed
    assert other.next == []
    assert not plugged.grabbed


def test_reader_created_in_a_callback(g):
    calls = Calls()
    made = []
    t.add_device("Late Keyboard")

    def cb(key, state):
        if state == "down":
            made.append(calls("Reader()", lambda: map2.Reader(filter={"name": "Late Keyboard"})))
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1 -f1")
    t.settle()
    calls.check()
    eventually(lambda: [d.name for d in made[0].devices] == ["Late Keyboard"])


def test_shutdown_in_a_callback(g):
    calls = Calls()

    def cb(key, state):
        if state == "down":
            calls("w2.send", lambda: g.w2.send("{y down}"))
            calls("shutdown", lambda: map2.shutdown(timeout=BIG))
        return None

    g.m.map("f1", cb)
    t.push(g.r, "+f1")
    t.settle()  # the shutdown runs on its own thread; settle() waits for it
    calls.check()
    assert g.r.closed and g.w.closed and g.w2.closed
    assert t.drain(g.w2) == "+y -y"
