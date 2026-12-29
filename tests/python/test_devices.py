"""Devices, Reader groups, Watcher, filters and hotplug (D1-D3, D13) on map2.testing's fake device hub."""

import gc
import re
import subprocess
import sys
import threading
import time
import weakref

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT, eventually


@pytest.fixture
def kbd():
    return t.add_device("Fake Keyboard", vendor=0x1234, product=0x5678)


@pytest.fixture
def mouse():
    return t.add_device("Fake Mouse", kind="mouse", vendor=0x046D)


def read_chain(**reader_kwargs):
    r, w = map2.Reader(**reader_kwargs), map2.Writer()
    map2.link([r, w])
    t.settle()
    return r, w


# --- DeviceInfo / list_devices ----------------------------------------------------------------------------

def test_device_info_fields(kbd):
    info = kbd.info
    assert isinstance(info, map2.DeviceInfo)
    assert info.path == kbd.path
    assert info.name == "Fake Keyboard"
    assert (info.vendor, info.product) == (0x1234, 0x5678)
    assert "keyboard" in info.kind


def test_list_devices_filters(kbd, mouse):
    assert {i.name for i in map2.list_devices()} == {"Fake Keyboard", "Fake Mouse"}
    assert [i.name for i in map2.list_devices({"kind": "mouse"})] == ["Fake Mouse"]
    assert [i.name for i in map2.list_devices(re.compile("Key"))] == ["Fake Keyboard"]
    assert [i.name for i in map2.list_devices(lambda i: i.vendor == 0x046D)] == ["Fake Mouse"]
    assert [i.name for i in map2.list_devices({"vendor": 0x1234})] == ["Fake Keyboard"]


# --- Reader filters ---------------------------------------------------------------------------------------

@pytest.mark.parametrize(
    "kwargs",
    [
        lambda k: {"filter": k.path},
        lambda k: {"filter": [k.path]},
        lambda k: {"filter": re.compile("Keyboard")},
        lambda k: {"filter": {"name": "Fake Keyboard"}},
        lambda k: {"filter": lambda info: info.vendor == 0x1234},
        lambda k: {"filter": {"kind": "keyboard"}},
        lambda k: {"filter": {"kind": "keyboard", "vendor": 0x1234}},
        lambda k: {"filter": {"path": k.path}, "name": "Fake Keyboard"},  # name= is the node name
    ],
    ids=["path", "list", "regex", "dict", "callable", "kind", "and", "node_name"],
)
def test_reader_receives_only_from_matching_devices(kbd, mouse, kwargs):
    r, w = read_chain(**kwargs(kbd))
    assert [d.name for d in r.devices] == ["Fake Keyboard"]
    kbd.write("a")
    mouse.write("rel:x:5")
    t.settle()
    assert t.drain(w) == "a"


@pytest.mark.parametrize(
    "kwargs, exc, match",
    [
        ({"patterns": ["/dev/input/x"]}, TypeError, "'patterns'"),
        ({"filters": ["/dev/input/x"]}, TypeError, "'filters'"),
        ({"node_name": "x"}, TypeError, "'node_name'"),
        ({"nmae": "x"}, TypeError, "nmae"),
        ({"filter": {"nmae": "x"}}, TypeError, "nmae"),
        ({"filter": {}}, TypeError, "empty"),
        ({"filter": 5}, TypeError, None),
        ({"grab": "sometimes"}, TypeError, "grab"),
    ],
)
def test_reader_rejects_bad_kwargs(kwargs, exc, match):
    with pytest.raises(exc, match=match):
        map2.Reader(**kwargs)


@pytest.mark.parametrize("key, value", [("kind", "keyboard"), ("vendor", 0x1234), ("product", 1), ("path", "/x")])
@pytest.mark.parametrize("make", [map2.Reader, map2.Watcher, map2.list_devices, map2.Device.open],
                         ids=["Reader", "Watcher", "list_devices", "Device.open"])
def test_filter_fields_are_not_kwargs(kbd, make, key, value):
    with pytest.raises(TypeError, match=rf"'{key}'"):
        make(**{key: value})
    assert kbd.open_handles == 0


