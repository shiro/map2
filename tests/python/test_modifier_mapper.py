"""ModifierMapper. Ported from examples/tests/{custom_modifier,shift_tab}.rs.

Old -> new:
  custom_modifier::basic2, basic3                 -> test_mapped_key_while_held_passthrough_otherwise
  custom_modifier::basic1, out_of_order_post1/2   -> test_modifier_released_before_modded_key
  custom_modifier::out_of_order_pre1/2/3          -> test_key_held_before_modifier_stays_unmodded[...]
  custom_modifier::with_modifier1                 -> test_hardware_modifier_combined_with_custom
  shift_tab::tab_tap                              -> test_tap_emits_modifier_key
  shift_tab::shift_tab_*                          -> test_hardware_modifier_does_not_cancel_tap[...]

The tap delay (50 ms) runs on the virtual clock. While the current implementation sleeps inside the event
handler the node's queue is blocked, so input after a tap is pushed after advancing time.
"""

import pytest

import map2
from map2 import testing as t

TAP_MS = 50


@pytest.fixture
def caps(io):
    x = io(map2.ModifierMapper("capslock"))
    m = x.nodes[0]
    m.map("a", "b")
    m.map("#q", "w")
    return x


def test_mapped_key_while_held_passthrough_otherwise(caps):
    assert caps("a +capslock a -capslock c") == "a b c"
    for _ in range(3):
        assert caps("+capslock a -capslock") == "b"


def test_modifier_released_before_modded_key(caps):
    assert caps("+capslock +a -capslock") == "+b"
    assert caps("-a a") == "-b a"
    for _ in range(2):
        assert caps("+capslock +a -capslock -a") == "b"


@pytest.mark.parametrize(
    "inp, expected",
    [
        ("+a +capslock -a -capslock", "a capslock"),
        ("+b +capslock -b -capslock", "b capslock"),
        ("+b +capslock =b -b -capslock", "+b =b -b capslock"),
    ],
    ids=["pre1", "pre2", "pre3"],
)
def test_key_held_before_modifier_stays_unmodded(caps, inp, expected):
    assert caps(inp, run_timers=True) == expected


def test_hardware_modifier_combined_with_custom(caps):
    assert caps("+capslock +left_meta q -left_meta -capslock", run_timers=True) == "left_meta w left_meta"


@pytest.fixture
def tab(io):
    x = io(map2.ModifierMapper("tab"))

    def fn(key, state):
        if state != "down":
            return None
        return "{alt down}{meta down}{shift down}" + key + "{alt up}{meta up}{shift up}"

    x.nodes[0].map_fallback(fn)
    return x


def test_tap_emits_modifier_key(tab):
    assert tab("+tab -tab") == "+tab"
    assert tab(advance=TAP_MS) == "-tab"


@pytest.mark.parametrize(
    "steps, expected",
    [
        (["+left_shift +tab -tab", "-left_shift"], "+left_shift tab -left_shift"),
        (["+tab +left_shift -tab", "-left_shift"], "+left_shift tab -left_shift"),
        (["+tab +left_shift -left_shift -tab"], "+left_shift -left_shift tab"),
    ],
    ids=["shift_first", "tab_first", "tab_first_shift_released_last"],
)
def test_hardware_modifier_does_not_cancel_tap(tab, steps, expected):
    out = t.Events()
    for s in steps:
        out += tab(s, run_timers=True)
    assert out == expected


def test_fallback_receives_key_and_state(io):
    x = io(map2.ModifierMapper("tab"))
    calls = []
    x.nodes[0].map_fallback(lambda key, state: calls.append((key, state)))
    x("+tab a -tab", run_timers=True)
    assert ("a", "down") in calls


