"""ChordMapper. Ported from examples/tests/chords.rs (sleeps replaced by the virtual clock).

Old -> new:
  basic1, basic2                -> test_non_chord_taps_pass_through
  hold1                         -> test_single_key_held_past_timeout_emits_down
  break_chord1                  -> test_non_chord_key_flushes_stack
  simple_chord1, foo1           -> test_two_key_chord_fires_on_second_down
  multi_chord1                  -> test_retrigger_while_anchor_held
  multi_chord2                  -> test_no_chord_after_timeout
  multi_chord3                  -> test_chained_chords_share_anchor
  multi_chord4                  -> test_overlapping_three_key_resolution
  chord_to_function             -> test_chord_callback_called_once
  unrelated_1, unrelated_2      -> test_unchorded_keys_pass_through
  unrelated_3                   -> test_keys_from_different_chords_flush
"""

import pytest

import map2
from map2 import testing as t
from waiting import HOUR

TIMEOUT = 50


@pytest.fixture
def c_io(io):
    x = io(map2.ChordMapper())
    c = x.nodes[0]
    c.map(["a", "b"], "c")
    c.map(["a", "d"], "e")
    c.map(["i", "j"], "o")
    x.calls = []
    c.map(["c", "d"], lambda *args: x.calls.append(args))
    return x


def test_non_chord_taps_pass_through(c_io):
    assert c_io("a") == "a"
    assert c_io("b", advance=TIMEOUT + 5) == "b"


def test_single_key_held_past_timeout_emits_down(c_io):
    assert c_io("+a") == ""  # buffered: observable before the timeout
    assert c_io(advance=TIMEOUT - 1) == ""
    assert c_io(advance=1) == "+a"
    assert c_io("=a -a") == "=a -a"


def test_non_chord_key_flushes_stack(c_io):
    assert c_io("+a") == ""
    assert c_io("+z") == "+a +z"
    assert c_io("-a -z") == "-a -z"


def test_two_key_chord_fires_on_second_down(c_io):
    assert c_io("+a +b") == "c"
    assert c_io("-a -b", run_timers=True) == ""


def test_retrigger_while_anchor_held(c_io):
    assert c_io("+a +b -b +b -a -b", run_timers=True) == "c c"


def test_no_chord_after_timeout(c_io):
    assert c_io("+a", advance=TIMEOUT) == "+a"
    assert c_io("+b -a a") == "+b -a a"


def test_chained_chords_share_anchor(c_io):
    out = c_io("+a +b", advance=TIMEOUT + 5)
    out += c_io("-b +d", advance=TIMEOUT + 5)
    out += c_io("-d -a")
    assert out == "c e"


def test_overlapping_three_key_resolution(c_io):
    out = c_io("+a +b", advance=TIMEOUT + 5)
    out += c_io("+d -b", advance=TIMEOUT + 5)
    out += c_io("-d -a")
    assert out == "c e"


def test_next_chord_shares_a_key_of_two_still_held(c_io):
    # b is let go of, a and d are the next chord; nothing is waited for
    assert c_io("+a +b") == "c"
    assert c_io("+d") == "e"
    assert c_io("-a -b -d x") == "x"


def test_chord_callback_called_once(c_io):
    assert c_io("+c +d -c -d", run_timers=True) == ""
    assert len(c_io.calls) == 1


def test_unchorded_keys_pass_through(c_io):
    assert c_io("+z") == "+z"
    assert c_io("-z") == "-z"
    assert c_io("+z +x") == "+z +x"
    assert c_io("-z -x") == "-z -x"


def test_keys_from_different_chords_flush(c_io):
    assert c_io("+a +i") == "a i"
    assert c_io("-a -i") == ""


def test_modifiers_pass_through(c_io):
    assert c_io("+left_shift") == "+left_shift"
    assert c_io("-left_shift") == "-left_shift"


def test_modifier_change_keeps_order_with_pending_key(c_io):
    # a lowercase a: shift went down after it
    assert c_io("+a +left_shift -a -left_shift", run_timers=True) == "+a +left_shift -a -left_shift"
    # a capital A: shift was still held when it was pressed
    assert c_io("+left_shift +a -left_shift -a", run_timers=True) == "+left_shift +a -left_shift -a"