@pytest.mark.parametrize("make", [map2.list_devices, map2.Device.open], ids=["list_devices", "Device.open"])
def test_name_is_not_a_filter_on_functions(kbd, make):
    with pytest.raises(TypeError, match="'name'"):
        make(name="Fake Keyboard")


@pytest.mark.parametrize("make", [map2.Reader, map2.Watcher], ids=["Reader", "Watcher"])
def test_name_is_the_node_name(kbd, make):
    node = make(name="kbd node")
    assert node.name == "kbd node"
    with pytest.raises(TypeError):
        make(name=re.compile("Keyboard"))


def test_reader_without_filter_only_sends(kbd):
    r, w = read_chain()
    assert r.devices == [] and kbd.open_handles == 0
    r.send("a")
    t.settle()
    assert t.drain(w) == "a"


def test_device_send_uses_the_readers_layout(kbd):
    def send(dev, w, keys):
        dev.send(keys)
        t.settle()
        return t.drain(w)

    r, w = read_chain(filter=kbd.path, layout="de")
    assert send(r.devices[0], w, "z") == "y"  # z is on the y key
    r.close(timeout=HOUR)
    # a device opened on its own has no layout of its own: map2.default()
    d, w = map2.Device.open(kbd.path), map2.Writer()
    d.link_to(w)
    assert send(d, w, "z") == "z"


def test_filter_callable_that_raises_is_no_match_and_reported(kbd):
    def bad(info):
        raise RuntimeError("bad filter")

    map2.Reader(filter=bad)
    with pytest.raises(RuntimeError, match="bad filter"):
        t.settle()


# --- grab modes -------------------------------------------------------------------------------------------

def test_default_grab_waits_until_no_key_is_held(kbd):
    kbd.write("+a")  # a key is held when the reader starts
    r, w = read_chain(filter=kbd.path, grab_timeout=HOUR)
    assert not kbd.grabbed
    kbd.write("-a")
    t.settle()
    assert kbd.grabbed
    assert t.drain(w) == ""  # the release of a key that was never forwarded is dropped


def test_grab_immediately(kbd):
    kbd.write("+a")
    r, w = read_chain(filter=kbd.path, grab_immediately=True)
    assert kbd.grabbed


def test_grab_false_is_read_only_and_shared(kbd):
    r1, w1 = read_chain(filter=kbd.path, grab=False)
    r2, w2 = read_chain(filter=kbd.path, grab=False)
    assert not kbd.grabbed
    assert kbd.open_handles == 2
    kbd.write("a")
    t.settle()
    assert t.drain(w1) == "a" and t.drain(w2) == "a"


def test_second_exclusive_grab_fails(kbd):
    read_chain(filter=kbd.path, grab_immediately=True)
    with pytest.raises(map2.DeviceBusy):
        map2.Device.open(kbd.path, grab_immediately=True)


def test_reader_ungrab_and_grab(kbd):
    r, w = read_chain(filter=kbd.path)
    assert kbd.grabbed
    r.ungrab()
    t.settle()
    assert not kbd.grabbed
    r.grab()
    t.settle()
    assert kbd.grabbed


def test_runtime_grab_waits_until_no_key_is_held(kbd):
    r, w = read_chain(filter=kbd.path, grab=False, grab_timeout=HOUR)
    kbd.write("+a")
    t.settle()
    r.grab()
    t.settle()
    assert not kbd.grabbed  # "a" is held: grabbing now would leave it stuck on the desktop
    kbd.write("-a")
    t.settle()
    assert kbd.grabbed
    assert t.drain(w) == "+a -a"  # the release of the forwarded key still reaches the graph
    r.ungrab()
    kbd.write("+b")
    t.settle()
    r.grab(immediately=True)
    t.settle()
    assert kbd.grabbed
    kbd.write("-b")
    t.settle()


def test_device_grab_immediately(kbd):
    dev = map2.Device.open(kbd.path, grab=False, grab_timeout=HOUR)
    assert not dev.grabbed
    kbd.write("+a")
    t.settle()
    dev.grab()
    t.settle()
    assert not dev.grabbed
    dev.grab(immediately=True)
    assert dev.grabbed and kbd.grabbed
    dev.grab()  # already grabbed: no-op
    kbd.write("-a")
    t.settle()


