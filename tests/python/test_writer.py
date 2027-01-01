"""Writer: key holds are counted per upstream, like a desktop counts key presses per seat.

Two keyboards linked into one Writer share one virtual device; releasing a key on one of them must not release
it while the other still holds it.
"""

import os
import signal
import threading
import time

import pytest

import map2
from map2 import testing as t
from waiting import HOUR


@pytest.fixture
def kbds():
    return t.add_device("K1"), t.add_device("K2")


def two_readers(k1, k2):
    r1, r2, w = map2.Reader(filter=k1.path), map2.Reader(filter=k2.path), map2.Writer()
    map2.link([r1, w])
    map2.link([r2, w])
    t.settle()
    return r1, r2, w


def write(dev, events):
    dev.write(events)
    t.settle()  # one task per device: settle to order their events


def test_two_readers_key_stays_down_until_both_release(kbds):
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    write(k1, "+a")
    write(k2, "+a")
    write(k1, "-a")
    assert t.drain(w) == "+a"
    assert w.pressed_keys == {"a"}
    write(k2, "-a")
    assert t.drain(w) == "-a"
    assert w.pressed_keys == frozenset()


def test_one_reader_two_devices_shift_held_on_both(kbds):
    k1, k2 = kbds
    r, w = map2.Reader(filter={"kind": "keyboard"}), map2.Writer()
    map2.link([r, w])
    t.settle()
    write(k1, "+leftshift")
    write(k2, "+leftshift")
    write(k1, "-leftshift")
    write(k2, "b")
    assert t.drain(w) == "+leftshift +b -b"
    assert w.pressed_keys == {"left_shift"}
    write(k2, "-leftshift")
    assert t.drain(w) == "-leftshift"


def test_repeats_are_written_while_held(kbds):
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    write(k1, "+a")
    write(k2, "+a")
    write(k2, "=a")
    write(k1, "-a")
    write(k2, "=a")
    assert t.drain(w) == "+a =a =a"
    write(k2, "-a")
    assert t.drain(w) == "-a"


def test_through_one_mapper(kbds):
    """The mapper dedupes holds itself; its release may be attributed to the other device."""
    k1, k2 = kbds
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("a", "b")
    t.settle()
    write(k1, "+a")
    write(k2, "+a")
    write(k1, "-a")
    assert t.drain(w) == "+b"
    write(k2, "-a")
    assert t.drain(w) == "-b"
    assert w.pressed_keys == frozenset()


def test_direct_and_through_a_mapper(kbds):
    """The same key from a device and from a mapper: down once, up once both released it."""
    k1, _ = kbds
    r, m, w = map2.Reader(filter=k1.path), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    map2.link([r, w])
    t.settle()
    write(k1, "+a")
    assert t.drain(w) == "+a"
    write(k1, "-a")
    assert t.drain(w) == "-a"
    assert w.pressed_keys == frozenset()


def test_unplug_while_both_hold_keeps_the_key(kbds):
    k1, k2 = kbds
    r1, _, w = two_readers(k1, k2)
    write(k1, "+a +b")
    write(k2, "+a")
    t.drain(w)
    k1.unplug()
    t.settle()
    assert t.drain(w) == "-b", "only the key no one else holds is released"
    assert w.pressed_keys == {"a"}
    assert r1.devices == []
    write(k2, "-a")
    assert t.drain(w) == "-a"


def test_unplug_of_the_last_holder_releases(kbds):
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    write(k1, "+a")
    write(k2, "+a")
    t.drain(w)
    k1.unplug()
    k2.unplug()
    t.settle()
    assert t.drain(w) == "-a"
    assert w.pressed_keys == frozenset()


def test_unplug_through_mapper_while_both_hold(kbds):
    k1, k2 = kbds
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    t.settle()
    write(k1, "+a")
    write(k2, "+a")
    k1.unplug()
    t.settle()
    assert t.drain(w) == "+a"
    write(k2, "-a")
    assert t.drain(w) == "-a"


def test_release_all_forgets_every_hold(kbds):
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    write(k1, "+a")
    write(k2, "+a")
    w.send("{b down}")
    w.flush(timeout=HOUR)
    t.drain(w)
    w.release_all(timeout=HOUR)
    assert sorted(str(e) for e in t.drain(w)) == ["-a", "-b"]
    assert w.pressed_keys == frozenset()
    # the devices' own releases and repeats of keys released this way are not written again
    write(k1, "=a -a")
    write(k2, "-a")
    assert t.drain(w) == ""
    write(k1, "+a")
    assert t.drain(w) == "+a"


def test_send_while_a_device_holds_the_key(kbds):
    """send() is one more holder: a tap of a held key changes nothing, and its release doesn't steal the key."""
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    write(k1, "+leftctrl")
    w.send("{ctrl down}c{ctrl up}")
    w.flush(timeout=HOUR)
    assert t.drain(w) == "+leftctrl +c -c"
    assert w.pressed_keys == {"left_ctrl"}
    w.send("{left_ctrl up}")  # the script doesn't hold it
    w.flush(timeout=HOUR)
    assert t.drain(w) == ""
    write(k1, "-leftctrl")
    assert t.drain(w) == "-leftctrl"


