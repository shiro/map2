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


@pytest.fixture
def layer(io):
    """Reader -> base (capslock holds &nav) -> nav -> Writer."""
    base, nav = map2.Mapper(name="base"), map2.Mapper(name="nav")
    base.map("capslock", "{&nav}")
    x = io(base, nav)
    x.base, x.nav = base, nav
    return x


# ---------------------------------------------------------------------------------------------------------------
# parsing


@pytest.mark.parametrize(
    "src",
    [
        "&nav",
        "{&nav}",
        "&nav down",
        "{&nav up}",
        "%launch",
        "{%launch}",
        "{ %launch repeat }",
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
        ("{&1x}", "invalid virtual modifier name '&1x'"),
        ("{&_x}", "invalid virtual modifier name"),
        ("{&na-v}", "invalid virtual modifier name"),
        ("&Nav", "invalid virtual modifier name"),
        ("%Launch", "invalid virtual key name '%Launch'"),
        ("{%la.unch}", "invalid virtual key name"),
        ("{&" + "a" * 33 + "}", "invalid virtual modifier name"),
        ("{%nav}", "'%nav' can't be a virtual key: 'nav' is already a virtual modifier"),
        ("@nav", "unknown key name '@nav'"),
    ],
)
def test_invalid_sources(src, match):
    m = map2.Mapper()
    with pytest.raises(map2.ParseError, match=match):
        m.map(src, "x")


def test_parse_errors_elsewhere():
    m = map2.Mapper()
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


def test_literal_characters(io):
    m = map2.Mapper()
    m.map("a", "&%@*")
    x = io(m)
    assert x("a") == "+left_shift 7 5 2 8 -left_shift"
    m.map("b", "{&}{%}")
    assert x("b") == "+left_shift 7 5 -left_shift"


# ---------------------------------------------------------------------------------------------------------------
# virtual keys


def test_virtual_keys_are_keys(io):
    base, mid, out = map2.Mapper(), map2.Mapper(), map2.Mapper()
    base.map("f13", "{%launch}")
    base.map_key("f14", "%launch")  # held while f14 is held
    seen = []

    def on_launch(key, state):
        seen.append((key, state))

    mid.map("%launch", on_launch)
    mid.map("^%launch", "{%layer}")
    out.map("%layer", "L")
    x = io(base, mid, out)
    assert x("f13") == ""
    assert seen == [("%launch", "down"), ("%launch", "up")]
    seen.clear()
    assert x("+f14 =f14 -f14") == ""
    assert seen == [("%launch", "down"), ("%launch", "repeat"), ("%launch", "up")]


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


# ---------------------------------------------------------------------------------------------------------------
# other node types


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
    layer("-capslock")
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



def test_reset_all_releases_virtual_names(layer):
    layer.base.press("{&nav}")
    layer.base.press("%launch")
    layer()
    assert layer.nav.pressed_keys == {"&nav", "%launch"}
    map2.reset_all()
    layer()
    assert layer.nav.pressed_keys == frozenset()


def test_unplug_releases_virtual_names():
    kbd = t.add_device("Fake Keyboard", vendor=0x1234, product=0x5678)
    r, base, nav, w = map2.Reader(filter=kbd.path), map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, base, nav, w])
    base.map("capslock", "{&nav}")
    base.map_key("f13", "%launch")
    t.settle()
    kbd.write("+capslock +f13 +h")
    t.settle()
    assert t.drain(w) == "+h"
    assert nav.pressed_keys == {"&nav", "%launch", "h"}
    kbd.unplug()
    t.settle()
    assert t.drain(w) == "-h"
    assert nav.pressed_keys == frozenset()


def test_send_press_and_send_after(layer):
    base, nav = layer.base, layer.nav
    # input side of the layer node
    nav.send("{&nav down}")
    nav.send("h")
    nav.send("{&nav up}")
    assert layer() == "h"
    # output side of base
    base.send_after("{&nav down}")
    assert layer("h") == "h"
    assert nav.is_held("&nav")
    base.send_after("{&nav up}")
    assert layer("h") == "h"
    assert not nav.is_held("&nav")
    base.press("&nav")
    layer()
    assert nav.is_held("&nav")
    base.release("{&nav}")
    layer()
    assert not nav.is_held("&nav")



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
                m.map(f"&m{i}", "b")
                m.map(f"%k{i}", "b")
            m.map("&m0", "b")  # existing names keep working
            for make in (lambda: m.map("&one_more", "b"), lambda: m.send("{%one_more}")):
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
    res = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=60, env=dict(os.environ))
    assert res.returncode == 0, res.stderr
    assert res.stdout.strip() == "ok"