@pytest.mark.parametrize("make", [
    lambda path, **kw: map2.Reader(filter=path, **kw),
    lambda path, **kw: map2.Device.open(path, **kw),
])
def test_grab_kwargs_are_validated(kbd, make):
    for mode in ("when_idle", "immediate"):
        with pytest.raises(TypeError, match="grab_immediately=True"):
            make(kbd.path, grab=mode)
    with pytest.raises(TypeError, match="'grab' expects a bool"):
        make(kbd.path, grab=1)
    with pytest.raises(TypeError, match="'grab_immediately' expects a bool"):
        make(kbd.path, grab_immediately="yes")
    with pytest.raises(ValueError, match=r"grab=False, grab_immediately=True"):
        make(kbd.path, grab=False, grab_immediately=True)
    assert not kbd.grabbed and kbd.open_handles == 0


# --- hotplug ----------------------------------------------------------------------------------------------

def test_on_connect_replays_present_and_fires_for_new(kbd):
    r = map2.Reader(filter={"kind": "keyboard"})
    seen = []
    r.on_connect(lambda dev: seen.append(dev.name))
    t.settle()
    assert seen == ["Fake Keyboard"]
    t.add_device("Late Keyboard")
    t.settle()
    assert seen == ["Fake Keyboard", "Late Keyboard"]


def test_on_connect_false_rejects_device():
    r = map2.Reader(filter={"kind": "keyboard"})
    r.on_connect(lambda dev: False)
    t.settle()
    late = t.add_device("Late Keyboard")
    t.settle()
    assert r.devices == []
    assert not late.grabbed
    assert late.open_handles == 0


def test_on_connect_false_rejects_already_open_device(kbd):
    r, w = read_chain(filter=kbd.path)
    assert kbd.grabbed and len(r.devices) == 1
    gone = []
    r.on_disconnect(lambda dev: gone.append(dev.name))
    r.on_connect(lambda dev: False)
    t.settle()
    assert r.devices == []
    assert not kbd.grabbed
    assert kbd.open_handles == 0
    kbd.write("a")
    t.settle()
    assert t.drain(w) == ""
    assert gone == []


def test_on_connect_false_only_rejects_matching_open_devices(kbd):
    other = t.add_device("Other Keyboard", kind="keyboard")
    r, w = read_chain(filter={"kind": "keyboard"})
    r.on_connect(lambda dev: dev.name != "Other Keyboard")
    t.settle()
    assert [d.name for d in r.devices] == ["Fake Keyboard"]
    assert other.open_handles == 0 and not other.grabbed
    assert kbd.grabbed


def test_on_connect_non_false_falsy_keeps_open_device(kbd):
    r, w = read_chain(filter=kbd.path)
    r.on_connect(lambda dev: None)
    r.on_connect(lambda dev: 0)
    t.settle()
    assert len(r.devices) == 1 and kbd.grabbed


@pytest.fixture
def by_id(tmp_path):
    """A stable symlink like udev's /dev/input/by-id/...: `plug(n)` adds the device as event<n> and points it there."""
    link = tmp_path / "by-id-kbd"

    def plug(n):
        node = tmp_path / f"event{n}"
        node.touch()
        link.unlink(missing_ok=True)
        link.symlink_to(node)
        dev = t.add_device("Fake Keyboard", path=str(node))
        t.settle()
        return dev

    plug.link = str(link)
    return plug


@pytest.mark.parametrize("as_filter", [lambda p: p, lambda p: {"path": p}, lambda p: [p, "/dev/input/none"]])
def test_symlink_filter_opens_device_plugged_in_later(by_id, as_filter):
    r = map2.Reader(filter=as_filter(by_id.link))
    dev = by_id(5)
    assert [d.path for d in r.devices] == [dev.path]


def test_symlink_filter_follows_replug_under_another_number(by_id, tmp_path):
    first = by_id(5)
    r, w = map2.Reader(filter=by_id.link), map2.Watcher(filter=by_id.link)
    first.unplug()
    t.settle()
    assert r.devices == []
    second = by_id(7)
    assert [d.path for d in r.devices] == [d.path for d in w.devices] == [second.path]
    # another device that gets the old number doesn't match
    t.add_device("Other", path=str(tmp_path / "event5"))
    t.settle()
    assert [d.path for d in r.devices] == [d.path for d in w.devices] == [second.path]


