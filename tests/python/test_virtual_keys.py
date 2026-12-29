"""Virtual keys (``%launch``) and virtual modifiers (``&nav``), and ``*`` mapping sources.

Virtual names only exist inside map2: they travel downstream in order with the other events, later nodes can map
them, and Writers drop them. Names are registered process-wide on first use and a name is either a modifier or a
key, so this file (like the docs) sticks to: modifiers nav, sym, firefox, kitty, editor; keys launch, layer, f_x.
"""

import os
import subprocess
import sys
import textwrap

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT


@pytest.fixture(autouse=True)
def names():
    """The kinds of the names that some tests use in a wrong way, whichever test runs first."""
    map2.Mapper().map("{&nav}h", "{%launch}")


@pytest.fixture
def layer(io):
    """Reader -> base (capslock holds &nav) -> nav (the layer) -> Writer."""
    base, nav = map2.Mapper(name="base"), map2.Mapper(name="nav")
    base.map("capslock", "{&nav}")
    nav.map("{&nav}h", "{left}")
    nav.map("{&nav}l", "{right}")
    nav.map_key("{&nav}+j", "+down")
    nav.map("{&nav}t", "hi")
    x = io(base, nav)
    x.base, x.nav = base, nav
    return x


# ---------------------------------------------------------------------------------------------------------------
# parsing


@pytest.mark.parametrize(
    "src",
    [
        "{&nav}h",
        "&nav",
        "{&nav}",
        "&nav down",
        "{&nav up}",
        "%launch",
        "{%launch}",
        "{ %launch repeat }",
        "{&nav}%launch",
        "{&nav}{&sym}h",
        "+{&nav}h",
        "{&nav}{left_ctrl}h",
        "*h",
        "*{&nav}h",
        "*^+a",
        "*%launch",
        "*{&nav}",
        "*capslock",
        "*h down",
        "**",
        "*",
        "* down",
        "^*",
        "&",
        "%",
        "{&}",
        "@",
        "{@}",
        "\\*",
    ],
)
def test_valid_sources(src):
    m = map2.Mapper()
    m.map(src, "x")
    m.map_key(src, "x")
    m.nop(src)


@pytest.mark.parametrize(
    "src, match",
    [
        ("{&Nav}h", "invalid virtual modifier name '&Nav'"),
        ("{&1x}", "invalid virtual modifier name '&1x'"),
        ("{&_x}", "invalid virtual modifier name"),
        ("{&na-v}", "invalid virtual modifier name"),
        ("{&nav!}h", "invalid virtual modifier name '&nav!'"),
        ("&Nav", "invalid virtual modifier name"),
        ("%Launch", "invalid virtual key name '%Launch'"),
        ("{%la.unch}", "invalid virtual key name"),
        ("{&" + "a" * 33 + "}", "invalid virtual modifier name"),
        ("{%nav}", "'%nav' can't be a virtual key: 'nav' is already a virtual modifier"),
        ("{&launch}h", "'&launch' can't be a virtual modifier: 'launch' is already a virtual key"),
        ("{%launch}h", "'%launch' is a virtual key, not a modifier"),
        ("{&nav down}h", "expected exactly 1 key action"),
        ("^*a", "'\\*' must come first"),
        ("{&nav}*h", "'\\*' must come first"),
        ("**a", "'\\*' must come first"),
        ("*{relative X 5}", "modifier flags can't be used"),
        ("@nav", "unknown key name '@nav'"),
        ("{@nav}h", "expected exactly 1 key action"),
    ],
)
def test_invalid_sources(src, match):
    m = map2.Mapper()
    with pytest.raises(map2.ParseError, match=match):
        m.map(src, "x")


