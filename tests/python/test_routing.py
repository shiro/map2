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
