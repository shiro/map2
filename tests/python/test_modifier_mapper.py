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
from waiting import HOUR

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
        t.settle()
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


# --- dual-role keys: ModifierMapper(trigger, hold=...) ------------------------------------------------------


@pytest.fixture
def esc_ctrl(io):
    """capslock: escape when tapped, left ctrl when held with another key; caps+h/k stay explicit mappings."""
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl"))
    m = x.nodes[0]
    m.map_click("{esc}")
    m.map("h", "{left}")
    m.map_key("k", "up")
    return x


def test_hold_tap_runs_click(esc_ctrl):
    assert esc_ctrl("+capslock -capslock") == "esc"
    assert esc_ctrl.nodes[0].state().holding is False


def test_hold_unmapped_key_becomes_ctrl_combo(esc_ctrl):
    assert esc_ctrl("+capslock a -capslock") == "+leftctrl a -leftctrl"


def test_hold_stays_down_for_several_keys_and_repeat(esc_ctrl):
    assert esc_ctrl("+capslock +a =a -a b -capslock") == "+leftctrl +a =a -a b -leftctrl"


def test_hold_released_with_trigger_before_the_key(esc_ctrl):
    assert esc_ctrl("+capslock +a -capslock -a") == "+leftctrl +a -leftctrl -a"


def test_hold_state(esc_ctrl):
    m = esc_ctrl.nodes[0]
    esc_ctrl("+capslock")
    s = m.state()
    assert (s.trigger_down, s.tap_pending, s.holding) == (True, True, False)
    esc_ctrl("a")
    s = m.state()
    assert (s.trigger_down, s.tap_pending, s.holding) == (True, False, True)
    assert m.is_held("left_ctrl", side="output")
    esc_ctrl("-capslock")
    s = m.state()
    assert (s.trigger_down, s.tap_pending, s.holding) == (False, False, False)
    assert map2.Mapper().state().holding is None


@pytest.mark.parametrize(
    "inp, expected",
    [
        ("+capslock h -capslock", "left"),
        ("+capslock k -capslock", "up"),
        # once ctrl is held, explicit mappings run with it lifted and it comes back afterwards
        ("+capslock a h -capslock", "+leftctrl a -leftctrl left +leftctrl -leftctrl"),
        ("+capslock a +k =k -k -capslock", "+leftctrl a -leftctrl +up =up -up +leftctrl -leftctrl"),
        ("+capslock +a +k -k -a -capslock", "+leftctrl +a -leftctrl up +leftctrl -a -leftctrl"),
    ],
    ids=["seq", "key", "seq_while_holding", "key_while_holding", "key_while_other_key_held"],
)
def test_hold_explicit_mappings_win_and_are_not_combined(esc_ctrl, inp, expected):
    assert esc_ctrl(inp) == expected


def test_hold_engaging_breaks_out_of_a_held_layer_mapping(esc_ctrl):
    """caps+h is held as {left}; an unmapped key engaging ctrl must not turn the repeats into ctrl+left."""
    assert esc_ctrl("+capslock +h") == "+left"
    assert esc_ctrl("+x") == "-left +leftctrl +x"
    # repeats of the layer key are ignored from now on, the new key repeats with ctrl
    assert esc_ctrl("=h") == ""
    assert esc_ctrl("=x") == "=x"
    # release order: the broken-out key's release is swallowed, then x, then ctrl
    assert esc_ctrl("-h") == ""
    assert esc_ctrl("-x") == "-x"
    assert esc_ctrl("-capslock") == "-leftctrl"


def test_hold_engaging_after_layer_key_released_first(esc_ctrl):
    assert esc_ctrl("+capslock +h +x -h -x -capslock") == "+left -left +leftctrl +x -x -leftctrl"


def test_hold_mouse_button(esc_ctrl):
    assert esc_ctrl("+capslock btn_left -capslock") == "+leftctrl btn_left -leftctrl"


def test_hold_regular_modifiers_pass_through_and_dont_engage(esc_ctrl):
    assert esc_ctrl("+capslock leftshift -capslock") == "leftshift esc"
    assert esc_ctrl("+capslock +leftshift a -leftshift -capslock") == "+leftshift +leftctrl a -leftshift -leftctrl"