def test_unplug_with_key_held_sends_synthetic_release(kbd):
    r, w = read_chain(filter=kbd.path)
    gone = []
    r.on_disconnect(lambda dev: gone.append(dev.name))
    kbd.write("+left_shift +b")
    t.settle()
    assert t.drain(w) == "+left_shift +b"
    kbd.unplug()
    t.settle()
    out = t.drain(w)
    assert sorted(str(e) for e in out) == ["-b", "-left_shift"]
    assert gone == ["Fake Keyboard"]
    assert r.devices == []


def test_unplug_releases_through_mapper(kbd):
    r, m, w = map2.Reader(filter=kbd.path), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("a", "b")
    t.settle()
    kbd.write("+a")
    t.settle()
    assert t.drain(w) == "+b"
    kbd.unplug()
    t.settle()
    assert t.drain(w) == "-b"


def test_reader_pressed_keys_and_is_pressed(kbd):
    r, w = read_chain(filter=kbd.path)
    kbd.write("+left_ctrl +a")
    t.settle()
    assert r.pressed_keys == {"left_ctrl", "a"}
    assert r.is_pressed("a")
    assert not r.is_pressed("b")
    kbd.write("-a -left_ctrl")
    t.settle()


@pytest.mark.parametrize("held", ["left_ctrl", "right_ctrl"])
def test_is_pressed_modifier_kind_matches_either_side(kbd, held):
    r, _ = read_chain(filter=kbd.path)
    kbd.write("+" + held)
    t.settle()
    for node in (r, r.devices[0]):
        assert node.is_pressed("ctrl") and node.is_pressed("Control")
        assert node.is_pressed(held)
        assert node.is_pressed("left_ctrl") == (held == "left_ctrl")
        assert not node.is_pressed("shift")
    kbd.write("-" + held)
    t.settle()
    assert not r.is_pressed("ctrl")


def test_read_only_state_is_properties_with_frozensets(kbd):
    """3.0: cheap read-only state is a property everywhere; key sets are frozensets of canonical names."""
    r = map2.Reader(filter=kbd.path, name="r")
    m = map2.Mapper(name="m")
    w = map2.Writer(name="w")
    map2.link([r, m, w])
    t.settle()
    kbd.write("+left_ctrl +a")
    t.settle()
    (dev,) = r.devices
    for keys in (r.pressed_keys, dev.pressed_keys, kbd.pressed_keys, m.pressed_keys, w.pressed_keys):
        assert isinstance(keys, frozenset)
        assert keys == {"left_ctrl", "a"}
    assert m.output_keys == {"left_ctrl", "a"} and m.modifiers == {"left_ctrl"}
    assert (r.name, m.name, w.name) == ("r", "m", "w")
    assert r.next == [m] and m.prev == [r] and m.next == [w] and w.prev == [m]
    assert dev.next == []
    wt = map2.Watcher(name="wt")
    assert wt.name == "wt" and not wt.closed
    wt.close()
    assert wt.closed
    kbd.write("-a -left_ctrl")
    t.settle()
    assert r.pressed_keys == w.pressed_keys == frozenset()


def test_reader_close_releases_and_ungrabs(kbd):
    r, w = read_chain(filter=kbd.path)
    kbd.write("+a")
    t.settle()
    t.drain(w)
    r.close(timeout=HOUR)
    t.settle()
    assert r.closed
    assert t.drain(w) == "-a"
    assert kbd.open_handles == 0


def test_watcher_sees_devices_without_grabbing(kbd):
    wt = map2.Watcher()
    seen = []
    wt.on_connect(lambda info: seen.append(info.name))
    t.settle()
    assert "Fake Keyboard" in seen
    assert not kbd.grabbed


@pytest.mark.parametrize("make", [map2.Watcher, lambda: map2.Reader(filter=re.compile("Pad"))], ids=["Watcher", "Reader"])
def test_devices_still_queued_do_not_call_back_after_close(make):
    node = make()
    seen = []
    running, go = threading.Event(), threading.Event()

    def slow(device):
        seen.append(device.name)
        running.set()
        go.wait(LIMIT)

    node.on_connect(slow)
    t.add_device("Pad 1")
    assert running.wait(LIMIT)
    second = t.add_device("Pad 2")
    threading.Thread(target=node.close).start()
    eventually(lambda: node.closed)
    go.set()
    t.settle()
    assert seen == ["Pad 1"] and second.open_handles == 0


