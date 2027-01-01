"""Real-kernel smoke tests (T8): uinput devices, evdev grabs, udev hotplug, SYN framing.

These create real virtual input devices, so they only run when selected explicitly and need write access to
/dev/uinput and read access to the created /dev/input/event* nodes (CI: `sudo modprobe uinput` and run as
root):

    sudo -E env PATH=$PATH python -m pytest -m uinput tests/python/smoke

They run outside map2.testing sessions (real backends). Kernel and udev work can't be tracked by settle(), so
waits here are bounded polls with a deadline (never fixed sleeps).
"""

import time
import uuid

import pytest

import map2

pytestmark = pytest.mark.uinput

TIMEOUT = 5.0


def wait_for(cond, what, timeout=TIMEOUT):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = cond()
        if value:
            return value
        time.sleep(0.01)
    pytest.fail(f"timed out after {timeout}s waiting for {what}")


def unique(prefix):
    return f"map2 smoke {prefix} {uuid.uuid4().hex[:8]}"


@pytest.fixture(autouse=True)
def cleanup():
    yield
    map2.shutdown(timeout=1000)


class Recorder:
    """Reads a device (by name) without grabbing it and records (key, state) of every key event."""

    def __init__(self, device_name):
        wait_for(lambda: map2.list_devices({"name": device_name}), f"device {device_name!r} to appear")
        self.events = []
        self.reader = map2.Reader(filter={"name": device_name}, grab=False)
        self.mapper = map2.Mapper()

        def record(key, state):
            self.events.append((key, state))
            return None

        self.mapper.map_fallback(record)
        map2.link([self.reader, self.mapper])
        wait_for(lambda: self.reader.devices, "the recorder to open the device")


def test_writer_creates_a_device_and_events_arrive():
    name = unique("out")
    w = map2.Writer(device_name=name, capabilities={"keys": True})
    rec = Recorder(name)
    w.send("ab")
    wait_for(lambda: len(rec.events) >= 4, "4 key events")
    assert [e for e in rec.events if e[1] != "repeat"][:4] == [("a", "down"), ("a", "up"), ("b", "down"), ("b", "up")]


def test_end_to_end_grab_and_mapping():
    src_name, out_name = unique("src"), unique("mapped")
    src = map2.Writer(device_name=src_name, capabilities={"keys": True})
    wait_for(lambda: map2.list_devices({"name": src_name}), "the source device")
    r = map2.Reader(filter={"name": src_name}, grab_immediately=True)
    m = map2.Mapper()
    m.map("a", "b")
    out = map2.Writer(device_name=out_name, clone_from=r)
    map2.link([r, m, out])
    wait_for(lambda: r.devices and r.devices[0].grabbed, "the grab")
    rec = Recorder(out_name)
    src.send("a")
    wait_for(lambda: ("b", "up") in rec.events, "b to be typed on the output device")
    assert ("a", "down") not in rec.events


def test_broad_filter_skips_own_writers():
    out = unique("own")
    w = map2.Writer(device_name=out)  # udev calls it a keyboard
    wait_for(lambda: map2.list_devices({"name": out, "kind": "keyboard"}), "the Writer's device")
    r = map2.Reader(filter={"kind": "keyboard"}, grab=False)
    later = unique("own later")
    w2 = map2.Writer(device_name=later)
    named = map2.Reader(filter={"name": later}, grab=False)
    wait_for(lambda: named.devices, "the reader that asks for the Writer by name")
    assert not {out, later} & {d.name for d in r.devices}
    del w, w2


def test_second_exclusive_grab_is_device_busy():
    name = unique("busy")
    src = map2.Writer(device_name=name, capabilities={"keys": True})
    wait_for(lambda: map2.list_devices({"name": name}), "the device")
    first = map2.Device.open({"name": name}, grab_immediately=True)
    assert first.grabbed
    with pytest.raises(map2.DeviceBusy):
        map2.Device.open({"name": name}, grab_immediately=True)
    first.close()
    del src


def ids(info):
    return info.phys, info.vendor, info.product, info.bustype, info.version


