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
from waiting import HOUR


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
    assert m_io("+left_meta q") == "left_meta t +left_meta"
    # meta released afterwards (cover1)
    assert m_io("-left_meta") == "-left_meta"
    assert m_io("i +left_meta q -left_meta space") == "i left_meta t left_meta space"


@pytest.mark.parametrize(
    "key, expected",
    [
        ("1", "left_meta +left_ctrl a -left_ctrl left_meta"),
        ("2", "left_meta +left_ctrl b -left_ctrl left_meta"),
        ("3", "left_meta +left_ctrl +c -left_ctrl left_meta +left_ctrl -c -left_ctrl left_meta"),
        ("4", "left_meta +left_ctrl +d -left_ctrl left_meta +left_alt -d -left_alt left_meta"),
    ],
    ids=["click1", "click2", "click3", "click4"],
)
def test_split_mapping_modifier_restore(m_io, key, expected):
    assert m_io(f"+left_meta {key} -left_meta") == expected


# --- release follows press / break-out (decision 1, E5) ---------------------------------------------------

def test_break_out_when_modifier_released_first(m_io):  # break1 + break2
    assert m_io("+left_meta +q -left_meta") == "+left_meta -left_meta +t -t"
    assert m_io("=q -q") == ""  # repeat and up of the physically held key are swallowed


def test_break_out_when_other_key_pressed(m_io):  # break3
    assert m_io("+left_meta +q +w") == "+left_meta -left_meta +t -t +left_meta +w"


def test_break_out_when_modifier_added(m_io):  # break4
    assert m_io("+left_meta +q left_shift -q") == "+left_meta -left_meta +t -t +left_shift +left_meta -left_shift"


def test_break_out_when_a_callback_forwards_a_modifier(io):
    m = map2.Mapper()
    m.map("^a", "b")
    m.map("*left_shift", lambda: True)
    assert io(m)("+left_ctrl +a +left_shift") == "+left_ctrl -left_ctrl +b -b +left_shift +left_ctrl"