@pytest.mark.parametrize("make", [map2.Watcher, lambda: map2.Reader(filter=re.compile("Pad"))], ids=["Watcher", "Reader"])
def test_no_callback_starts_once_close_returned(make):
    """The device's thread had checked that the node is open and waited for the GIL when close() was called."""
    m, node = map2.Mapper(), make()
    seen = []
    node.on_connect(lambda device: seen.append(device.name))
    node.on_disconnect(lambda device: seen.append(f"{device.name} is gone"))

    def close(key, state):  # in a callback, Reader.close() doesn't wait for the thread
        t.add_device("Pad")
        until = time.monotonic() + 0.02  # keeps the GIL until the thread waits for it
        while time.monotonic() < until:
            pass
        node.close()

    m.map("a down", close)
    interval = sys.getswitchinterval()
    sys.setswitchinterval(60)
    try:
        t.push(m, "a")
        t.settle()
    finally:
        sys.setswitchinterval(interval)
    assert seen == []


@pytest.mark.parametrize("make", [map2.Watcher, lambda: map2.Reader(filter=re.compile("Pad"))], ids=["Watcher", "Reader"])
def test_closing_in_on_connect_ends_the_calls_for_present_devices(make):
    t.add_device("Pad 1")
    t.add_device("Pad 2")
    node, seen, gone = make(), [], []

    def close(device):
        seen.append(device.name)
        node.close()

    node.on_disconnect(lambda device: gone.append(device.name))
    node.on_connect(close)
    t.settle()
    assert len(seen) == 1
    # Reader.close() disconnects its devices, a Watcher has none; the one without on_connect isn't reported
    assert gone == (seen if isinstance(node, map2.Reader) else [])


def test_closing_disconnects_every_device_that_connected():
    t.add_device("Pad 1")
    t.add_device("Pad 2")
    r, gone = map2.Reader(filter=re.compile("Pad")), []
    r.on_disconnect(lambda device: gone.append(device.name))
    r.on_connect(lambda device: None)
    r.on_connect(lambda device: r.close())  # comes to one of them only, but both had the first callback
    t.settle()
    assert sorted(gone) == ["Pad 1", "Pad 2"]


@pytest.mark.parametrize("closes", [True, False], ids=["closes", "stays open"])
def test_on_connect_is_replaced_while_a_device_connects(closes):
    """The device is open already, so on_connect() calls the new callback for it; the old one isn't called any more."""
    r, m, seen = map2.Reader(filter=re.compile("Pad")), map2.Mapper(), []
    r.on_disconnect(lambda device: seen.append("gone"))
    r.on_connect(lambda device: seen.append("old"))

    def new(device):
        seen.append("new")
        if closes:
            r.close()

    def replace():
        eventually(lambda: r.devices)
        r.on_connect(new)

    m.map("a down", replace)
    t._slow_connecting(200)
    pad = t.add_device("Pad")
    t.push(m, "a")
    t.settle()
    if not closes:
        pad.unplug()
        t.settle()
    # if the old one was quicker on a very busy machine, it comes first
    assert [s for s in seen if s != "old"] == ["new", "gone"] and "old" not in seen[1:]


@pytest.mark.parametrize("order", ["open", "connecting", "during", "inside"])
def test_events_wait_for_an_on_connect_that_is_replaced(order):
    """The device is open already, is about to get the old callback, or the old one is running: on another thread, or
    calling on_connect() itself. Its events wait for the new callback in any case."""
    r = map2.Reader(filter=re.compile("Pad"), on_connect_timeout=LIMIT * 1000)
    m, seen = map2.Mapper(), []
    r.link_to(m)
    m.map("a down", lambda: seen.append("a"))
    replaced = threading.Event()

    def old(device):
        if order == "during":
            assert replaced.wait(LIMIT)
        if order == "inside" and device.name == "Pad":
            r.on_connect(new)

    def new(device):
        if device.name == "Pad":
            replaced.set()
            pad.write("a")
            # the Reader opens this one after it's done with the first one
            t.add_device("Pad 2")
            if order != "inside":
                eventually(lambda: len(r.devices) == 2)
            time.sleep(0.1)  # only for the test to fail if the event isn't held back
            seen.append("new")

    if order == "connecting":
        t._slow_connecting(200)
    if order != "open":
        r.on_connect(old)
    pad = t.add_device("Pad")
    if order == "open":
        t.settle()
    if order != "inside":
        eventually(lambda: r.devices)
        r.on_connect(new)
    t.settle()
    assert seen == ["new", "a"]