def test_parse_errors_elsewhere():
    m = map2.Mapper()
    # '*' only starts mapping sources
    for bad in [lambda: m.map_key("a", "*b"), lambda: m.press("*a"), lambda: m.tap("*{&nav}"), lambda: m.release("**")]:
        with pytest.raises(map2.ParseError, match="can only start a mapping source"):
            bad()
    with pytest.raises(map2.ParseError, match="'\\*' must come first"):
        map2.ModifierMapper("capslock").map("^*a", "b")
    with pytest.raises(map2.ParseError):
        map2.ChordMapper().map(["*j", "k"], "x")
    with pytest.raises(map2.ParseError):
        map2.ModifierMapper("*a")
    # sequences: virtual names must be braced; '*', '&', '%' and '@' are text
    m.map("a", "*&nav%launch@x")
    with pytest.raises(map2.ParseError, match="invalid virtual modifier name '&Bad'"):
        m.map("a", "x{&Bad}")
    with pytest.raises(map2.ParseError, match="already a virtual modifier"):
        m.send("{%nav}")
    with pytest.raises(map2.ParseError, match="expected 'down', 'up' or 'repeat'"):
        m.send("{& nav}")
    # the error points at the name
    with pytest.raises(map2.ParseError) as e:
        m.map("a", "ab{&Bad}")
    assert e.value.position == 3
    assert "at most 32 characters" in (e.value.hint or "")
    with pytest.raises(map2.ParseError) as e:
        m.map("{%launch}h", "x")
    assert e.value.hint == "a virtual modifier prefix uses '&': '{&launch}h'"
    with pytest.raises(map2.ParseError) as e:
        m.map("^*a", "x")
    assert "e.g. '*^a'" in (e.value.hint or "")


def test_literal_characters(io):
    m = map2.Mapper()
    m.map("a", "&%@*")
    x = io(m)
    assert x("a") == "+left_shift 7 5 2 8 -left_shift"
    m.map("b", "{&}{%}")
    assert x("b") == "+left_shift 7 5 -left_shift"


# ---------------------------------------------------------------------------------------------------------------
# virtual modifiers across mappers


def test_layer_across_two_mappers(layer):
    assert layer("+capslock h l -capslock") == "left right"
    assert layer("h l") == "h l"
    # a held layer key repeats its output
    assert layer("+capslock +h =h -h -capslock") == "+left =left -left"
    # sequences under the layer
    assert layer("+capslock t -capslock") == "h i"


def test_exact_mappings_and_unmapped_keys(layer):
    assert layer("+capslock x -capslock") == "x"
    # a plain mapping in the layer node doesn't fire while &nav is held (exact matching, like hardware modifiers)
    layer.nav.map("x", "y")
    assert layer("x") == "y"
    assert layer("+capslock x -capslock") == "x"
    # with hardware modifiers
    assert layer("+capslock +left_shift j -left_shift -capslock") == "+left_shift +down -down -left_shift"
    # shift without a {&nav}+h or *{&nav}h mapping: passes through unchanged
    assert layer("+capslock +left_shift h -left_shift -capslock") == "+left_shift h -left_shift"


def test_nodes_that_dont_mention_a_virtual_modifier_ignore_it(io):
    base, mid, nav = map2.Mapper(), map2.Mapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    mid.map("x", "y")  # mid never mentions &nav
    mid.map("^a", "b")
    nav.map("{&nav}h", "{left}")
    x = io(base, mid, nav)
    assert x("+capslock x h -capslock") == "y left"
    assert x("+capslock +left_ctrl a -left_ctrl -capslock") == "+left_ctrl -left_ctrl b +left_ctrl -left_ctrl"
    assert mid.modifiers == frozenset()


def test_break_out_on_virtual_release(layer):
    assert layer("+capslock +h") == "+left"
    # releasing the layer releases an exact mapping's output right away, like releasing ctrl in ^a -> b
    assert layer("-capslock") == "-left"
    assert layer("=h -h") == ""
    assert layer("h") == "h"


def test_release_follows_press(layer):
    assert layer("+capslock") == ""
    # the mapping is gone, but the held capslock still releases &nav when it goes up
    layer.base.clear_mappings()
    assert layer("-capslock") == ""
    assert layer.nav.pressed_keys == frozenset()
    assert layer("+capslock -capslock h") == "capslock h"


