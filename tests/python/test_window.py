"""map2.Window through map2.testing's fake window backend (t.focus / t.blur)."""

import pytest

import map2
from map2 import testing as t


def test_focus_and_blur_get_window_dict():
    w = map2.Window()
    seen = []
    w.on("focus", lambda win: seen.append(("focus", win)))
    w.on("blur", lambda win: seen.append(("blur", win)))
    t.focus("firefox", "Mozilla Firefox", "Navigator")
    t.settle()
    t.blur()
    t.settle()
    win = {"class": "firefox", "title": "Mozilla Firefox", "instance": "Navigator"}
    assert seen == [("focus", win), ("blur", win)]


def test_late_focus_subscription_gets_current_window():
    w = map2.Window()
    t.focus("kitty")
    t.settle()
    seen = []
    w.on("focus", lambda win: seen.append(win["class"]))
    t.settle()
    assert seen == ["kitty"]


def test_off_unsubscribes():
    w = map2.Window()
    seen = []
    sub = w.on("focus", lambda win: seen.append(win["class"]))
    t.focus("a")
    t.settle()
    w.off(sub)
    t.focus("b")
    t.settle()
    assert seen == ["a"]


def test_window_callback_error_is_reported():
    w = map2.Window()

    def boom(win):
        raise RuntimeError("boom")

    w.on("focus", boom)
    t.focus("x")
    with pytest.raises(RuntimeError, match="boom"):
        t.settle()


def test_on_and_off_after_close_raise_node_closed():
    w = map2.Window()
    sub = w.on("focus", print)
    w.close()
    w.close()  # idempotent
    with pytest.raises(map2.NodeClosed):
        w.on("focus", print)
    with pytest.raises(map2.NodeClosed):
        w.off(sub)


def test_window_is_closed_by_shutdown():
    w = map2.Window()
    seen = []
    w.on("focus", lambda win: seen.append(win["class"]))
    t.settle()
    map2.shutdown()
    t.focus("a")
    t.settle()
    assert seen == []
    with pytest.raises(map2.NodeClosed):
        w.on("focus", print)