# --- Device -----------------------------------------------------------------------------------------------

def test_shutdown_closes_watchers(kbd):
    w = map2.Watcher()
    seen = []
    w.on_connect(lambda info: seen.append(info.name))
    map2.shutdown()
    assert w.closed
    t.add_device("Later")
    t.settle()
    assert seen == ["Fake Keyboard"]


def test_device_open_exactly_one(kbd, mouse):
    dev = map2.Device.open(kbd.path)
    assert dev.name == "Fake Keyboard"
    assert dev.connected
    with pytest.raises(map2.DeviceNotFound):
        map2.Device.open("/dev/input/nope")
    t.add_device("Fake Keyboard")
    with pytest.raises(ValueError, match="expected exactly one"):
        map2.Device.open({"name": "Fake Keyboard"})


def test_device_links_and_events(kbd):
    dev = map2.Device.open(kbd.path)
    m, w = map2.Mapper(), map2.Writer()
    map2.link([dev, m, w])
    m.map("a", "b")
    kbd.write("a")
    t.settle()
    assert t.drain(w) == "b"
    assert dev.pressed_keys == frozenset()
    dev.close(timeout=HOUR)
    t.settle()
    assert not dev.connected


def test_writer_clone_from_device(kbd):
    dev = map2.Device.open(kbd.path, grab=False)
    w = map2.Writer(clone_from=dev)
    w.send("a")
    t.settle()
    assert t.drain(w) == "a"


def test_modifier_scope_physical_keeps_devices_apart():
    k1, k2 = t.add_device("K1"), t.add_device("K2")
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.Mapper(modifier_scope="physical"), map2.Writer()
    map2.link([r, m, w])
    m.map("^a", "x")
    t.settle()
    k1.write("+left_ctrl")
    t.settle()  # two devices = two tasks: settle to order their events
    k2.write("a")
    t.settle()
    out = t.drain(w)
    assert t.Event("+x") not in out
    k1.write("-left_ctrl")
    t.settle()


# --- grab control from on_connect ------------------------------------------------------------------------

def test_grab_and_ungrab_work_inside_on_connect():
    """grab()/ungrab() in on_connect are queued in order and don't wait (the device task serves them)."""
    r = map2.Reader(filter={"kind": "keyboard"}, grab=False)
    errors = []

    def on_connect(dev):
        try:
            dev.grab()  # queued: applied before the device's first event
            if dev.name == "Second":
                dev.ungrab()
        except Exception as e:  # noqa: BLE001
            errors.append(e)

    r.on_connect(on_connect)
    first = t.add_device("First")
    second = t.add_device("Second")
    t.settle()
    assert errors == []
    assert first.grabbed
    assert not second.grabbed


def test_events_wait_for_on_connect_and_grab_applies_first():
    r, w = map2.Reader(filter={"kind": "keyboard"}, grab=False), map2.Writer()
    map2.link([r, w])
    r.on_connect(lambda dev: dev.grab())
    k = t.add_device("Late")
    t.settle()
    k.write("+a -a")
    t.settle()
    assert k.grabbed
    assert t.drain(w) == "+a -a"


def test_reader_warns_when_no_device_matches_yet(caplog):
    import logging

    with caplog.at_level(logging.WARNING, logger="map2"):
        r = map2.Reader(filter="/dev/input/by-id/not-plugged-in")
    assert r.devices == []
    assert any("no input device matches the filter yet" in rec.getMessage() for rec in caplog.records)
    # it is still a working reader: the device can be plugged in later
    t.add_device("Late Keyboard", path="/dev/input/by-id/not-plugged-in")
    t.settle()
    assert [d.name for d in r.devices] == ["Late Keyboard"]


