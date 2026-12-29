"""Chains of key nodes fed by more than one device (or by a device and the script).

Key nodes track input keys per source and ignore a release from a source that never pressed the key, so every
repeat/release a node emits must carry the same source tag as the press it ends, whichever source's event was
being handled when it was emitted. These tests feed chains of 2-3 nodes from several fake devices and check that
nothing gets stuck downstream.
"""

import random

import pytest

import map2
from map2 import testing as t
from waiting import HOUR

from test_invariants import FACTORIES, check

# the random chains from test_invariants include destinations such as "^c" that map() warns about on purpose
pytestmark = pytest.mark.filterwarnings("ignore::UserWarning")


def write(dev, events):
    dev.write(events)
    t.settle()  # one task per device: settle to order events across devices


def keyboards(n=2):
    devs = [t.add_device(f"K{i}") for i in range(n)]
    r = map2.Reader(filter={"kind": "keyboard"})
    return devs, r


def test_script_press_release_around_another_devices_event():
    kbd, mouse = t.add_device("Kbd"), t.add_device("Mouse", kind="mouse")
    r = map2.Reader(filter=[{"kind": "keyboard"}, {"kind": "mouse"}])
    m1, mm, w = map2.Mapper(), map2.ModifierMapper("capslock"), map2.Writer()
    map2.link([r, m1, mm, w])
    t.settle()
    write(kbd, "+a -a")
    m1.press("leftshift")
    t.settle()
    write(mouse, "rel:x:5")
    m1.release("leftshift")
    t.settle()
    assert t.drain(w) == "+a -a +leftshift rel:x:5 -leftshift"
    assert w.pressed_keys == frozenset()
    assert mm.pressed_keys == frozenset()


def test_modifier_lifted_and_restored_for_another_devices_key():
    (k1, k2), r = keyboards()
    m1, m2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, m1, m2, w])
    m1.map("^a", "b")
    t.settle()
    for dev, ev in [(k1, "+leftctrl"), (k2, "+a"), (k2, "-a"), (k1, "-leftctrl")]:
        write(dev, ev)
    assert t.drain(w) == "+leftctrl -leftctrl +b -b +leftctrl -leftctrl"
    assert w.pressed_keys == frozenset()
    assert m2.pressed_keys == frozenset()


@pytest.mark.parametrize("second", ["mapper", "modifier", "chord", "text"])
def test_same_key_held_on_two_devices_through_two_nodes(second):
    (k1, k2), r = keyboards()
    nodes = {
        "mapper": map2.Mapper,
        "modifier": lambda: map2.ModifierMapper("capslock"),
        "chord": map2.ChordMapper,
        "text": map2.TextMapper,
    }
    m1, n2, w = map2.Mapper(), nodes[second](), map2.Writer()
    map2.link([r, m1, n2, w])
    t.settle()
    for dev, ev in [(k1, "+a"), (k2, "+a"), (k1, "-a"), (k2, "-a")]:
        write(dev, ev)
    assert t.drain(w) == "+a -a"
    assert w.pressed_keys == frozenset()
    assert n2.pressed_keys == frozenset()


def test_three_node_chain_with_modifier_on_other_device():
    (k1, k2), r = keyboards()
    m1, chord, text, w = map2.Mapper(), map2.ChordMapper(), map2.TextMapper(), map2.Writer()
    map2.link([r, m1, chord, text, w])
    m1.map("+x", "q")
    t.settle()
    for dev, ev in [(k1, "+leftshift"), (k2, "+x"), (k2, "-x"), (k1, "-leftshift")]:
        write(dev, ev)
    t.run_timers()
    check(t.drain(w), "three-node chain")
    assert w.pressed_keys == frozenset()
    assert text.pressed_keys == frozenset()


def test_downstream_modifier_scope_still_sees_the_device():
    """Releases keep the press's tag, so a modifier_scope="node" mapper further down still attributes keys to
    the device that pressed them."""
    (k1, k2), r = keyboards()
    m1, m2, w = map2.Mapper(), map2.Mapper(modifier_scope="node"), map2.Writer()
    map2.link([r, m1, m2, w])
    m2.map("^a", "x")
    t.settle()
    write(k1, "+leftctrl")
    write(k2, "+a -a")
    assert t.Event("+x") not in t.drain(w)
    write(k1, "+a -a")
    write(k1, "-leftctrl")
    assert t.drain(w) == "-leftctrl +x -x +leftctrl -leftctrl"
    assert m2.pressed_keys == frozenset()


@pytest.mark.parametrize("scope", ["node", "shared"])
def test_modifier_scope_decides_what_ends_a_mapping(scope):
    (k1, k2), r = keyboards()
    m, w = map2.Mapper(modifier_scope=scope), map2.Writer()
    m.map_key("^a", "x")
    map2.link([r, m, w])
    t.settle()
    write(k1, "+leftctrl +a")
    assert t.drain(w) == "+leftctrl -leftctrl +x"
    write(k2, "+leftshift -leftshift")
    if scope == "node":  # ctrl is still the only modifier of the first keyboard
        assert t.drain(w) == "+leftshift -leftshift"
        write(k1, "-leftctrl")
        assert t.drain(w) == "-x"
    else:
        assert t.drain(w) == "-x +leftshift +leftctrl -leftshift"
        write(k1, "-leftctrl")
        assert t.drain(w) == "-leftctrl"
    write(k1, "-a")
    assert t.drain(w) == ""


