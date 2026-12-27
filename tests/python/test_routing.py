"""Routing: link/unlink/insert, fan-in/out, cycles, ownership."""

import gc
import weakref

import pytest

import map2
from map2 import testing as t


def names(nodes):
    return sorted(n.name for n in nodes)


def test_link_chain_types_checked():
    m, w = map2.Mapper(), map2.Writer()
    with pytest.raises(TypeError, match="index 0"):
        map2.link([w, m])
    with pytest.raises(TypeError, match="index 1"):
        map2.link([m, 5, w])


def test_link_to_wrong_type_is_typeerror():
    m = map2.Mapper()
    with pytest.raises(TypeError, match="destination"):
        m.link_to(map2.Reader())


def test_fan_out_reader_to_two_mappers():
    r, m1, m2, w = map2.Reader(), map2.Mapper(), map2.Mapper(), map2.Writer()
    map2.link([r, m1, w])
    map2.link([r, m2, w])
    m1.map("a", "b")
    m2.map("a", "c")
    t.push(r, "+a")
    t.settle()
    out = t.drain(w)
    assert sorted(str(e) for e in out) == ["+b", "+c"]


def test_unlink_returns_whether_linked():
    m, w = map2.Mapper(), map2.Writer()
    m.link_to(w)
    assert m.unlink_to(w) is True
    assert m.unlink_to(w) is False
    assert m.next == [] and w.prev == []


def test_unlink_function():
    r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    map2.unlink([r, m, w])
    assert m.next == [] and r.next == []


def test_insert_after_moves_edges_and_updates_prev():
    m1, m2, w = map2.Mapper(name="m1"), map2.Mapper(name="m2"), map2.Writer(name="w")
    m1.link_to(w)
    m1.insert_after(m2)
    assert names(m1.next) == ["m2"]
    assert names(m2.next) == ["w"]
    assert names(w.prev) == ["m2"]
    assert names(m2.prev) == ["m1"]


def test_insert_before_moves_edges_and_updates_next():
    m1, m2, m3 = map2.Mapper(name="m1"), map2.Mapper(name="m2"), map2.Mapper(name="m3")
    m1.link_to(m3)
    m3.insert_before(m2)
    assert names(m1.next) == ["m2"]
    assert names(m2.next) == ["m3"]
    assert names(m3.prev) == ["m2"]


def test_self_link_allowed():
    m = map2.Mapper(name="m")
    m.link_to(m)
    assert names(m.next) == ["m"] and names(m.prev) == ["m"]
    assert m.unlink_to(m)
    assert m.next == [] and m.prev == []


def test_cycle_allowed():
    m1, m2 = map2.Mapper(name="m1"), map2.Mapper(name="m2")
    m1.link_to(m2)
    m2.link_to(m1)
    assert names(m1.next) == ["m2"] and names(m1.prev) == ["m2"]


def test_link_function_allows_cycle():
    m1, m2, m3 = map2.Mapper(name="m1"), map2.Mapper(name="m2"), map2.Mapper(name="m3")
    map2.link([m1, m2, m3, m1])
    assert names(m1.prev) == ["m3"]


def test_insert_into_cycle():
    m1, m2, m3 = map2.Mapper(name="m1"), map2.Mapper(name="m2"), map2.Mapper(name="m3")
    map2.link([m1, m2, m1])
    m1.insert_after(m3)  # m1 -> m3 -> m2 -> m1
    assert names(m1.next) == ["m3"] and names(m3.next) == ["m2"] and names(m2.next) == ["m1"]
    m1.insert_before(m3)  # inputs of m1 (m2) now go to m3: m2 -> m3 -> m1, and m1 -> m3 stays
    assert names(m3.prev) == ["m1", "m2"] and names(m1.prev) == ["m3"]


def test_prev_after_linking_reader_no_panic():
    r, m = map2.Reader(name="r"), map2.Mapper()
    r.link_to(m)
    assert [p.name for p in m.prev] == ["r"]


def test_default_names_are_unique():
    assert map2.Mapper().name != map2.Mapper().name
    assert map2.Writer().name != map2.Writer().name


def test_nodes_are_collectable():
    m = map2.Mapper()
    m.map("a", "b")
    ref = weakref.ref(m)
    del m
    gc.collect()
    assert ref() is None


def test_link_keeps_targets_alive():
    r, w = map2.Reader(), map2.Writer()
    m = map2.Mapper()
    m.map("a", "b")
    map2.link([r, m, w])
    del m
    gc.collect()
    t.push(r, "a")
    t.settle()
    assert t.drain(w) == "b"