def test_reader_does_not_warn_when_a_device_matches(kbd, caplog):
    import logging

    with caplog.at_level(logging.WARNING, logger="map2"):
        map2.Reader(filter=kbd.path)
    assert not any("matches the filter" in rec.getMessage() for rec in caplog.records)


# --- timeouts ---------------------------------------------------------------------------------------------

def test_grab_timeout_grabs_with_a_key_still_held(kbd, caplog):
    kbd.write("+a")
    r, w = read_chain(filter=kbd.path, grab_timeout=50)
    eventually(lambda: kbd.grabbed)
    assert 'keys ["a"] still held' in caplog.text and "grabbing anyway" in caplog.text
    kbd.write("-a")
    t.settle()


def test_on_connect_timeout_delivers_events_anyway(caplog):
    release = threading.Event()
    r, w = read_chain(filter={"kind": "keyboard"}, on_connect_timeout=50)

    def slow(device):
        release.wait(LIMIT)

    r.on_connect(slow)
    kbd = t.add_device("Late Keyboard")
    eventually(lambda: "on_connect_timeout" in caplog.text)
    # on_connect is still running, but the device's events flow
    kbd.write("a")
    eventually(lambda: t.peek(w) == "a")
    release.set()
    t.settle()


@pytest.mark.parametrize("make", [
    lambda path, **kw: map2.Reader(filter=path, **kw),
    lambda path, **kw: map2.Device.open(path, **kw),
])
def test_grab_timeout_is_validated(kbd, make):
    with pytest.raises(TypeError, match="grab_timeout"):
        make(kbd.path, grab_timeout="2")
    with pytest.raises(TypeError, match="grab_timeout"):
        make(kbd.path, grab_timeout=True)
    with pytest.raises(ValueError, match="grab_timeout"):
        make(kbd.path, grab_timeout=-1000)
    with pytest.raises(ValueError, match="grab_timeout"):
        make(kbd.path, grab_timeout=float("nan"))
    assert not kbd.grabbed and kbd.open_handles == 0


def test_on_connect_timeout_is_reader_only(kbd):
    with pytest.raises(ValueError, match="on_connect_timeout"):
        map2.Reader(filter=kbd.path, on_connect_timeout=-500)
    with pytest.raises(TypeError, match="unexpected keyword argument 'on_connect_timeout'"):
        map2.Device.open(kbd.path, on_connect_timeout=1000)


def test_close_takes_a_timeout(kbd):
    r, w = read_chain(filter=kbd.path)
    r.close(timeout=HOUR)
    assert r.closed and not kbd.grabbed
    dev = map2.Device.open(kbd.path)
    dev.close(timeout=HOUR)
    assert not dev.connected


def test_close_waits_for_a_close_that_a_callback_started(kbd):
    for _ in range(20):
        r, m = map2.Reader(filter=kbd.path), map2.Mapper()
        m.map("a down", lambda: r.close())
        m.send("a")
        while not r.closed:
            pass
        r.close(timeout=HOUR)
        assert not kbd.grabbed


def test_settle_waits_for_device_send(kbd):
    r, w = read_chain(filter=kbd.path)
    for _ in range(50):
        r.devices[0].send("a")
        t.settle()
        assert t.drain(w) == "a"


# --- busy devices -----------------------------------------------------------------------------------------


def test_busy_device_is_grabbed_once_it_is_free(kbd, mouse, caplog):
    other = map2.Device.open(kbd.path)
    seen = []
    with caplog.at_level("WARNING", logger="map2"):
        r = map2.Reader(filter=re.compile("Fake"))
    r.on_connect(lambda device: seen.append(device.name))
    assert seen == ["Fake Mouse"]
    assert [rec.getMessage() for rec in caplog.records if "failed to grab" in rec.getMessage()], caplog.records
    other.close(timeout=HOUR)
    eventually(lambda: len(r.devices) == 2)
    eventually(lambda: seen == ["Fake Mouse", "Fake Keyboard"])
    assert all(d.grabbed for d in r.devices)
    assert len([rec for rec in caplog.records if "failed to grab" in rec.getMessage()]) == 1, "reported once"