def test_modifier_change_ends_the_wait_for_a_chord(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["a", "b"], "x")
    x.nodes[0].map(["a", "b", "c"], "y")
    # a+b is complete, only a bigger chord was still possible: it fires before shift goes down
    assert x("+a +b +left_shift") == "x +left_shift"
    assert x("-a -b -left_shift", run_timers=True) == "-left_shift"
    # a alone isn't a chord: it is pressed, and b no longer joins it
    assert x("+a +left_shift +b", run_timers=True) == "+a +left_shift +b"
    assert x("-a -b -left_shift", run_timers=True) == "-a -b -left_shift"
    # a modifier held from the start doesn't matter
    assert x("+left_ctrl +a +b -a -b", run_timers=True) == "+left_ctrl -left_ctrl x +left_ctrl"


def test_three_key_chord(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["a", "b", "c"], "x")
    assert x("+a +b +c -a -b -c", run_timers=True) == "x"


def test_chord_callback_receives_args(io):
    x = io(map2.ChordMapper())
    calls = []
    x.nodes[0].map(["a", "b"], lambda *args: calls.append(args))
    x("+a +b -a -b", run_timers=True)
    assert calls == [("a+b", "down")]


def test_quick_tap_keeps_held_modifier(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["j", "k"], "{esc}")
    assert x("+leftctrl +k -k -leftctrl", run_timers=True) == "+leftctrl +k -k -leftctrl"
    assert x("+leftshift +j -j -leftshift", run_timers=True) == "+leftshift +j -j -leftshift"


def test_flush_as_taps_keeps_held_modifier(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["j", "k"], "{esc}")
    x.nodes[0].map(["l", "m"], "{esc}")
    # j and l can't form a chord: both are typed as taps while ctrl is held
    assert x("+leftctrl +j +l", run_timers=True) == "+leftctrl +j -j +l -l"
    assert x("-j -l -leftctrl") == "-leftctrl"


def test_quick_tap_of_chord_with_superset_fires(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["j", "k"], "x")
    x.nodes[0].map(["j", "k", "l"], "y")
    assert x("+j +k -j -k", run_timers=True) == "x"
    assert x("+j +k", advance=100) == "x"
    assert x("-j -k", run_timers=True) == ""
    assert x("+j +k +l -j -k -l", run_timers=True) == "y"


def test_quick_tap_of_superset_chord_does_not_double_fire(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["j", "k"], "x")
    x.nodes[0].map(["j", "k", "l"], "y")
    assert x("+j +k -k", run_timers=True) == "x"
    assert x("-j", run_timers=True) == ""
    assert x("j", run_timers=True) == "j"


def test_reset_does_not_leave_modifier_consumed(io):
    x = io(map2.ChordMapper())
    c = x.nodes[0]
    c.map(["j", "k"], "x")
    x("+leftshift")
    c.reset(timeout=HOUR)
    x("-leftshift")
    assert c.state().consumed == frozenset()


def test_release_all_keeps_pending_chord_key(io):
    x = io(map2.ChordMapper())
    c = x.nodes[0]
    c.map(["j", "k"], "x")
    x("+j")
    assert c.state().pending == ("j",)
    c.release_all(timeout=HOUR)
    assert c.state().pending == ("j",)
    assert x(advance=100) == "+j"
    assert x("-j") == "-j"


def test_release_all_keeps_pending_chord_completes(io):
    x = io(map2.ChordMapper())
    c = x.nodes[0]
    c.map(["j", "k"], "x")
    x("+j")
    c.release_all(timeout=HOUR)
    assert x("+k -j -k", run_timers=True) == "x"


def test_reset_drops_pending_chord_key(io):
    x = io(map2.ChordMapper())
    c = x.nodes[0]
    c.map(["j", "k"], "x")
    x("+j")
    c.reset(timeout=HOUR)
    assert c.state().pending == ()
    assert x(advance=100) == ""
    assert x("-j") == ""


@pytest.mark.parametrize("timeout", [20, 200])
def test_custom_timeout(io, timeout):
    x = io(map2.ChordMapper(timeout=timeout))
    x.nodes[0].map(["a", "b"], "c")
    # within the window: chord
    assert x("+a", advance=timeout - 1) == ""
    assert x("+b") == "c"
    assert x("-a -b", run_timers=True) == ""
    # past the window: the first key is typed on its own
    assert x("+a", advance=timeout) == "+a"
    assert x("+b -a -b") == "+b -a -b"


@pytest.mark.parametrize("bad, exc", [(0, ValueError), (1001, ValueError), (-5, ValueError), ("50", TypeError)])
def test_invalid_timeout(bad, exc):
    with pytest.raises(exc):
        map2.ChordMapper(timeout=bad)


def test_pending_keys_keep_their_order_when_the_later_one_is_released_first(io):
    x = io(map2.ChordMapper())
    x.nodes[0].map(["j", "k", "l"], "x")
    assert x("+j +l -l") == "+j l"
    assert x("-j", run_timers=True) == "-j"