def test_hold_key_already_held_physically(esc_ctrl):
    """Holders are counted: ctrl goes up once neither the physical ctrl nor the trigger holds it."""
    assert esc_ctrl("+leftctrl +capslock a -capslock") == "+leftctrl a"
    assert esc_ctrl("-leftctrl") == "-leftctrl"


def test_hold_trigger_repeat_ignored(esc_ctrl):
    assert esc_ctrl("+capslock =capslock a =capslock -capslock") == "+leftctrl a -leftctrl"


def test_hold_reset_releases_hold(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock a") == "+leftctrl a"
    m.reset(timeout=HOUR)
    assert esc_ctrl() == "-leftctrl"
    assert m.state().holding is False
    # the trigger no longer acts as a modifier until pressed again: no click, keys pass through
    assert esc_ctrl("-capslock a") == "a"


def test_hold_release_all_releases_hold(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock a") == "+leftctrl a"
    m.release_all(timeout=HOUR)
    assert esc_ctrl() == "-leftctrl"
    # the trigger is still held: the next unmapped key engages hold again
    assert esc_ctrl("b -capslock c") == "+leftctrl b -leftctrl c"


def test_hold_released_on_unplug():
    kbd = t.add_device("Fake Keyboard")
    r, m, w = map2.Reader(filter=kbd.path), map2.ModifierMapper("capslock", hold="left_ctrl"), map2.Writer()
    map2.link([r, m, w])
    t.settle()
    kbd.write("+capslock +a")
    t.settle()
    assert t.drain(w) == "+leftctrl +a"
    kbd.unplug()
    t.settle()
    assert t.drain(w) == "-a -leftctrl"
    assert m.state().holding is False


def test_hold_ignores_virtual_modifiers_the_node_does_not_map(esc_ctrl):
    esc_ctrl("+&other")
    # h is an explicit mapping: it doesn't engage hold
    assert esc_ctrl("+capslock h -capslock") == "left"
    assert esc_ctrl("+capslock a -capslock") == "+leftctrl a -leftctrl"


@pytest.mark.parametrize("hold, out", [("{f13}", "f13"), ("f13", "f13"), ("ctrl", "leftctrl"), ("left_meta", "leftmeta")])
def test_hold_any_single_key(io, hold, out):
    x = io(map2.ModifierMapper("capslock", hold=hold))
    assert x("+capslock a -capslock") == f"+{out} a -{out}"


def test_hold_fallback_takes_precedence(io):
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl"))
    x.nodes[0].map_fallback(lambda key, state: "x" if state == "down" else None)
    assert x("+capslock a -capslock") == "x"


def test_hold_chained_modifier_mappers(io):
    """Downstream nodes see the hold key like a physical modifier (here it selects the "^a" mapping, which
    lifts ctrl for its output like any `^a -> c` mapping)."""
    inner = map2.ModifierMapper("tab")
    inner.map("a", "b")
    inner.map("^a", "c")
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl"), inner)
    assert x("+capslock +tab a -tab -capslock", run_timers=True) == "+leftctrl -leftctrl c +leftctrl -leftctrl"
    assert x("+tab a -tab", run_timers=True) == "b"


def test_hold_after(io):
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl", hold_after=200))
    m = x.nodes[0]
    m.map_click("{esc}")
    assert x("+capslock", advance=199) == ""
    assert m.state().tap_pending
    assert x(advance=1) == "+leftctrl"
    assert m.state().holding and not m.state().tap_pending
    assert x("btn_left -capslock") == "btn_left -leftctrl"
    # a quick tap still clicks; the stale timer doesn't fire later
    assert x("+capslock", advance=100) == ""
    assert x("-capslock") == "esc"
    assert x(advance=500) == ""
    assert x("a") == "a"


def test_hold_after_counts_from_the_last_press(io):
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl", hold_after=200))
    x.nodes[0].map_click("{esc}")
    x("+capslock", advance=150)
    assert x("-capslock") == "esc"
    # the first press's 200 ms end now, the second press's in another 150 ms
    assert x("+capslock", advance=50) == ""
    assert x(advance=149) == ""
    assert x(advance=1) == "+leftctrl"
    assert x("-capslock") == "-leftctrl"


def test_hold_after_does_nothing_after_a_mapped_key(io):
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl", hold_after=200))
    x.nodes[0].map("h", "{left}")
    assert x("+capslock h", advance=500) == "left"
    assert x("-capslock") == ""


@pytest.mark.parametrize("hold", ["a b", "^a", "a down", "nonsense_key", ""])
def test_hold_must_be_a_single_key(hold):
    with pytest.raises(map2.ParseError):
        map2.ModifierMapper("capslock", hold=hold)


@pytest.mark.parametrize("kwargs", [{"hold_after": 100}, {"hold": "ctrl", "hold_after": 0}, {"hold": "ctrl", "hold_after": -1}])
def test_hold_after_validation(kwargs):
    with pytest.raises(ValueError):
        map2.ModifierMapper("capslock", **kwargs)


def test_hold_can_be_a_virtual_modifier(io):
    mm = map2.ModifierMapper("capslock", hold="&nav")
    mm.map_click("{esc}")
    mm.map("j", "{down}")
    nav = map2.Mapper()
    nav.map("{&nav}h", "{left}")
    nav.map("*{&nav}k", "{up}")
    x = io(mm, nav)
    # an unmapped key engages &nav; the next node's layer maps it
    assert x("+capslock h") == "left"
    assert mm.state().holding and nav.is_held("&nav")
    assert x("h -capslock") == "left"
    assert not nav.is_held("&nav")
    # a tap alone still clicks
    assert x("capslock", run_timers=True) == "esc"
    # explicit mappings win and run with &nav lifted
    assert x("+capslock +j -j -capslock") == "down"
    # regular modifiers pass through without engaging it; `*` mappings downstream keep them
    assert x("+capslock +leftshift k -leftshift -capslock") == "+left_shift +up -up -left_shift"
    assert nav.pressed_keys == frozenset() and mm.output_keys == frozenset()


def test_virtual_trigger_with_hold():
    r, front = map2.Reader(filter={"kind": "keyboard"}), map2.Mapper()
    mm, w = map2.ModifierMapper("%layer", hold="left_ctrl"), map2.Writer()
    front.map_key("f13", "%layer")
    mm.map("h", "{left}")
    map2.link([r, front, mm, w])
    k = t.add_device("K")
    t.settle()
    k.write("+f13 h c -f13")
    t.settle()
    assert t.drain(w) == "+left -left +left_ctrl +c -c -left_ctrl"


def test_tap_duration(io):
    x = io(map2.ModifierMapper("tab", tap_duration=120))
    assert x("+tab -tab") == "+tab"
    assert x(advance=119) == ""
    assert x(advance=1) == "-tab"


@pytest.mark.parametrize("ms", [0, -5])
def test_tap_duration_validation(ms):
    with pytest.raises(ValueError, match="tap_duration"):
        map2.ModifierMapper("tab", tap_duration=ms)


# --- interrupt(): act as if another key was pressed ----------------------------------------------------------


def test_interrupt_cancels_click(io):
    x = io(map2.ModifierMapper("capslock"))
    m = x.nodes[0]
    m.map_click("{esc}")
    m.map("a", "b")
    assert x("+capslock") == ""
    m.interrupt()
    assert x() == ""
    assert m.state().tap_pending is False
    # only the click is gone: the layer stays active until the trigger is released
    assert m.state().trigger_down is True
    assert x("a") == "b"
    assert x("-capslock") == ""
    assert x("a") == "a"
    # the next tap clicks again
    assert x("+capslock -capslock") == "esc"


def test_interrupt_engages_hold(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock") == ""
    m.interrupt()
    assert esc_ctrl() == "+leftctrl"
    assert m.state().holding is True
    # ctrl stays held while the trigger is held, released only with the trigger
    assert esc_ctrl("b") == "b"
    assert m.is_held("left_ctrl", side="output")
    # a second interrupt and further keys don't press it again
    m.interrupt()
    assert esc_ctrl("a -capslock") == "a -leftctrl"


def test_interrupt_while_trigger_up_does_nothing(esc_ctrl):
    m = esc_ctrl.nodes[0]
    m.interrupt()
    assert esc_ctrl() == ""
    assert esc_ctrl("+capslock -capslock") == "esc"


def test_interrupt_from_another_device():
    """A mouse click on another device (through its own chain) interrupts the keyboard's trigger."""
    kbd, mouse = t.add_device("K"), t.add_device("M", kind="mouse")
    caps = map2.ModifierMapper("capslock")
    caps.map_click("{esc}")
    kr, kw = map2.Reader(filter=kbd.path), map2.Writer()
    mr, mm, mw = map2.Reader(filter=mouse.path), map2.Mapper(), map2.Writer()

    def on_mouse(key, state):
        if state == "down":
            caps.interrupt()
        return True

    mm.map_fallback(on_mouse)
    map2.link([kr, caps, kw])
    map2.link([mr, mm, mw])
    t.settle()
    kbd.write("+capslock")
    t.settle()
    mouse.write("btn_left")
    t.settle()
    kbd.write("-capslock")
    t.settle()
    assert t.drain(mw) == "btn_left"
    assert t.drain(kw) == ""


def test_interrupt_during_click_in_flight_does_nothing(io):
    """The trigger is up and its default click still holds the key for tap_duration: no-op, the click finishes
    normally."""
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl"))
    m = x.nodes[0]
    assert x("+capslock -capslock") == "+capslock"
    m.interrupt()
    assert x() == ""
    assert m.state().holding is False
    assert x(advance=TAP_MS) == "-capslock"


def test_interrupt_after_click_ran_does_nothing(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock -capslock") == "esc"
    m.interrupt()
    assert esc_ctrl("a") == "a"


def test_interrupt_when_already_holding_does_nothing(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock a") == "+leftctrl a"
    m.interrupt()
    assert esc_ctrl() == ""
    assert esc_ctrl("-capslock") == "-leftctrl"


def test_interrupt_after_mapped_key_engages_hold_like_an_unmapped_key(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock h") == "left"
    m.interrupt()
    assert esc_ctrl() == "+leftctrl"
    assert esc_ctrl("-capslock") == "-leftctrl"


def test_interrupt_breaks_out_of_a_held_layer_mapping(esc_ctrl):
    m = esc_ctrl.nodes[0]
    assert esc_ctrl("+capslock +h") == "+left"
    m.interrupt()
    assert esc_ctrl() == "-left +leftctrl"
    assert esc_ctrl("-h -capslock") == "-leftctrl"


def test_interrupt_before_hold_after_engages_early(io):
    x = io(map2.ModifierMapper("capslock", hold="left_ctrl", hold_after=200))
    m = x.nodes[0]
    m.map_click("{esc}")
    assert x("+capslock", advance=50) == ""
    m.interrupt()
    assert x() == "+leftctrl"
    # the hold_after timer is stale now
    assert x(advance=500) == ""
    assert x("-capslock") == "-leftctrl"


def test_callback_names_ignore_a_modifier_used_as_the_trigger(io):
    x = io(map2.ModifierMapper("left_shift"))
    seen = []
    x.nodes[0].map("a", lambda key, state: seen.append(key))
    x("+left_shift a -left_shift")
    assert seen == ["a", "a"]


def test_reset_while_trigger_held_skips_its_up_mapping(io):
    x = io(map2.ModifierMapper("tab"))
    m = x.nodes[0]
    m.map("tab up", "u")
    assert x("+tab +a -a -tab") == "a u"
    x("+tab +a -a")
    m.reset(timeout=HOUR)
    assert x("-tab") == ""


def test_interrupt_after_reset_does_nothing(esc_ctrl):
    m = esc_ctrl.nodes[0]
    esc_ctrl("+capslock")
    m.reset(timeout=HOUR)
    m.interrupt()
    assert esc_ctrl() == ""
    assert esc_ctrl("-capslock a") == "a"


def test_interrupt_with_trigger_held_on_two_sources():
    r, m, w = map2.Reader(filter={"kind": "keyboard"}), map2.ModifierMapper("capslock"), map2.Writer()
    m.map_click("{esc}")
    map2.link([r, m, w])
    k1, k2 = t.add_device("K1"), t.add_device("K2")
    t.settle()
    k1.write("+capslock")
    k2.write("+capslock")
    t.settle()
    m.interrupt()
    k1.write("-capslock")
    k2.write("-capslock")
    t.settle()
    assert t.drain(w) == ""