def test_frame_with_a_key_that_another_device_holds():
    (k1, k2), r = keyboards()
    w = map2.Writer()
    r.link_to(w)
    t.settle()
    write(k1, "+a")
    write(k2, "+a +b")  # the application already sees a: only b is new, and the frame still ends
    write(k2, "-a")  # nothing left to write: no empty frame
    write(k2, "-b")
    assert t.drain(w, frames=True) == "+a | +b | -b |"


def test_pressed_keys_by_source_lists_each_device():
    (k1, k2), r = keyboards()
    m = map2.Mapper()
    r.link_to(m)
    t.settle()
    write(k1, "+a")
    write(k2, "+a +b")
    assert sorted(map(sorted, m.state().pressed_keys_by_source.values())) == [["a"], ["a", "b"]]


def test_unplug_while_another_device_holds_the_key():
    (k1, k2), r = keyboards()
    m1, m2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, m1, m2, w])
    t.settle()
    write(k1, "+leftshift")
    write(k2, "+leftshift")
    k1.unplug()
    t.settle()
    # still held on the second keyboard
    assert w.pressed_keys == frozenset({"left_shift"})
    assert t.Event("-leftshift") not in t.drain(w)
    write(k2, "-leftshift")
    assert t.drain(w) == "-leftshift"
    assert w.pressed_keys == frozenset()
    assert m2.pressed_keys == frozenset()


def test_reset_after_two_device_activity_releases_everything():
    (k1, k2), r = keyboards()
    m1, mm, w = map2.Mapper(), map2.ModifierMapper("capslock"), map2.Writer()
    map2.link([r, m1, mm, w])
    m1.map("^a", "b")
    t.settle()
    write(k1, "+leftctrl")
    write(k2, "+a")
    m1.reset(timeout=HOUR)
    t.settle()
    write(k2, "-a")
    write(k1, "-leftctrl")
    check(t.drain(w), "reset")
    assert w.pressed_keys == frozenset()
    assert mm.pressed_keys == frozenset()


# --- randomized ---------------------------------------------------------------------------------------------

KEYS = ["a", "b", "q", "x", "leftshift", "rightshift", "leftctrl", "leftmeta", "capslock"]
SEEDS = range(40)


def random_steps(rng, devices, n=40):
    """Interleaved events of several devices (each device's own events are valid), plus script press/release on
    the first node and clock advances. Every key is released at the end."""
    held = {d: [] for d in range(devices)}
    script = []
    steps = []
    for _ in range(n):
        r = rng.random()
        if r < 0.08:
            free = [k for k in KEYS if k not in script]
            if script and rng.random() < 0.5:
                steps.append(("release", script.pop(rng.randrange(len(script)))))
            elif free:
                k = rng.choice(free)
                script.append(k)
                steps.append(("press", k))
            continue
        if r < 0.13:
            steps.append(("advance", rng.choice([10, 60])))
            continue
        d = rng.randrange(devices)
        free = [k for k in KEYS if k not in held[d]]
        if held[d] and r < 0.45:
            steps.append((d, f"-{held[d].pop(rng.randrange(len(held[d])))}"))
        elif held[d] and r < 0.55:
            steps.append((d, f"={rng.choice(held[d])}"))
        elif free:
            k = rng.choice(free)
            held[d].append(k)
            steps.append((d, f"+{k}"))
    tail = [(d, f"-{k}") for d, ks in held.items() for k in ks] + [("release", k) for k in script]
    rng.shuffle(tail)
    return steps + tail


def run_steps(devs, first, steps):
    for kind, arg in steps:
        if kind == "press":
            first.press(arg)
            t.settle()
        elif kind == "release":
            first.release(arg)
            t.settle()
        elif kind == "advance":
            t.advance(arg)
        else:
            write(devs[kind], arg)
    t.run_timers()


@pytest.mark.parametrize("seed", SEEDS)
def test_random_two_device_chains(seed):
    rng = random.Random(f"two-devices-{seed}")
    kinds = ["mapper"] + [rng.choice(list(FACTORIES)) for _ in range(rng.randint(1, 2))]
    nodes = [FACTORIES[k](rng) for k in kinds]
    devs, r = keyboards(2)
    w = map2.Writer()
    map2.link([r, *nodes, w])
    t.settle()
    steps = random_steps(rng, 2)
    run_steps(devs, nodes[0], steps)
    context = f"chain {kinds} seed={seed} steps={steps!r}"
    check(t.drain(w), context)
    assert w.pressed_keys == frozenset(), context
    for n in nodes:
        assert n.pressed_keys == frozenset() and n.output_keys == frozenset(), context


