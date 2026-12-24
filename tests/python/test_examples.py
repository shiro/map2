"""Smoke tests: every script in examples/ runs inside a testing session (fake devices at the paths the
examples use, fake window backend, map2.wait() returns at once) and one representative behaviour is checked.

Old -> new: examples/tests/hello_world.rs::simple -> test_hello_world; wasd_mouse_control.rs -> test_wasd_mouse_control.
"""

import pathlib
import runpy

import pytest

import map2
from map2 import testing as t

EXAMPLES = pathlib.Path(__file__).resolve().parents[2] / "examples"
ALL = sorted(p.name for p in EXAMPLES.glob("*.py"))


@pytest.fixture
def run(capsys):
    def run(name, *, keyboard="/dev/input/by-id/example"):
        kbd = t.add_device("Example Keyboard", path=keyboard)
        g = runpy.run_path(str(EXAMPLES / name), run_name="__main__")
        t.settle()
        return kbd, g

    return run


def test_every_example_is_covered():
    covered = {
        "a_to_b.py", "chords.py", "custom_modifier.py", "multiple_custom_modifiers.py", "shift_tab.py",
        "text_mapping.py", "hello_world.py", "keyboard_to_controller.py", "wasd_mouse_control.py",
        "active_window.py", "window_focus_blur.py",
    }  # fmt: skip
    assert set(ALL) == covered


def test_a_to_b(run):
    kbd, g = run("a_to_b.py")
    kbd.write("a +left_meta q -left_meta c")
    t.settle()
    assert t.drain(g["writer"]) == "b +left_meta -left_meta t +left_meta -left_meta c"


def test_chords(run):
    kbd, g = run("chords.py")
    kbd.write("+a +b -a -b")
    t.run_timers()
    assert t.drain(g["writer"]) == "c"
    kbd.write("+c +d -c -d")
    t.run_timers()
    assert g["increment"].__globals__["counter"] == 1  # run_path returns a copy of the globals


def test_custom_modifier(run):
    kbd, g = run("custom_modifier.py")
    kbd.write("+capslock a -capslock")
    t.run_timers()
    assert t.drain(g["writer"]) == "b"


def test_multiple_custom_modifiers(run):
    kbd, g = run("multiple_custom_modifiers.py")
    kbd.write("+a z -a")
    t.run_timers()
    assert t.drain(g["writer"]) == "1"


def test_shift_tab(run):
    kbd, g = run("shift_tab.py")
    kbd.write("+tab x -tab")
    t.run_timers()
    out = t.drain(g["writer"])
    downs = [e.name for e in out if e.value == 1]
    assert downs[-1] == "KEY_X"
    assert {"KEY_LEFTALT", "KEY_LEFTMETA", "KEY_LEFTSHIFT"} <= set(downs)


@pytest.mark.parametrize("key, expected", [("f1", "KEY_F1"), ("space", "KEY_SPACE"), ("leftbrace", "KEY_LEFTBRACE")])
def test_shift_tab_named_and_special_keys(run, key, expected):
    # named keys ("f1") and characters special in sequences ("[" comes in as "[", "{" with shift)
    kbd, g = run("shift_tab.py")
    kbd.write(f"+tab {key} -tab")
    t.run_timers()
    downs = [e.name for e in t.drain(g["writer"]) if e.value == 1]
    assert downs[-1] == expected


def test_text_mapping(run):
    kbd, g = run("text_mapping.py")
    kbd.write("h e l l o")
    t.run_timers()
    out = t.drain(g["writer"])
    assert [e.name for e in out if e.value == 1][-3:] == ["KEY_B", "KEY_Y", "KEY_E"]


def test_hello_world(run):
    kbd, g = run("hello_world.py")
    assert t.drain(g["writer"]) == "+left_shift h -left_shift e l l o space w o r l d +left_shift 1 -left_shift"


def test_keyboard_to_controller(run):
    kbd, g = run("keyboard_to_controller.py", keyboard="/dev/input/by-id/example-keyboard")
    kbd.write("+w")
    t.settle()
    assert t.drain(g["controller"]) == "abs:y:48"
    kbd.write("-w space")
    t.settle()
    assert t._exit_requests() == [0]


def test_wasd_mouse_control(run):
    kbd, g = run("wasd_mouse_control.py", keyboard="/dev/input/by-id/example-keyboard")
    kbd.write("+w")
    t.settle()
    kbd.write("-w")
    t.settle()
    # the interval thread is user code (not tracked by settle): only the immediate move is deterministic
    out = t.drain(g["writer_mouse"])
    assert out[0] == t.Event("rel:y:-15")


@pytest.mark.parametrize("name", ["active_window.py", "window_focus_blur.py"])
def test_window_examples(run, capsys, name):
    run(name)
    t.focus("kitty", "~/project", "kitty")
    t.settle()
    t.blur()
    t.settle()
    out = capsys.readouterr().out
    assert "kitty" in out
    assert "~/project" in out