def wiring(kbd, *nodes):
    chain = [map2.Reader(filter=kbd.path), *nodes, map2.Writer()]
    map2.link(chain)
    t.settle()
    return chain


@pytest.mark.parametrize("node", [map2.Mapper, map2.ChordMapper, map2.TextMapper, lambda: map2.ModifierMapper("tab")])
@pytest.mark.parametrize(
    "unlink",
    [
        lambda r, a, b: r.unlink_to(a),
        lambda r, a, b: a.unlink_from(r),
        lambda r, a, b: a.unlink_from_all(),
        lambda r, a, b: a.unlink_to_all(),
        lambda r, a, b: b.unlink_from_all(),
        lambda r, a, b: a.insert_after(map2.Mapper()),
        lambda r, a, b: a.insert_before(map2.Mapper()),
    ],
)
def test_unlinking_releases_the_keys_held_over_the_link(node, unlink):
    kbd = t.add_device("Fake Keyboard")
    r, a, b, w = wiring(kbd, node(), map2.Mapper())
    kbd.write("+left_shift +x")
    t.settle()
    unlink(r, a, b)
    t.settle()
    assert t.drain(w) == "+left_shift +x -x -left_shift"
    kbd.write("=x -x -left_shift")
    t.settle()
    assert t.drain(w) == ""
    assert w.pressed_keys == b.pressed_keys == b.output_keys == frozenset()


def test_unlinking_keeps_a_key_that_another_link_holds():
    kbd = t.add_device("Fake Keyboard")
    r, a, both, w = wiring(kbd, map2.Mapper(), map2.Mapper())
    map2.link([r, both])
    kbd.write("+x")
    t.settle()
    a.unlink_to(both)
    t.settle()
    assert t.drain(w) == "+x"
    kbd.write("-x")
    t.settle()
    assert t.drain(w) == "-x"


def test_no_callbacks_for_held_keys_once_the_script_is_done_with_the_nodes():
    """Freeing the Reader, or unlinking after a shutdown, isn't a key release."""
    calls = []
    readers = [map2.Reader(), map2.Reader()]
    mappers = [map2.Mapper(), map2.Mapper()]
    for r, m in zip(readers, mappers):
        m.map("a", lambda key, state: calls.append(state))
        r.link_to(m)
        t.push(r, "+a")
    t.settle()
    del r
    readers.pop()
    gc.collect()
    t.settle()
    map2.shutdown()
    readers[0].unlink_to(mappers[0])
    t.settle()
    assert calls == ["down", "down"]


def test_unlinking_a_held_trigger_is_not_a_tap():
    kbd = t.add_device("Fake Keyboard")
    r, mod, w = wiring(kbd, map2.ModifierMapper("tab"))
    kbd.write("+tab")
    t.settle()
    r.unlink_to(mod)
    t.settle()
    t.advance(1000)
    assert t.drain(w) == ""


def test_replacing_a_mapper_in_its_callback_releases_held_modifiers():
    """The old mapper is freed before the modifier of the hotkey goes up."""
    kbd = t.add_device("Fake Keyboard")
    r, w = map2.Reader(filter=kbd.path), map2.Writer()

    def replace(key, state):
        if state == "down":
            r.unlink_to_all()
            map2.link([r, map2.Mapper(), w])

    old = map2.Mapper()
    old.map("^a", replace)
    map2.link([r, old, w])
    del old
    kbd.write("+left_ctrl +a")
    t.settle()
    assert t.drain(w) == "+left_ctrl -left_ctrl"
    kbd.write("-a -left_ctrl b")
    t.settle()
    assert t.drain(w) == "b"


def test_freed_mapper_releases_its_keys_in_the_next_nodes():
    m1, m2, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    m2.map("x", "y")
    map2.link([m1, m2, w])
    m1.press("x")
    t.settle()
    del m1
    gc.collect()
    t.settle()
    assert t.drain(w) == "+y -y"
    assert m2.pressed_keys == frozenset()


def test_unlinking_the_last_reference_to_a_node_in_a_cycle():
    """The freed node unlinks itself from the node whose links are being changed."""
    a, b, w = map2.Mapper(), map2.Mapper(), map2.Writer()
    a.link_to(b)
    b.link_to(a)
    a.link_to(w)
    b.press("x")
    t.settle()
    del b
    gc.collect()
    a.unlink_to(next(n for n in a.next if isinstance(n, map2.Mapper)))
    gc.collect()
    t.settle()
    assert w.pressed_keys == frozenset()
    assert a.prev == []