def test_callback_names_ignore_a_remapped_modifier(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("left_shift", "{left_ctrl}")
    seen = []
    m.map("a", lambda key, state: seen.append(key))
    x("+left_shift a -left_shift")
    assert seen == ["a", "a"]


@pytest.mark.parametrize("key, name", [("a", "a"), ("+left_shift a", "A"), ("tab", "tab"), ("enter", "enter"), ("space", "space"), ("f1", "f1")])
def test_callback_key_names(io, key, name):
    x = io(map2.Mapper())
    seen = []
    x.nodes[0].map_fallback(lambda key, state: seen.append(key) if state == "down" else None)
    x(key)
    assert seen[-1] == name


def test_added_modifiers_end_with_the_next_key(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("1", "!")
    m.map_key("2", "^c")
    # "!a", not "!A"
    assert x("+1 +a -1 -a") == "+left_shift +1 -1 -left_shift +a -a"
    # ctrl+c, not ctrl+shift+c
    assert x("+1 +2 -1 -2") == "+left_shift +1 -1 -left_shift +left_ctrl +c -c -left_ctrl"
    # modifiers that the user holds as well stay, and so does the mapping
    assert x("+1 +left_shift +a -1 -a -left_shift") == "+left_shift +1 +a -1 -a -left_shift"
    # a key that becomes a modifier with more modifiers keeps them for other keys
    m.map_key("capslock", "^!left_shift")
    assert x("+capslock +a -a -capslock") == (
        "+left_ctrl +left_alt +left_shift +a -a -left_shift -left_alt -left_ctrl"
    )


def test_rollover_a_shift_a_up_releases_b(io):
    x = io(map2.Mapper())
    x.nodes[0].map("a", "b")
    out = x("+a +left_shift -a -left_shift")
    assert out.count(t.Event("+b")) == out.count(t.Event("-b")) == 1


def test_state_mappings_run_along_with_a_held_key(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("^a", "b")
    m.map("^a repeat", "r")
    m.map("^a up", "x")
    assert x("+left_ctrl +a =a -a") == "+left_ctrl -left_ctrl +b =b +r -r -b +x -x +left_ctrl"
    # the same when the mapping ends because ctrl is released first
    assert x("+a -left_ctrl -a") == "-left_ctrl +b -b +x -x"


def test_ctrl_released_before_key_no_stray_up(io):
    x = io(map2.Mapper())
    x.nodes[0].map("^a", "b")
    assert x("+left_ctrl +a -left_ctrl -a") == "+left_ctrl -left_ctrl +b -b"


def test_exact_modifier_match(io):
    """`a -> b` doesn't fire while shift is held (modifiers must match exactly)."""
    x = io(map2.Mapper())
    x.nodes[0].map("a", "b")
    assert x("+left_shift a -left_shift") == "+left_shift a -left_shift"


def test_right_modifier_matches_either_side(io):
    x = io(map2.Mapper())
    x.nodes[0].map("^a", "b")
    assert x("+right_ctrl a -right_ctrl") == "+right_ctrl -right_ctrl b +right_ctrl -right_ctrl"


def test_map_key_to_modifier_then_combo_layering(io):
    m1, m2 = map2.Mapper(), map2.Mapper()
    x = io(m1, m2)
    m1.map_key("capslock", "left_ctrl")
    m2.map("^c", "x")
    assert x("+capslock c -capslock") == "+left_ctrl -left_ctrl x +left_ctrl -left_ctrl"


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
    m.reset(timeout=HOUR)
    assert x() == "-b"


def test_axis_handler_ctx_has_the_value(io):
    x = io(map2.Mapper(name="mouse"))
    seen = []

    def h(axis, value, *, ctx):
        seen.append(ctx)
        return True

    x.nodes[0].map_relative(h)
    x("rel:x:5")
    assert seen == [{"node": "mouse", "key": "rel_x", "state": "", "value": 5}]


# --- warnings for destinations that are probably mistakes ------------------------------------------------


@pytest.mark.parametrize("dst, match", [("esc", r"\{esc\}"), ("left", r"\{left\}"), ("^c", "map_key"), ("#{left}", "map_key")])
def test_map_warns_for_literal_key_names_and_combos(dst, match):
    with pytest.warns(UserWarning, match=match):
        map2.Mapper().map("a", dst)


@pytest.mark.parametrize("dst", ["b", "hello", "{esc}", "+1", "#1", "hello world!", "{ctrl down}c{ctrl up}"])
def test_map_does_not_warn_for_normal_sequences(dst, recwarn):
    map2.Mapper().map("a", dst)
    assert not [w for w in recwarn if issubclass(w.category, UserWarning)]


def test_literal_warning_on_other_mappers_but_not_text_mapper(recwarn):
    with pytest.warns(UserWarning):
        map2.ModifierMapper("capslock").map("h", "left")
    with pytest.warns(UserWarning):
        map2.ModifierMapper("capslock").map_click("esc")
    with pytest.warns(UserWarning):
        map2.ChordMapper().map(["j", "k"], "esc")
    recwarn.clear()
    map2.TextMapper().map("lft", "left")  # typing words is what TextMapper is for
    assert not [w for w in recwarn if issubclass(w.category, UserWarning)]


def test_literal_warning_still_maps(io):
    x = io(map2.Mapper())
    with pytest.warns(UserWarning):
        x.nodes[0].map("a", "esc")
    assert x("a") == "e s c"


@pytest.mark.parametrize("dst", ["{%launch}", "{&nav}", "{&nav}h", "{%launch down}", "{&nav down}x{&nav up}"])
def test_map_does_not_warn_for_braced_virtual_names(dst, recwarn):
    map2.Mapper().map("a", dst)
    map2.ChordMapper().map(["j", "k"], dst)
    assert not [w for w in recwarn if issubclass(w.category, UserWarning)]


@pytest.mark.parametrize("dst, braced", [("%launch", r"\{%launch\}"), ("&nav", r"\{&nav\}")])
def test_map_warns_for_bare_virtual_names(dst, braced):
    with pytest.warns(UserWarning, match=braced):
        map2.Mapper().map("a", dst)


def test_callable_without_a_readable_call_attribute(io):
    class Odd:
        def __getattribute__(self, name):
            if name == "__call__":
                raise RuntimeError(name)
            return super().__getattribute__(name)

        def __call__(self):
            return "b"

    x = io(map2.Mapper())
    x.nodes[0].map("a down", Odd())  # Python finds __call__ on the type
    assert x("a") == "b"


def test_optional_arguments_of_built_in_functions_are_left_out(io):
    m = map2.Mapper()
    x = io(m)
    got = []
    m.map("a down", map2.exit)  # exit(code=None): "a" isn't an exit code
    m.map("b down", map2.reset_all)  # reset_all(timeout=None)
    m.map("c down", got.append)  # one required argument
    m.press("x")
    assert x("a b c") == "+x -x"
    assert got == ["c"]


def test_up_in_a_sequence_leaves_a_key_that_is_held(io):
    x = io(map2.Mapper())
    x.nodes[0].map("b", "{x down}")
    x.nodes[0].map("c", "{x up}")
    assert x("b c") == "+x -x"
    assert x("+x c") == "+x"  # the keyboard still holds it
    assert x("-x") == "-x"