def test_ids_of_a_new_and_a_cloned_device():
    def info(name):
        return wait_for(lambda: map2.list_devices({"name": name}), f"device {name!r}")[0]

    src_name = unique("ids-src")
    given = {"phys": "map2-smoke/input0", "vendor": 0x1234, "product": 0xFFFF, "bustype": 3, "version": 0x110}
    src = map2.Writer(device_name=src_name, capabilities={"keys": True}, **given)
    src_info = info(src_name)
    assert ids(src_info) == tuple(given.values())

    plain_name, clone_name = unique("ids-plain"), unique("ids-clone")
    plain = map2.Writer(device_name=plain_name, clone_from=src_info.path)
    assert ids(info(plain_name)) == (None, 0, 0, 0, 0), "clone_from doesn't copy the ids"
    clone = map2.Writer(device_name=clone_name, clone_from=src_info.path, vendor=src_info.vendor, phys="other/input0")
    clone_info = info(clone_name)
    assert ids(clone_info) == ("other/input0", 0x1234, 0, 0, 0)
    assert clone_info.capabilities == src_info.capabilities

    # with phys= map2 opens /dev/uinput itself; events must arrive and close() must remove the device
    rec = Recorder(clone_name)
    clone.send("a")
    wait_for(lambda: ("a", "up") in rec.events, "a to be typed")
    clone.close()
    wait_for(lambda: not map2.list_devices({"name": clone_name}), "the device to disappear")
    del src, plain


def test_invalid_phys_is_a_device_error():
    for bad in ("a\0b", "x" * 2000):
        with pytest.raises(map2.DeviceError):
            map2.Writer(phys=bad)


def test_capabilities_abs_true_accepted_by_kernel():
    map2.Writer(device_name=unique("abs"), capabilities={"abs": True, "buttons": True})


def test_controller_capabilities_from_example():
    w = map2.Writer(
        device_name=unique("pad"),
        capabilities={
            "buttons": True,
            "abs": {
                "X": {"value": 128, "min": 0, "max": 255},
                "Y": {"value": 128, "min": 0, "max": 255},
                "hat0X": {"value": 0, "min": -1, "max": 1},
            },
        },
    )
    w.send("{absolute X 200}")
    w.flush()


def test_hotplug_connect_and_disconnect():
    name = unique("hotplug")
    connected, disconnected = [], []
    watcher = map2.Watcher(filter={"name": name})
    watcher.on_connect(lambda info: connected.append(info.name))
    watcher.on_disconnect(lambda info: disconnected.append(info.name))
    w = map2.Writer(device_name=name, capabilities={"keys": True})
    wait_for(lambda: connected == [name], "on_connect")
    w.close()
    wait_for(lambda: disconnected == [name], "on_disconnect")


def test_unplug_with_key_held_releases_downstream():
    src_name, out_name = unique("unplug-src"), unique("unplug-out")
    src = map2.Writer(device_name=src_name, capabilities={"keys": True})
    wait_for(lambda: map2.list_devices({"name": src_name}), "the source device")
    r = map2.Reader(filter={"name": src_name}, grab_immediately=True)
    out = map2.Writer(device_name=out_name, capabilities={"keys": True})
    map2.link([r, out])
    wait_for(lambda: r.devices, "the reader to open the source")
    rec = Recorder(out_name)
    src.send("{a down}")
    wait_for(lambda: ("a", "down") in rec.events, "a down")
    src.close()  # the source device disappears while 'a' is held
    wait_for(lambda: ("a", "up") in rec.events, "the synthetic release")


def test_frames_one_syn_per_key_step():
    """A tap is never written as one frame (down and up of the same key in one SYN frame get merged by
    consumers); the reader sees down and up as separate events."""
    name = unique("frames")
    w = map2.Writer(device_name=name, capabilities={"keys": True})
    rec = Recorder(name)
    w.send("aa")
    wait_for(lambda: len([e for e in rec.events if e[1] != "repeat"]) >= 4, "two taps")
    assert [e for e in rec.events if e[1] != "repeat"][:4] == [("a", "down"), ("a", "up")] * 2