def test_send_holds_until_the_script_releases(kbds):
    k1, k2 = kbds
    _, _, w = two_readers(k1, k2)
    w.send("{a down}{a down}")
    w.flush(timeout=HOUR)
    write(k1, "a")
    assert t.drain(w) == "+a", "neither the second down nor the device's tap is written"
    w.send("{a up}")
    w.flush(timeout=HOUR)
    assert t.drain(w) == "-a"


def test_unlink_releases_only_what_that_upstream_held(kbds):
    k1, k2 = kbds
    r1, _, w = two_readers(k1, k2)
    write(k1, "+a +b")
    write(k2, "+a")
    t.drain(w)
    assert r1.unlink_to(w)
    t.settle()
    assert t.drain(w) == "-b"
    assert w.pressed_keys == {"a"}
    write(k1, "-a -b")  # no longer linked
    write(k2, "-a")
    assert t.drain(w) == "-a"


def test_unlink_of_a_mapper_releases_its_keys(kbds):
    k1, _ = kbds
    r, m, w = map2.Reader(filter=k1.path), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("a", "b")
    t.settle()
    write(k1, "+a")
    assert t.drain(w) == "+b"
    w.unlink_from(m)
    t.settle()
    assert t.drain(w) == "-b"
    write(k1, "-a")
    assert t.drain(w) == ""


def test_device_linked_directly(kbds):
    """A Device linked on its own (not through its Reader) is a holder of its own."""
    k1, k2 = kbds
    r = map2.Reader(filter={"kind": "keyboard"})
    w = map2.Writer()
    t.settle()
    d1, d2 = sorted(r.devices, key=lambda d: d.name)
    d1.link_to(w)
    d2.link_to(w)
    write(k1, "+a")
    write(k2, "+a")
    write(k1, "-a")
    assert t.drain(w) == "+a"
    d2.unlink_to(w)
    t.settle()
    assert t.drain(w) == "-a"


def test_device_linked_while_its_reader_holds_a_key(kbds):
    r, w = map2.Reader(filter=kbds[0].path), map2.Writer()
    r.link_to(w)
    t.settle()
    write(kbds[0], "+a")
    r.devices[0].link_to(w)
    write(kbds[0], "-a")
    assert t.drain(w) == "+a -a"


def test_virtual_keys_from_two_upstreams_are_not_held_or_written(kbds):
    k1, k2 = kbds
    r1, r2, w = map2.Reader(filter=k1.path), map2.Reader(filter=k2.path), map2.Writer()
    m1, m2 = map2.Mapper(), map2.Mapper()
    m1.map("capslock", "{&nav}")
    m2.map("capslock", "{%launch}")
    map2.link([r1, m1, w])
    map2.link([r2, m2, w])
    t.settle()
    write(k1, "+capslock")
    write(k2, "+capslock")
    write(k1, "+a")
    write(k2, "+a")
    write(k1, "-a")
    assert t.drain(w) == "+a"
    assert w.pressed_keys == {"a"}
    write(k1, "-capslock")
    write(k2, "-capslock")
    write(k2, "-a")
    assert t.drain(w) == "-a"
    assert w.pressed_keys == frozenset()


def test_close_delay_is_validated():
    map2.Writer(close_delay=0).close()
    map2.Writer(close_delay=50).close()
    with pytest.raises(ValueError, match="close_delay"):
        map2.Writer(close_delay=-1)
    for bad in ("20", 2.5, True):
        with pytest.raises(TypeError, match="close_delay"):
            map2.Writer(close_delay=bad)


def test_ids_are_validated():
    for key in ("vendor", "product", "bustype", "version"):
        for ok in (0, 0xFFFF):
            map2.Writer(**{key: ok}).close()
        for bad in (-1, 0x10000, 2**80):
            with pytest.raises(ValueError, match=key):
                map2.Writer(**{key: bad})
        for bad in ("3", 3.0, True):
            with pytest.raises(TypeError, match=key):
                map2.Writer(**{key: bad})
    map2.Writer(phys="my-script/input0").close()
    with pytest.raises(TypeError, match="phys"):
        map2.Writer(phys=1)


def test_ctrl_c_while_closing_is_raised():
    w = map2.Writer()
    w.send("a" * 20_000)  # closing takes a while
    calling = threading.Event()
    interrupt = threading.Thread(target=lambda: (calling.wait(), os.kill(os.getpid(), signal.SIGINT)))
    interrupt.start()
    with pytest.raises(KeyboardInterrupt):
        calling.set()
        w.close(timeout=HOUR)
        interrupt.join()
        time.sleep(1)  # in case the writer was faster
    assert w.closed
