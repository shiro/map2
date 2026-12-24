"""Mapper behaviour. Ported from examples/tests/{a_to_b,breaking_mappings}.rs plus gap cases (DT§4.2).

Old -> new:
  a_to_b::simple1                      -> test_click_maps_to_click
  a_to_b::simple2, mapper_unrelated_1  -> test_unmapped_keys_pass_through_with_rollover
  a_to_b::cover1, partial1             -> test_modded_click_releases_and_restores_modifier
  a_to_b::click1..4                    -> test_split_mapping_modifier_restore[1..4]
  breaking_mappings::break1..4         -> test_release_follows_press[...]
"""

import pytest

import map2
from map2 import testing as t


@pytest.fixture
def m_io(io):
    """The a_to_b.py / breaking_mappings.py mapping tables."""
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("a", "b")
    m.map("#q", "t")
    # compatible
    m.map_key("#1 down", "^a down")
    m.nop("#1 repeat")
    m.map_key("#1 up", "^a up")
    # compatible
    m.map_key("#2 down", "^b down")
    m.map("#2 repeat", lambda *_: None)
    m.map_key("#2 up", "^b up")
    # not compatible - repeat has different mods
    m.map_key("#3 down", "^c down")
    m.map_key("#3 up", "^c up")
    # not compatible - down and up have different mods
    m.map_key("#4 down", "^d down")
    m.nop("#4 repeat")
    m.map_key("#4 up", "!d up")
    return x


def test_click_maps_to_click(m_io):
    assert m_io("a") == "b"
    assert m_io("+a =a -a") == "+b =b -b"


def test_unmapped_keys_pass_through_with_rollover(m_io):
    assert m_io("+z +x") == "+z +x"
    assert m_io("-z -x") == "-z -x"
    assert m_io("c") == "c"


def test_modded_click_releases_and_restores_modifier(m_io):
    # meta still held after the mapped key: meta is re-pressed (partial1)
    assert m_io("+leftmeta q") == "leftmeta t +leftmeta"
    # meta released afterwards (cover1)
    assert m_io("-leftmeta") == "-leftmeta"
    assert m_io("i +leftmeta q -leftmeta space") == "i leftmeta t leftmeta space"


@pytest.mark.parametrize(
    "key, expected",
    [
        ("1", "leftmeta +leftctrl a -leftctrl leftmeta"),
        ("2", "leftmeta +leftctrl b -leftctrl leftmeta"),
        ("3", "leftmeta +leftctrl +c -leftctrl leftmeta +leftctrl -c -leftctrl leftmeta"),
        ("4", "leftmeta +leftctrl +d -leftctrl leftmeta +leftalt -d -leftalt leftmeta"),
    ],
    ids=["click1", "click2", "click3", "click4"],
)
def test_split_mapping_modifier_restore(m_io, key, expected):
    assert m_io(f"+leftmeta {key} -leftmeta") == expected


# --- release follows press / break-out (decision 1, E5) ---------------------------------------------------

def test_break_out_when_modifier_released_first(m_io):  # break1 + break2
    assert m_io("+leftmeta +q -leftmeta") == "+leftmeta -leftmeta +t -t"
    assert m_io("=q -q") == ""  # repeat and up of the physically held key are swallowed


def test_break_out_when_other_key_pressed(m_io):  # break3
    assert m_io("+leftmeta +q +w") == "+leftmeta -leftmeta +t -t +leftmeta +w"


def test_break_out_when_modifier_added(m_io):  # break4
    assert m_io("+leftmeta +q leftshift -q") == "+leftmeta -leftmeta +t -t +leftshift +leftmeta -leftshift"


def test_rollover_a_shift_a_up_releases_b(io):
    x = io(map2.Mapper())
    x.nodes[0].map("a", "b")
    out = x("+a +leftshift -a -leftshift")
    assert out.count(t.Event("+b")) == out.count(t.Event("-b")) == 1


def test_ctrl_released_before_key_no_stray_up(io):
    x = io(map2.Mapper())
    x.nodes[0].map("^a", "b")
    assert x("+leftctrl +a -leftctrl -a") == "+leftctrl -leftctrl +b -b"


def test_exact_modifier_match(io):
    """`a -> b` doesn't fire while shift is held (modifiers must match exactly)."""
    x = io(map2.Mapper())
    x.nodes[0].map("a", "b")
    assert x("+leftshift a -leftshift") == "+leftshift a -leftshift"


def test_right_modifier_matches_either_side(io):
    x = io(map2.Mapper())
    x.nodes[0].map("^a", "b")
    assert x("+rightctrl a -rightctrl") == "+rightctrl -rightctrl b +rightctrl -rightctrl"


def test_map_key_to_modifier_then_combo_layering(io):
    m1, m2 = map2.Mapper(), map2.Mapper()
    x = io(m1, m2)
    m1.map_key("capslock", "leftctrl")
    m2.map("^c", "x")
    assert x("+capslock c -capslock") == "+leftctrl -leftctrl x +leftctrl -leftctrl"


def test_rel_abs_pass_through_without_handler(io):
    x = io(map2.Mapper())
    assert x("rel:x:5 rel:y:-3 abs:x:100") == "rel:x:5 rel:y:-3 abs:x:100"


def test_rel_handler_called_with_axis_and_value(io):
    x = io(map2.Mapper())
    calls = []

    def h(axis, value):
        calls.append((axis, value))
        return True

    x.nodes[0].map_relative(h)
    assert x("rel:x:5") == "rel:x:5"
    assert calls == [("rel_x", 5)]


def test_callback_return_str_emits_sequence(io):
    x = io(map2.Mapper())
    x.nodes[0].map("a", lambda *_: "xy")
    out = x("+a")
    assert out == "x y"


def test_callback_return_true_passes_event_false_none_drop(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("a", lambda *_: True)
    m.map("b", lambda *_: False)
    m.map("c", lambda *_: None)
    assert x("+a") == "+a"
    assert x("+b +c") == ""


def test_send_goes_through_own_mappings(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("a", "b")
    m.send("a")
    assert x() == "b"


def test_send_after_bypasses_own_mappings(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("a", "b")
    m.send_after("a")
    assert x() == "a"


def test_send_long_sequence_no_loss(io):
    x = io(map2.Mapper())
    x.nodes[0].send("a" * 200)
    out = x()
    assert len(out) == 400


def test_mapper_reset_releases_held_outputs(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("a", "b")
    assert x("+a") == "+b"
    m.reset()
    assert x() == "-b"
