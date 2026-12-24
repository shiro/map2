"""NodeState snapshots: ``seq`` counts every message, and a snapshot read while the node is busy is always the
state after exactly ``seq`` messages (nodes don't rebuild the snapshot for messages that can't change it, e.g.
SYN_REPORT)."""

import pytest

import map2
from map2 import testing as t


def make(kind):
    if kind == "mapper":
        m = map2.Mapper()
        m.map("x", "y")
        m.map_relative(lambda axis, value: True)
    elif kind == "modifier":
        m = map2.ModifierMapper("capslock")
    elif kind == "chord":
        m = map2.ChordMapper()
        m.map(["x", "y"], "z")
    else:
        m = map2.TextMapper()
        m.map("xy", "z")
    return m


KINDS = ["mapper", "modifier", "chord", "text"]


@pytest.mark.parametrize("kind", KINDS)
def test_seq_counts_every_message(kind):
    m, w = make(kind), map2.Writer()
    map2.link([m, w])
    t.push(m, "+a | rel:x:5 | -a |")
    t.settle()
    s = m.state()
    assert s.seq == 6
    assert s.pressed_keys == frozenset()
    t.push(m, "+a |")
    t.settle()
    s = m.state()
    assert (s.seq, s.pressed_keys, s.output_keys) == (8, frozenset({"a"}), frozenset({"a"}))
    t.push(m, "rel:x:1 |")
    t.settle()
    assert m.state().seq == 10
    assert m.state().pressed_keys == frozenset({"a"})
    t.push(m, "-a")
    t.settle()


@pytest.mark.parametrize("kind", KINDS)
def test_state_read_while_busy_is_consistent(kind):
    # message k of "+a | -a | +a | -a | ...": "a" is held after k messages iff k % 4 in (1, 2)
    m, w = make(kind), map2.Writer()
    map2.link([m, w])
    n = 4 * 2000
    t.push(m, "+a | -a | " * (n // 4))
    seen = 0
    while True:
        s = m.state()
        held = "a" in s.pressed_keys
        assert held == (s.seq % 4 in (1, 2)), (s.seq, s.pressed_keys)
        seen += 1
        if s.seq == n:
            break
    t.settle()
    assert seen > 1


@pytest.mark.parametrize("kind", KINDS)
def test_virtual_key_events_rebuild_the_snapshot(kind):
    # virtual keys and modifiers aren't EV_KEY events, but they change a node's state like keys
    m, w = make(kind), map2.Writer()
    map2.link([m, w])
    t.push(m, "+&nav | +%launch |")
    t.settle()
    s = m.state()
    assert (s.seq, s.pressed_keys) == (4, frozenset({"&nav", "%launch"}))
    assert s.modifiers == frozenset({"&nav"})
    t.push(m, "-%launch | -&nav |")
    t.settle()
    assert m.state().pressed_keys == frozenset()