def test_tap_release_does_not_block_following_input(caps):
    """The tap's key-up must be a timer, not a sleep inside the handler: input right after a tap is
    processed without advancing time."""
    out = caps("+capslock -capslock")
    t.push(caps.r, "c")
    try:
        t.settle(timeout=0.5)
    finally:
        # unblock the node so it can be dropped (today the tap sleep holds the mapper's lock; E8/E10)
        while t._fire_all_timers():
            t.settle()
    assert out + t.drain(caps.w) == "+capslock -capslock c"


def test_constructor_rejects_flags_and_trailing():
    with pytest.raises(Exception):
        map2.ModifierMapper("^a")


# --- trigger held on several sources -----------------------------------------------------------------------

def _two_keyboards():
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.ModifierMapper("capslock"), map2.Writer()
    map2.link([r, m, w])
    m.map("a", "x")
    k1, k2 = t.add_device("K1"), t.add_device("K2")
    t.settle()
    return k1, k2, w


def test_trigger_stays_on_while_any_source_holds_it():
    k1, k2, w = _two_keyboards()
    k1.write("+capslock")
    t.settle()
    k2.write("+capslock -capslock")  # not the last release: no tap, layer stays on
    t.settle()
    k1.write("+a -a")
    t.settle()
    assert t.drain(w) == "+x -x"
    k1.write("-capslock")  # the last release; "a" was used as a layer key, so no tap
    k1.write("+a -a")
    t.settle()
    assert t.drain(w) == "+a -a"


def test_tap_fires_on_last_release_only():
    k1, k2, w = _two_keyboards()
    k1.write("+capslock")
    t.settle()
    k2.write("+capslock -capslock")
    t.settle()
    assert t.drain(w) == ""
    k1.write("-capslock")
    t.settle()
    assert t.drain(w) == "+capslock"
    t.advance(TAP_MS)
    t.settle()
    assert t.drain(w) == "-capslock"


def test_unplugging_a_source_holding_the_trigger_is_not_a_tap():
    k1, k2, w = _two_keyboards()
    k1.write("+capslock")
    t.settle()
    k1.unplug()
    t.settle()
    t.advance(TAP_MS)
    assert t.drain(w) == ""
    k2.write("+a -a")
    t.settle()
    assert t.drain(w) == "+a -a"  # the layer is off again


@pytest.mark.parametrize("front", ["Mapper", "TextMapper", "ChordMapper", "two"])
def test_unplug_through_nodes_in_front_is_not_a_tap(front):
    fronts = {
        "Mapper": [map2.Mapper()],
        "TextMapper": [map2.TextMapper()],
        "ChordMapper": [map2.ChordMapper()],
        "two": [map2.Mapper(), map2.TextMapper()],
    }[front]
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.ModifierMapper("capslock"), map2.Writer()
    m.map_click("{esc}")
    map2.link([r, *fronts, m, w])
    k1 = t.add_device("K1")
    t.settle()
    k1.write("+capslock")
    t.settle()
    k1.unplug()
    t.settle()
    t.advance(TAP_MS)
    t.settle()
    assert t.drain(w) == ""


def test_virtual_trigger_held_on_two_keyboards_and_unplugged():
    r, front = map2.Reader(filter={"kind": "keyboard"}), map2.Mapper()
    m, w = map2.ModifierMapper("%layer"), map2.Writer()
    front.map_key("f13", "%layer")
    m.map("h", "{left}")
    m.map_click("{esc}")
    map2.link([r, front, m, w])
    k1, k2 = t.add_device("K1"), t.add_device("K2")
    t.settle()
    for dev, ev in [(k1, "+f13"), (k2, "+f13"), (k1, "-f13"), (k2, "h")]:
        dev.write(ev)
        t.settle()
    assert t.drain(w) == "+left -left"  # still held by K2: no tap, layer on
    k2.unplug()
    t.settle()
    t.advance(TAP_MS)
    t.settle()
    assert t.drain(w) == ""  # unplugging the last holder is not a tap
    k1.write("h")
    t.settle()
    assert t.drain(w) == "+h -h"
