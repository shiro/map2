"""Devices, Reader groups, Watcher, filters and hotplug (D1-D3, D13) on map2.testing's fake device hub."""

import re

import pytest

import map2
from map2 import testing as t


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
    assert info["path"] == kbd.path  # dict-style access kept for back-compat


def test_list_devices_filters(kbd, mouse):
    assert {i.name for i in map2.list_devices()} == {"Fake Keyboard", "Fake Mouse"}
    assert [i.name for i in map2.list_devices(kind="mouse")] == ["Fake Mouse"]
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
        lambda k: {"name": "Fake Keyboard"},
        lambda k: {"kind": "keyboard"},
        lambda k: {"vendor": 0x1234},
        lambda k: {"path": k.path},
        lambda k: {"filter": {"kind": "keyboard"}, "vendor": 0x1234},
    ],
    ids=["path", "list", "regex", "dict", "callable", "name", "kind", "vendor", "path_kw", "and"],
)
def test_reader_receives_only_from_matching_devices(kbd, mouse, kwargs):
    r, w = read_chain(**kwargs(kbd))
    assert [d.name for d in r.devices] == ["Fake Keyboard"]
    kbd.write("a")
    mouse.write("rel:x:5")
    t.settle()
    assert t.drain(w) == "a"


def test_filters_kwarg_deprecated(kbd):
    with pytest.warns(DeprecationWarning, match="filter"):
        r = map2.Reader(filters=[kbd.path])
    t.settle()
    assert len(r.devices) == 1


@pytest.mark.parametrize(
    "kwargs, exc, match",
    [
        ({"patterns": ["/dev/input/x"]}, TypeError, "filter"),
        ({"nmae": "x"}, TypeError, "nmae"),
        ({"filter": {"nmae": "x"}}, TypeError, "nmae"),
        ({"filter": {}}, TypeError, "empty"),
        ({"filter": 5}, TypeError, None),
        ({"grab": "sometimes"}, ValueError, "grab"),
    ],
)
def test_reader_rejects_bad_kwargs(kwargs, exc, match):
    with pytest.raises(exc, match=match):
        map2.Reader(**kwargs)


def test_filter_callable_that_raises_is_no_match_and_reported(kbd):
    def bad(info):
        raise RuntimeError("bad filter")

    map2.Reader(filter=bad)
    with pytest.raises(RuntimeError, match="bad filter"):
        t.settle()


# --- grab modes -------------------------------------------------------------------------------------------

def test_default_grab_is_when_idle(kbd):
    kbd.write("+a")  # a key is held when the reader starts
    r, w = read_chain(filter=kbd.path)
    assert not kbd.grabbed
    kbd.write("-a")
    t.settle()
    assert kbd.grabbed
    assert t.drain(w) == ""  # the release of a key that was never forwarded is dropped


def test_grab_immediate(kbd):
    kbd.write("+a")
    r, w = read_chain(filter=kbd.path, grab="immediate")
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
    read_chain(filter=kbd.path, grab="immediate")
    with pytest.raises(map2.DeviceBusy):
        map2.Device.open(kbd.path, grab="immediate")


def test_reader_ungrab_and_grab(kbd):
    r, w = read_chain(filter=kbd.path)
    assert kbd.grabbed
    r.ungrab()
    t.settle()
    assert not kbd.grabbed
    r.grab()
    t.settle()
    assert kbd.grabbed


# --- hotplug ----------------------------------------------------------------------------------------------

def test_on_connect_replays_present_and_fires_for_new(kbd):
    r = map2.Reader(kind="keyboard")
    seen = []
    r.on_connect(lambda dev: seen.append(dev.name))
    t.settle()
    assert seen == ["Fake Keyboard"]
    t.add_device("Late Keyboard")
    t.settle()
    assert seen == ["Fake Keyboard", "Late Keyboard"]


def test_on_connect_false_rejects_device():
    r = map2.Reader(kind="keyboard")
    r.on_connect(lambda dev: False)
    t.settle()
    late = t.add_device("Late Keyboard")
    t.settle()
    assert r.devices == []
    assert not late.grabbed
    assert late.open_handles == 0


def test_unplug_with_key_held_sends_synthetic_release(kbd):
    r, w = read_chain(filter=kbd.path)
    gone = []
    r.on_disconnect(lambda dev: gone.append(dev.name))
    kbd.write("+leftshift +b")
    t.settle()
    assert t.drain(w) == "+leftshift +b"
    kbd.unplug()
    t.settle()
    out = t.drain(w)
    assert sorted(str(e) for e in out) == ["-b", "-leftshift"]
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
    kbd.write("+leftctrl +a")
    t.settle()
    assert r.pressed_keys == {"left_ctrl", "a"}
    assert r.is_pressed("a")
    assert not r.is_pressed("b")
    kbd.write("-a -leftctrl")
    t.settle()


def test_read_only_state_is_properties_with_frozensets(kbd):
    """3.0: cheap read-only state is a property everywhere; key sets are frozensets of canonical names."""
    r = map2.Reader(filter=kbd.path, node_name="r")
    m = map2.Mapper(name="m")
    w = map2.Writer(name="w")
    map2.link([r, m, w])
    t.settle()
    kbd.write("+leftctrl +a")
    t.settle()
    (dev,) = r.devices
    for keys in (r.pressed_keys, dev.pressed_keys, kbd.pressed_keys, m.pressed_keys, w.pressed_keys):
        assert isinstance(keys, frozenset)
        assert keys == {"left_ctrl", "a"}
    assert m.output_keys == {"left_ctrl", "a"} and m.modifiers == {"left_ctrl"}
    assert (r.name, m.name, w.name) == ("r", "m", "w")
    assert r.next == [m] and m.prev == [r] and m.next == [w] and w.prev == [m]
    assert dev.next == []
    wt = map2.Watcher(node_name="wt")
    assert wt.name == "wt" and not wt.closed
    wt.close()
    assert wt.closed
    kbd.write("-a -leftctrl")
    t.settle()
    assert r.pressed_keys == w.pressed_keys == frozenset()


def test_reader_close_releases_and_ungrabs(kbd):
    r, w = read_chain(filter=kbd.path)
    kbd.write("+a")
    t.settle()
    t.drain(w)
    r.close()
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


# --- Device -----------------------------------------------------------------------------------------------

def test_device_open_exactly_one(kbd, mouse):
    dev = map2.Device.open(kbd.path)
    assert dev.name == "Fake Keyboard"
    assert dev.connected
    with pytest.raises(map2.DeviceNotFound):
        map2.Device.open("/dev/input/nope")
    t.add_device("Fake Keyboard")
    with pytest.raises(ValueError, match="expected exactly one"):
        map2.Device.open(name="Fake Keyboard")


def test_device_links_and_events(kbd):
    dev = map2.Device.open(kbd.path)
    m, w = map2.Mapper(), map2.Writer()
    map2.link([dev, m, w])
    m.map("a", "b")
    kbd.write("a")
    t.settle()
    assert t.drain(w) == "b"
    assert dev.pressed_keys == frozenset()
    dev.close()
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
    r, m, w = map2.Reader(kind="keyboard"), map2.Mapper(modifier_scope="physical"), map2.Writer()
    map2.link([r, m, w])
    m.map("^a", "x")
    t.settle()
    k1.write("+leftctrl")
    t.settle()  # two devices = two tasks: settle to order their events
    k2.write("a")
    t.settle()
    out = t.drain(w)
    assert t.Event("+x") not in out
    k1.write("-leftctrl")
    t.settle()