# --- unplug handover ----------------------------------------------------------------------------------------


def _handover_chain():
    (k1, k2), r = keyboards()
    m1, m2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    calls = []
    m2.map("a", lambda *_: calls.append("a"))
    m2.map("b", "xy")
    map2.link([r, m1, m2, w])
    t.settle()
    return k1, k2, m2, w, calls


def test_unplug_handover_does_not_replay_downstream_mappings():
    k1, k2, m2, w, calls = _handover_chain()
    for dev in (k1, k2):
        write(dev, "+a")
        write(dev, "+b")
    assert t.drain(w) == "+x -x +y -y"
    assert calls == ["a"]
    k1.unplug()
    t.settle()
    # nothing was pressed: no second callback, no sequence typed again
    assert t.drain(w) == ""
    assert calls == ["a"]
    # the keys now belong to the second keyboard and end with its release
    write(k2, "-a")
    write(k2, "-b")
    assert t.drain(w) == ""
    assert w.pressed_keys == frozenset()
    assert m2.pressed_keys == frozenset()
    write(k2, "+b -b")
    assert t.drain(w) == "+x -x +y -y"  # the mapping still works afterwards


def test_unplug_handover_of_a_latched_key_does_not_replay_downstream_mappings():
    (k1,), r = keyboards(1)
    m1, m2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    m1.map("a", "{x down}")
    m2.map("x", "yz")
    map2.link([r, m1, m2, w])
    t.settle()
    write(k1, "+a -a")
    assert t.drain(w) == "+y -y +z -z"
    k1.unplug()
    t.settle()
    assert t.drain(w) == ""  # handed over to the script, not pressed again
    m1.reset(timeout=HOUR)
    t.settle()
    assert w.pressed_keys == frozenset()
    assert m2.pressed_keys == frozenset()


def test_unplug_handover_of_a_key_that_another_node_holds_too():
    (k1,), r = keyboards(1)
    m1, other, m2, w = map2.Mapper(), map2.Mapper(), map2.Mapper(), map2.Writer()
    m1.map("a", "{x down}")
    map2.link([r, m1, m2, w])
    other.link_to(m2)
    other.press("x")
    t.settle()
    write(k1, "+a -a")
    k1.unplug()
    t.settle()
    m1.reset(timeout=HOUR)
    other.reset(timeout=HOUR)
    t.settle()
    assert t.drain(w) == "+x -x"
    assert m2.pressed_keys == frozenset()


def test_unplug_handover_through_three_nodes_and_a_modifier():
    (k1, k2), r = keyboards()
    m1, m2, m3, w = map2.Mapper(), map2.Mapper(), map2.Mapper(), map2.Writer()
    m3.map("^a", "b")
    map2.link([r, m1, m2, m3, w])
    t.settle()
    write(k1, "+leftctrl")
    write(k2, "+leftctrl")
    assert t.drain(w) == "+leftctrl"
    k1.unplug()
    t.settle()
    assert t.drain(w) == ""
    write(k2, "+a -a")
    assert t.drain(w) == "-leftctrl +b -b +leftctrl"
    write(k2, "-leftctrl")
    assert t.drain(w) == "-leftctrl"
    assert w.pressed_keys == frozenset()


def test_virtual_modifier_held_on_two_devices_keeps_its_source_tag():
    (k1, k2), r = keyboards()
    base, nav, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, base, nav, w])
    base.map("capslock", "{&nav}")
    nav.map("{&nav}h", "{left}")
    t.settle()
    for dev, ev in [(k1, "+capslock"), (k2, "+capslock"), (k1, "-capslock"), (k2, "+h -h"), (k2, "-capslock")]:
        write(dev, ev)
    write(k1, "+h -h")
    assert t.drain(w) == "+left -left +h -h"
    assert nav.pressed_keys == frozenset()
    assert w.pressed_keys == frozenset()


def test_virtual_key_held_on_two_devices_through_two_nodes():
    (k1, k2), r = keyboards()
    base, n2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, base, n2, w])
    base.map("a", "{%launch}")
    n2.map("%launch", "x")
    t.settle()
    for dev, ev in [(k1, "+a"), (k2, "+a"), (k1, "-a"), (k2, "-a")]:
        write(dev, ev)
    assert t.drain(w) == "+x -x"
    assert n2.pressed_keys == frozenset()
    assert w.pressed_keys == frozenset()


def test_unplug_hands_over_a_virtual_key_without_replaying_mappings():
    (k1, k2), r = keyboards()
    base, n2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, base, n2, w])
    base.map("a", "{%launch}")
    calls = []
    n2.map("%launch", lambda k, s: calls.append(s))
    t.settle()
    write(k1, "+a")
    write(k2, "+a")
    k1.unplug()
    t.settle()
    write(k2, "-a")
    assert calls == ["down", "up"]
    assert n2.pressed_keys == frozenset()
