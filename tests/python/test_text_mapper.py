"""TextMapper. Ported from examples/tests/text_mapping.rs.

Old -> new:
  passes_through_unrealated_sequences -> test_non_matching_text_passes_through
  hold_key                            -> test_hotstring_replaced_with_char_count_backspaces
  capital_leters                      -> test_case_sensitive_hotstring_with_shift
  map_to_function                     -> test_hotstring_callback_runs_after_backspaces
"""

import pytest

import map2
from map2 import testing as t


def bs(n):
    return " ".join(["backspace"] * n)


@pytest.fixture
def txt(io):
    x = io(map2.TextMapper())
    m = x.nodes[0]
    m.map("hello", "bye")
    m.map("LaSeRs", "lAsErS")
    x.calls = []
    m.map("Something", lambda *args: x.calls.append(args))
    return x


def test_non_matching_text_passes_through(txt):
    assert txt("h e l l p") == "h e l l p"


def test_hotstring_replaced_with_char_count_backspaces(txt):
    # recorded on key down: the last key is released right away, then erased and replaced; its physical
    # release emits nothing
    assert txt("h e l l +o") == f"h e l l +o -o {bs(5)} b y e"
    assert txt("-o") == ""


def test_replacement_containing_the_trigger_key_is_typed_and_released(io):
    x = io(map2.TextMapper())
    x.nodes[0].map("btw", "by the way")
    out = x("b t +w")
    assert out == f"b t +w -w {bs(3)} b y space t h e space w a y"
    assert x.w.pressed_keys == frozenset()  # nothing left held on the output while w is still down
    assert x("=w =w -w") == ""  # its repeats and release are swallowed


def test_case_sensitive_hotstring_with_shift(txt):
    typed = "+left_shift l -left_shift a +left_shift s -left_shift e +left_shift r -left_shift +s"
    out = txt(typed)
    expected = t.ev(typed) + t.ev("-s") + t.ev(bs(6))
    assert out[: len(expected)] == expected
    # the replacement "lAsErS": key downs in order, shift held for the capitals
    rest = out[len(expected):]
    downs = [e.name for e in rest if e.value == 1 and e.name != "KEY_LEFTSHIFT"]
    assert downs == ["KEY_L", "KEY_A", "KEY_S", "KEY_E", "KEY_R", "KEY_S"]
    txt("-s")


def test_hotstring_callback_runs_after_backspaces(txt):
    typed = "+left_shift s -left_shift o m e t h i n +g"
    assert txt(typed) == f"{typed} -g {bs(9)}"
    assert txt.calls == []  # delayed until the backspaces are written (node timer)
    t.run_timers()
    assert txt.calls == [("Something", "down")]
    assert txt("-g") == ""


def test_delete_on_empty_window_no_panic(txt):
    assert txt("delete") == "delete"


def test_ctrl_held_never_matches(txt):
    assert txt("+left_ctrl h e l l o -left_ctrl") == "+left_ctrl h e l l o -left_ctrl"


def test_backspaces_count_chars_not_bytes(io):
    x = io(map2.TextMapper(layout="de"))
    x.nodes[0].map("bä", "x")  # 'ä' is the apostrophe key on de; 2 chars, 3 bytes
    assert x("b apostrophe") == f"b +apostrophe -apostrophe {bs(2)} x"


def test_layout_dependent_replacement(io):
    x = io(map2.TextMapper(layout="de"))
    x.nodes[0].map("über", "y")  # 'y' is the z key on de
    assert x("leftbrace b e +r") == f"leftbrace b e +r -r {bs(4)} z"


def test_untypeable_from_raises_parse_error_in_place(io):
    x = io(map2.TextMapper())
    with pytest.raises(map2.ParseError, match="layout 'us'"):
        x.nodes[0].map("é", "x")


def test_held_backspace_repeats_pop_the_buffer(io):
    x = io(map2.TextMapper())
    x.nodes[0].map("btw", "by the way")
    x("b t x +backspace =backspace =backspace -backspace")  # three characters deleted on screen
    assert x("w") == "+w -w"  # buffer is "w": no hotstring, nothing erased


def test_held_backspace_keeps_a_real_hotstring_working(io):
    x = io(map2.TextMapper())
    x.nodes[0].map("btw", "x")
    x("b t x +backspace =backspace -backspace")  # screen: "b"
    assert x("t +w") == f"t +w -w {bs(3)} x"


def test_held_letter_repeats_extend_the_buffer(io):
    x = io(map2.TextMapper())
    x.nodes[0].map("aab", "x")
    x("+a =a =a -a")  # holding 'a' types "aaa" on screen
    assert x("+b") == f"+b -b {bs(3)} x"


def test_virtual_key_repeats_are_not_text(io):
    base, text = map2.Mapper(), map2.TextMapper()
    base.map("f13", "{%launch}")
    text.map("btw", "x")
    x = io(base, text)
    # a held virtual key's repeats pass through without touching the buffer; the trigger is still released first
    assert x("b t +f13 =f13 =f13 -f13 +w") == f"b t +w -w {bs(3)} x"
    assert x("-w") == ""


def test_callback_delay_per_erased_character(io):
    x = io(map2.TextMapper(callback_delay=20))
    calls = []
    x.nodes[0].map("abc", lambda text: calls.append(text))
    assert x("a b +c") == f"a b +c -c {bs(3)}"
    x(advance=59)
    assert calls == []
    x(advance=1)
    assert calls == ["abc"]
    x("-c")


def test_callback_delay_zero_runs_right_away(io):
    x = io(map2.TextMapper(callback_delay=0))
    calls = []
    x.nodes[0].map("abc", lambda text: calls.append(text))
    x("a b c", run_timers=True)
    assert calls == ["abc"]


def test_callback_delay_validation():
    with pytest.raises(ValueError, match="callback_delay"):
        map2.TextMapper(callback_delay=-1)


def test_hotstrings_longer_than_32_characters(io):
    x = io(map2.TextMapper())
    text = "a" * 40 + "b"
    x.nodes[0].map(text, "x")
    typed = " ".join(text[:-1])
    assert x(f"{typed} +b") == f"{typed} +b -b {bs(41)} x"
    assert x("-b") == ""