def test_hold_and_toggle_from_sequences_and_callbacks(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("f13", "{&nav down}")
    base.map("f14", "{&nav up}")

    def on_ralt(key, state):
        if state == "repeat":
            return None
        return "{&sym down}" if state == "down" else "{&sym up}"

    base.map("right_alt", on_ralt)
    nav.map("{&nav}h", "{left}")
    nav.map("{&sym}h", "{home}")
    x = io(base, nav)
    assert x("f13 h h f14 h") == "left left h"
    assert x("+right_alt =right_alt h -right_alt h") == "home h"


# ---------------------------------------------------------------------------------------------------------------
# virtual keys


def test_virtual_keys_are_keys(io):
    base, mid, out = map2.Mapper(), map2.Mapper(), map2.Mapper()
    base.map("f13", "{%launch}")
    base.map_key("*f14", "%launch")  # held while f14 is held, keeps held modifiers
    seen = []

    def on_launch(key, state):
        seen.append((key, state))

    mid.map("%launch", on_launch)
    mid.map("^%launch", "{%layer}")
    mid.map("{&nav}%launch", "n")
    out.map("%layer", "L")
    x = io(base, mid, out)
    assert x("f13") == ""
    assert seen == [("%launch", "down"), ("%launch", "up")]
    seen.clear()
    assert x("+f14 =f14 -f14") == ""
    assert seen == [("%launch", "down"), ("%launch", "repeat"), ("%launch", "up")]
    # with modifiers, real and virtual
    assert x("+left_ctrl f14 -left_ctrl") == "+left_ctrl -left_ctrl +left_shift l -left_shift +left_ctrl -left_ctrl"
    mid.send("{&nav down}{%launch}{&nav up}")
    assert x() == "n"


def test_unmapped_virtual_keys_pass_through_and_are_dropped_by_writers(io):
    base = map2.Mapper()
    base.map("a", "{%launch down}")
    base.map("b", "{%launch up}")
    x = io(base)
    assert x("+a") == ""
    assert base.output_keys == {"%launch"}
    assert x.w.pressed_keys == frozenset()
    assert x("-a b") == ""
    assert base.output_keys == frozenset()


def test_fallbacks(io):
    """Virtual keys go to fallback handlers like any key; virtual modifiers never do (they keep flowing)."""
    base, mid, nav = map2.Mapper(), map2.Mapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    base.map("f13", "{%launch}")
    seen = []

    def fallback(key, state):
        seen.append((key, state))
        return True

    mid.map_fallback(fallback)
    nav.map("{&nav}h", "{left}")
    x = io(base, mid, nav)
    assert x("+capslock h -capslock f13") == "left"
    assert seen == [("h", "down"), ("h", "up"), ("%launch", "down"), ("%launch", "up")]


def test_callbacks_get_virtual_names(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    calls = []

    def on_nav(key, state):
        calls.append((key, state))
        return True

    nav.map("&nav", on_nav)
    nav.map("{&nav}h", "{left}")
    x = io(base, nav)
    assert x("+capslock h -capslock") == "left"
    assert calls == [("&nav", "down"), ("&nav", "up")]


# ---------------------------------------------------------------------------------------------------------------
# '*' mapping sources


def test_wildcard_single_key_keeps_extra_modifiers(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("*capslock", "{&nav}")
    nav.map("*{&nav}h", "{left}")
    x = io(base, nav)
    assert x("+capslock h -capslock") == "left"
    # shift + nav + h = shift + left (selects text)
    assert x("+left_shift +capslock h -capslock -left_shift") == "+left_shift +left -left -left_shift"
    assert x("+left_ctrl +left_shift +capslock h -capslock -left_shift -left_ctrl") == (
        "+left_ctrl +left_shift +left -left -left_shift -left_ctrl"
    )


def test_wildcard_sequences_lift_extra_modifiers(io):
    m = map2.Mapper()
    m.map("*f1", "hi")
    x = io(m)
    assert x("f1") == "h i"
    assert x("+left_shift f1 -left_shift") == "+left_shift -left_shift h i +left_shift -left_shift"


def test_wildcard_callbacks_see_held_modifiers(io):
    m = map2.Mapper()
    seen = []

    def cb(key, state):
        seen.append((key, state, sorted(m.modifiers)))

    m.map("*f1", cb)
    x = io(m)
    assert x("+left_alt f1 -left_alt") == "+left_alt -left_alt"
    assert seen == [("f1", "down", ["left_alt"]), ("f1", "up", ["left_alt"])]


def test_exact_wins_over_wildcard(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("*capslock", "{&nav}")
    nav.map("*{&nav}h", "{left}")
    nav.map("{&nav}+h", "{home}")
    nav.map("*{&nav}^h", "{end}")
    x = io(base, nav)
    assert x("+capslock h -capslock") == "left"
    assert x("+left_shift +capslock h -capslock -left_shift") == "+left_shift -left_shift home +left_shift -left_shift"
    # the most specific '*' mapping wins; it consumes the ctrl it requires, the extra alt stays
    assert x("+left_ctrl +capslock h -capslock -left_ctrl") == "+left_ctrl -left_ctrl end +left_ctrl -left_ctrl"
    assert x("+left_alt +left_ctrl +capslock h -capslock -left_ctrl -left_alt") == (
        "+left_alt +left_ctrl -left_ctrl end +left_ctrl -left_ctrl -left_alt"
    )


def test_wildcards_of_other_keys_dont_interfere(io):
    x = io(map2.Mapper())
    m = x.nodes[0]
    m.map("*a", "x")
    m.map("*^b", "y")  # needs more modifiers, but is about another key
    assert x("+left_ctrl a -left_ctrl") == "+left_ctrl x -left_ctrl"
    assert x("+left_ctrl b -left_ctrl") == "+left_ctrl -left_ctrl y +left_ctrl -left_ctrl"


def test_wildcard_layer_key(io):
    """`*capslock` holds the layer even when shift is already down."""
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("*capslock", "{&nav}")
    nav.map("*{&nav}h", "{left}")
    x = io(base, nav)
    assert x("+left_shift +capslock h -capslock -left_shift") == "+left_shift +left -left -left_shift"


def test_wildcard_keeps_holding_when_extra_modifiers_change(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    nav.map("*{&nav}h", "{left}")
    nav.map("{&nav}l", "{right}")
    x = io(base, nav)
    assert x("+capslock +h") == "+left"
    # shift pressed and released while held: not required by the pattern, passed through, left stays held
    assert x("+left_shift =h -left_shift") == "+left_shift =left -left_shift"
    assert x("=h -h -capslock") == "=left -left"
    # exact mappings break out when their modifiers change
    assert x("+capslock +l -capslock") == "+right -right"
    assert x("=l -l") == ""


def test_wildcard_breaks_out_when_required_virtual_modifier_is_released(io):
    base, nav = map2.Mapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    nav.map("*{&nav}h", "{left}")
    x = io(base, nav)
    assert x("+capslock +h") == "+left"
    assert x("-capslock") == "-left"
    # the rest of that h press is ignored
    assert x("=h -h") == ""
    assert x("h") == "h"


def test_wildcard_breaks_out_when_required_real_modifier_is_released(io):
    """The required ctrl is lifted from the output while ``left`` is held; releasing it releases ``left``."""
    m = map2.Mapper()
    m.map("*^h", "{left}")
    x = io(m)
    assert x("+left_ctrl +h") == "+left_ctrl -left_ctrl +left"
    assert x("-left_ctrl") == "-left"
    assert x("=h -h") == ""
    assert x("h") == "h"
    # releasing one of two ctrl keys keeps the requirement satisfied
    assert x("+left_ctrl +right_ctrl +h") == "+left_ctrl +right_ctrl -left_ctrl -right_ctrl +left"
    assert x("-left_ctrl =h") == "=left"
    assert x("-right_ctrl") == "-left"
    assert x("-h") == ""


def test_wildcard_extra_modifiers_pass_through_with_required_held(io):
    m = map2.Mapper()
    m.map("*^h", "{left}")
    x = io(m)
    assert x("+left_ctrl +h") == "+left_ctrl -left_ctrl +left"
    assert x("+left_shift") == "+left_shift"
    assert x("-left_shift") == "-left_shift"
    assert x("=h") == "=left"
    # the lifted ctrl comes back with the release of h
    assert x("-h") == "-left +left_ctrl"
    assert x("-left_ctrl") == "-left_ctrl"


def test_wildcard_side_specific_required_modifier(io):
    """``*{left_ctrl}h`` breaks out when the left ctrl goes, ``*^h`` only when no ctrl is left."""
    left, either = map2.Mapper(), map2.Mapper()
    left.map("*{left_ctrl}h", "{left}")
    either.map("*^h", "{right}")
    xl, xe = io(left), io(either)
    assert xl("+left_ctrl +right_ctrl +h") == "+left_ctrl +right_ctrl -left_ctrl +left"
    # the other ctrl isn't required: passes through
    assert xl("-right_ctrl =h") == "-right_ctrl =left"
    assert xl("-left_ctrl") == "-left"
    assert xl("=h -h") == ""
    assert xe("+right_ctrl +h") == "+right_ctrl -right_ctrl +right"
    assert xe("+left_ctrl") == "+left_ctrl"
    assert xe("-right_ctrl =h") == "=right"
    assert xe("-left_ctrl") == "-left_ctrl -right"
    assert xe("=h -h") == ""


def test_wildcard_break_out_in_modifier_mapper_layer(io):
    mm = map2.ModifierMapper("tab")
    mm.map("*^h", "{left}")
    x = io(mm)
    assert x("+tab +left_ctrl +h") == "+left_ctrl -left_ctrl +left"
    # an extra modifier changing doesn't break out
    assert x("+left_shift -left_shift =h") == "+left_shift -left_shift =left"
    assert x("-left_ctrl") == "-left"
    assert x("=h -h") == ""
    assert x("-tab") == ""


def test_wildcard_in_modifier_mapper_and_map_key(io):
    mm = map2.ModifierMapper("tab")
    mm.map("*h", "{left}")
    mm.map_key("*j", "down")
    x = io(mm)
    assert x("+tab +left_shift h j -left_shift -tab") == "+left_shift +left -left +down -down -left_shift"
    assert x("+tab h -tab") == "left"


def test_trigger_string_and_state(layer):
    layer.nav.map("*{&nav}k", "{up}")
    assert layer("+capslock +h +k") == "+left -left +up"
    t.advance(100)
    active = {a["key"]: a for a in layer.nav.state().active}
    assert active["k"]["trigger"] == "*{&nav}k"
    assert active["k"]["held_for"] == 100
    assert active["k"]["kind"] == "hold" and active["k"]["outputs"] == {"up"}
    assert active["&nav"]["kind"] == "passthrough" and active["&nav"]["trigger"] is None
    assert layer("-k -h -capslock") == "-up"


# ---------------------------------------------------------------------------------------------------------------
# other node types


def test_modifier_mapper(io):
    """Virtual modifiers pass through and don't cancel the tap; the trigger can be a virtual key."""
    base, mm = map2.Mapper(), map2.ModifierMapper("tab")
    base.map("capslock", "{&nav}")
    mm.map("h", "{left}")
    mm.map("{&nav}h", "{home}")
    x = io(base, mm)
    # tap of tab with &nav pressed in between: still a tap
    assert x("+tab +capslock -capslock -tab", run_timers=True) == "tab"
    assert x("+tab +capslock h -capslock -tab") == "home"
    assert x("+tab h -tab") == "left"

    trig, mm2 = map2.Mapper(), map2.ModifierMapper("%layer")
    trig.map_key("f13", "%layer")
    mm2.map("h", "{left}")
    mm2.map_click("{f20}")
    y = io(trig, mm2)
    assert y("+f13 h -f13 h") == "left h"
    assert y("f13") == "f20"


def test_chord_mapper(io):
    base, chord, nav = map2.Mapper(), map2.ChordMapper(), map2.Mapper()
    base.map("f13", "{%launch}")
    base.map("f14", "{%launch down}")
    base.map("f15", "{%launch up}")
    base.map("capslock", "{&nav}")
    chord.map(["%launch", "j"], "x")
    chord.map(["j", "k"], "y")
    nav.map("{&nav}h", "{left}")
    x = io(base, chord, nav)
    # virtual keys chord like regular keys
    assert x("+f14 +j -j +f15") == "x"
    assert x("f13", advance=0.2, run_timers=True) == ""
    # virtual modifiers pass through, chords still fire while one is held
    assert x("+capslock h +j +k -j -k -capslock") == "left y"
    assert chord.modifiers == frozenset()
    x("+capslock")
    assert chord.pressed_keys == {"&nav"} and chord.output_keys == {"&nav"}
    assert chord.modifiers == {"&nav"}
    # lifted while the chord types its output (like hardware modifiers), kept otherwise
    assert x("+j +k -j -k") == "y"
    assert nav.is_held("&nav")
    x("-capslock")
    with pytest.raises(ValueError, match="modifier keys can't be part of a chord"):
        chord.map(["&nav", "j"], "z")
    with pytest.raises(map2.ParseError):
        chord.map(["{&nav}j", "k"], "z")


def test_text_mapper_ignores_virtual_names(io):
    base, text, nav = map2.Mapper(), map2.TextMapper(), map2.Mapper()
    base.map("capslock", "{&nav}")
    base.map("f13", "{%launch}")
    text.map("hey", "bye")
    nav.map("{&nav}h", "{left}")
    x = io(base, text, nav)
    hotstring = "e +y -y " + "backspace " * 3 + "b y e"
    # a virtual key between the characters doesn't reset the typed text
    assert x("h f13 e y") == "h " + hotstring
    assert x("+capslock") == ""
    assert text.pressed_keys == {"&nav"} and text.output_keys == {"&nav"}
    # "hey" typed while &nav is held still fires, and &nav stays held
    assert x("h e y") == "left " + hotstring
    assert nav.is_held("&nav")
    text.reset(timeout=HOUR)
    assert x() == ""
    assert not nav.is_held("&nav")
    assert x("h -capslock") == "h"


def test_writers_drop_virtual_names(layer):
    w = layer.w
    t.push(w, "+&nav +a =&nav %launch -a -&nav")
    t.settle()
    assert t.drain(w, frames=True) == "+a | -a |"
    assert w.pressed_keys == frozenset()
    # through the graph: no events and no extra frames
    layer("+capslock")
    assert layer.nav.is_held("&nav")
    assert t.drain(w, frames=True) == ""
    assert layer("h -capslock") == "left"
    w.send("{&nav down}a{%launch}{&nav up}")
    assert layer() == "a"


# ---------------------------------------------------------------------------------------------------------------
# state, release, testing notation


def test_state_sets(layer):
    base, nav = layer.base, layer.nav
    assert layer("+capslock +left_ctrl") == "+left_ctrl"
    assert base.output_keys == {"&nav", "left_ctrl"}
    assert base.is_held("&nav", side="output")
    assert not base.is_held("&nav")  # base's input holds capslock, not &nav
    assert nav.pressed_keys == {"&nav", "left_ctrl"}
    assert nav.modifiers == {"&nav", "left_ctrl"}
    assert nav.state().modifiers == {"&nav", "left_ctrl"}
    assert "&nav" in nav.state().pressed_keys_by_source["upstream"]
    assert nav.is_held("&nav") and nav.is_held("{&nav}")
    assert not nav.is_held("&never_used_anywhere")
    assert not nav.is_held("%launch")
    with pytest.raises(ValueError, match="invalid virtual modifier name"):
        nav.is_held("&Nav")
    with pytest.raises(ValueError, match="already a virtual modifier"):
        nav.is_held("%nav")
    assert "&nav" in repr(nav.state())
    assert layer("-left_ctrl -capslock") == "-left_ctrl"
    assert nav.pressed_keys == frozenset()
    assert not nav.is_held("&nav")
    # a held virtual key
    nav.send("{%launch down}")
    layer()
    assert nav.is_held("%launch") and nav.pressed_keys == {"%launch"}
    assert nav.modifiers == frozenset()
    nav.send("{%launch up}")
    layer()


@pytest.mark.parametrize("how", ["reset", "release_all"])
def test_reset_releases_virtual_names_downstream(layer, how):
    base, nav = layer.base, layer.nav
    base.map("f13", "{%launch down}")
    layer("+capslock f13")
    assert nav.is_held("&nav") and nav.is_held("%launch")
    getattr(base, how)()
    layer()
    assert not nav.is_held("&nav") and not nav.is_held("%launch")
    assert base.output_keys == frozenset()
    # the layer is off until capslock is pressed again
    assert layer("h -capslock") == "h"
    assert layer("+capslock h -capslock") == "left"


def test_reset_all_releases_virtual_names(layer):
    layer.base.press("{&nav}")
    layer.base.press("%launch")
    layer()
    assert layer.nav.pressed_keys == {"&nav", "%launch"}
    map2.reset_all(timeout=HOUR)
    layer()
    assert layer.nav.pressed_keys == frozenset()


def test_unplug_releases_virtual_names():
    kbd = t.add_device("Fake Keyboard", vendor=0x1234, product=0x5678)
    r, base, nav, w = map2.Reader(filter=kbd.path), map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, base, nav, w])
    base.map("capslock", "{&nav}")
    base.map_key("f13", "%launch")
    nav.map("{&nav}h", "{left}")
    t.settle()
    kbd.write("+capslock +f13 +h")
    t.settle()
    assert t.drain(w) == "+left"
    assert nav.pressed_keys == {"&nav", "%launch", "h"}
    kbd.unplug()
    t.settle()
    assert t.drain(w) == "-left"
    assert nav.pressed_keys == frozenset()


def test_send_press_and_send_after(layer):
    base, nav = layer.base, layer.nav
    # input side of the layer node
    nav.send("{&nav down}")
    nav.send("h")
    nav.send("{&nav up}")
    assert layer() == "left"
    # output side of base
    base.send_after("{&nav down}")
    assert layer("h") == "left"
    base.send_after("{&nav up}")
    assert layer("h") == "h"
    base.press("&nav")
    assert layer("l") == "right"
    base.release("{&nav}")
    assert layer("l") == "l"


def test_testing_notation():
    assert t.ev("+&nav h -&nav") == "+&nav +h -h -&nav"
    assert t.ev("%launch") == "+%launch -%launch"
    assert str(t.ev("=&nav")) == "=&nav"
    assert repr(t.ev("+%launch")[0]) == "Event('+%launch')"
    with pytest.raises(ValueError, match="invalid virtual key name '%Bad'"):
        t.ev("+%Bad")
    with pytest.raises(ValueError, match="already a virtual modifier"):
        t.ev("+%nav")
    with pytest.raises(ValueError):
        t.ev("+@nav")


# ---------------------------------------------------------------------------------------------------------------
# a realistic chain: per-application virtual modifiers


def test_active_app_chain(io):
    """A window focus callback holds `&firefox` / `&kitty`; several later mappers react to it."""
    app, keys, layer, text = map2.Mapper(name="app"), map2.Mapper(name="keys"), map2.Mapper(), map2.TextMapper()
    keys.nop("{&firefox}^q")  # no accidental quits
    keys.map("*{&firefox}f1", "{%launch}")  # held while f1 is, with whatever other modifiers are held
    keys.map("{&kitty}^q", "{ctrl down}{shift down}q{shift up}{ctrl up}")
    layer.map_key("*%launch", "^t")
    layer.map("capslock", "{&editor}")
    text.map("@@", "me@example.com")
    x = io(app, keys, layer, text)

    current = []

    def on_focus(info):
        for name in current:
            app.release(name)
        current.clear()
        name = {"firefox": "&firefox", "kitty": "&kitty"}.get(info["class"])
        if name:
            app.press(name)
            current.append(name)

    def on_blur(info):
        on_focus({"class": ""})

    window = map2.Window()
    window.on("focus", on_focus)
    window.on("blur", on_blur)

    t.focus("firefox")
    t.settle()
    assert keys.modifiers == {"&firefox"}
    assert x("+left_ctrl q -left_ctrl") == "+left_ctrl -left_ctrl"
    assert x("f1") == "+left_ctrl t -left_ctrl"
    assert x("+left_shift f1 -left_shift") == "+left_shift +left_ctrl t -left_ctrl -left_shift"
    # text isn't affected by the app modifier
    assert x("+left_shift 2 2 -left_shift")[-1] == t.ev("-left_shift")[0]

    t.focus("kitty")
    t.settle()
    assert keys.modifiers == {"&kitty"}
    assert x("+left_ctrl q -left_ctrl") == "+left_ctrl +left_shift q -left_shift -left_ctrl"
    assert x("f1") == "f1"

    t.blur()
    t.settle()
    assert keys.modifiers == frozenset()
    assert x("+left_ctrl q -left_ctrl") == "+left_ctrl q -left_ctrl"
    assert x.w.pressed_keys == frozenset()


# ---------------------------------------------------------------------------------------------------------------
# limits


def test_name_limit():
    """At most 504 virtual names per process, keys and modifiers together (fresh interpreter: names are never
    freed)."""
    script = textwrap.dedent(
        """
        import map2
        from map2 import testing as t
        with t.session():
            m = map2.Mapper()
            for i in range(252):
                m.map(f"{{&m{i}}}a", "b")
                m.map(f"%k{i}", "b")
            m.map("{&m0}%k251", "b")  # existing names keep working
            for make in (lambda: m.map("{&one_more}a", "b"), lambda: m.send("{%one_more}")):
                try:
                    make()
                except map2.ParseError as e:
                    assert "at most 504 virtual keys and modifiers" in str(e), e
                else:
                    raise AssertionError("no ParseError")
            try:
                t.ev("+%one_more")
            except ValueError as e:
                assert "at most 504" in str(e), e
            else:
                raise AssertionError("no ValueError")
        print("ok")
        """
    )
    res = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=LIMIT, env=dict(os.environ))
    assert res.returncode == 0, res.stderr
    assert res.stdout.strip() == "ok"