def test_grab_that_fails_after_the_wait_for_held_keys_is_tried_again(kbd):
    kbd.write("+a")
    other = map2.Device.open(kbd.path, grab_immediately=True)
    r = map2.Reader(filter=kbd.path, grab_timeout=50)
    eventually(lambda: not r.devices)  # it waited for the key, then found the device taken
    kbd.write("-a")
    other.close(timeout=HOUR)
    eventually(lambda: r.devices and r.devices[0].grabbed)


def test_busy_device_is_forgotten_when_unplugged(kbd, mouse):
    other, _ = map2.Device.open(kbd.path), map2.Device.open(mouse.path)
    t.add_device("Fake Pad")  # with nothing to open, Reader() raises
    r = map2.Reader(filter=re.compile("Fake"))
    kbd.unplug()
    t.settle()
    again = t.add_device("Fake Keyboard", path=kbd.path)
    t.settle()
    assert not other.connected
    assert sorted(d.name for d in r.devices) == ["Fake Keyboard", "Fake Pad"]
    r.ungrab()  # opening the keyboard a second time would work now
    eventually(lambda: len(r.devices) == 3)  # the mouse failed after the keyboard, so this is past both retries
    assert again.open_handles == 1


def test_reader_grab_tries_every_device(kbd, mouse):
    r = map2.Reader(filter=re.compile("Fake"), grab=False)
    blocked, free = r.devices
    other = map2.Device.open(blocked.path)
    with pytest.raises(map2.DeviceBusy):
        r.grab()
    assert free.grabbed
    other.close(timeout=HOUR)


@pytest.fixture
def keep_gil():
    """Other threads get the GIL only when this one waits."""
    interval = sys.getswitchinterval()
    sys.setswitchinterval(60)
    yield
    sys.setswitchinterval(interval)


@pytest.mark.parametrize("before", [True, False])
@pytest.mark.usefixtures("keep_gil")
def test_grab_and_ungrab_reach_a_device_that_is_opening(before):
    reader = map2.Reader(filter="/dev/input/late", grab=before)
    t.settle()
    device = t.add_device("Late Keyboard", path="/dev/input/late")
    while not device.open_handles:
        pass  # keeps the GIL, which the reader's thread needs to announce the device
    assert reader.devices == []
    if before:
        reader.ungrab()
    else:
        reader.grab()
    t.settle()
    assert [d.grabbed for d in reader.devices] == [not before]
    assert device.grabbed is not before


def test_ungrab_while_an_opening_device_goes_away():
    """The reader's thread must not wait for the GIL while it holds the lock that ungrab() takes with the GIL. A
    deadlock would freeze the whole process, so this runs in one of its own."""
    script = """
import sys, time, map2
from map2 import testing as t

def ungrab(reader):
    try:
        reader.ungrab()
    except map2.DeviceDisconnected:
        pass

def keep_gil():
    end = time.monotonic() + 0.01
    while time.monotonic() < end:
        pass

sys.setswitchinterval(60)
with t.session():
    for _ in range(20):
        reader = map2.Reader(filter="/dev/input/late", on_connect_timeout=1)
        t.settle()
        device = t.add_device("Late Keyboard", path="/dev/input/late")
        while not device.open_handles:
            pass  # keeps the GIL
        ungrab(reader)
        device.unplug()
        keep_gil()
        for _ in range(40):
            time.sleep(0)
            ungrab(reader)
        reader.close()
        t.settle()
print("done")
"""
    res = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=LIMIT)
    assert res.stdout == "done\n", res


def test_reader_that_a_shutdown_closes_while_it_is_created(caplog):
    """The filter runs while the constructor waits; by then the Reader can be closed by a shutdown on another thread."""
    t.add_device("Early Keyboard")
    threads = []

    def shut_down(_info):
        if not threads:
            last = map2.Reader()  # closed after the one that is being created
            threads.append(threading.Thread(target=map2.shutdown))
            threads[0].start()
            eventually(lambda: last.closed)
        return False

    r = map2.Reader(filter=shut_down)
    threads[0].join()
    assert r.closed
    assert "no input device matches" not in caplog.text
    # nothing keeps it alive
    ref = weakref.ref(r)
    del r
    gc.collect()
    assert ref() is None
