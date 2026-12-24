"""press() / release() modifier bookkeeping is the same for every key node."""

import pytest

import map2
from map2 import testing as t

NODES = [map2.Mapper, map2.TextMapper, map2.ChordMapper, map2.ModifierMapper]


@pytest.fixture(params=NODES, ids=lambda c: c.__name__)
def node_io(request, io):
    return io(request.param("capslock") if request.param is map2.ModifierMapper else request.param())


def test_release_drops_the_modifiers_of_press(node_io):
    node = node_io.nodes[0]
    node.press("^a")
    node.release("a")
    assert node_io() == "+leftctrl +a -a -leftctrl"
    assert node.output_keys == frozenset()


def test_press_same_key_twice_with_different_modifiers(node_io):
    node = node_io.nodes[0]
    node.press("^a")
    node.press("+a")
    node.release("a")
    node_io()
    assert node.output_keys == frozenset()



@pytest.mark.parametrize("cls", NODES, ids=lambda c: c.__name__)
def test_release_drops_the_virtual_modifiers_of_press(io, cls):
    node = cls("capslock") if cls is map2.ModifierMapper else cls()
    nav = map2.Mapper()
    nav.map("{&nav}a", "x")
    x = io(node, nav)
    node.press("{&nav}a")
    t.settle()
    assert node.output_keys == {"&nav", "a"}
    assert x() == "+x"
    node.release("a")
    assert x() == "-x"
    assert node.output_keys == frozenset()
    assert nav.pressed_keys == frozenset()
