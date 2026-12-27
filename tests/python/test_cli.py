"""python -m map2 (python/map2/__main__.py) against map2.testing fake devices."""

import io
import re

import pytest

import map2
from map2 import __main__ as cli
from map2 import testing as t


@pytest.fixture
def kbd():
    return t.add_device("My Keyboard", path="/dev/input/by-id/my-keyboard", vendor=0x046D, product=0xC31C)


def test_devices_lists_path_name_kind_and_ids(kbd):
    t.add_device("My Mouse", path="/dev/input/by-id/my-mouse", kind="mouse")
    lines = []
    cli.list_devices(out=lines.append)
    assert lines[0].split() == ["PATH", "NAME", "KIND", "ID"]
    row = next(line for line in lines if "my-keyboard" in line)
    assert "My Keyboard" in row and "keyboard" in row and "046d:c31c" in row
    assert any("my-mouse" in line and "mouse" in line for line in lines)


def test_devices_without_devices():
    lines = []
    cli.list_devices(out=lines.append)
    assert "no input devices" in lines[0]


@pytest.mark.parametrize(
    "spec, expected",
    [
        (None, {"kind": "keyboard"}),
        ("/dev/input/event3", "/dev/input/event3"),
        ("kind=mouse", {"kind": "mouse"}),
        ("vendor=0x046d,product=0xc31c", {"vendor": 0x046D, "product": 0xC31C}),
    ],
)
def test_parse_filter(spec, expected):
    assert cli.parse_filter(spec) == expected


def test_parse_filter_regexes():
    assert cli.parse_filter("Logi.*") == re.compile("Logi.*")
    assert cli.parse_filter("kind=keyboard,name=Logi") == {"kind": "keyboard", "name": re.compile("Logi")}


def test_monitor_prints_keys_without_grabbing(kbd):
    lines = []
    reader, _ = cli.monitor("/dev/input/by-id/my-keyboard", out=lines.append)
    t.settle()
    assert not kbd.grabbed
    kbd.write("a +leftshift b -leftshift =a")
    t.settle()
    assert lines[0].startswith("# reading /dev/input/by-id/my-keyboard (My Keyboard)")
    assert lines[1:] == ["down a", "up   a", "down left_shift", "down B", "up   B", "up   left_shift"]
    kbd.unplug()
    t.settle()
    assert lines[-1] == "# /dev/input/by-id/my-keyboard disconnected"


def test_monitor_prints_axes():
    mouse = t.add_device("My Mouse", path="/dev/input/by-id/my-mouse", kind="mouse")
    lines = []
    cli.monitor(cli.parse_filter("kind=mouse"), out=lines.append)
    mouse.write("rel:x:5")
    t.settle()
    assert lines[-1].split() == ["rel_x", "5"]


def test_main_devices_and_monitor(kbd, capsys):
    assert cli.main(["devices"]) == 0
    assert "my-keyboard" in capsys.readouterr().out
    # map2.wait() returns at once inside a testing session
    assert cli.main(["monitor", "My Keyboard"]) == 0
    assert "# reading" in capsys.readouterr().out


def test_main_version(capsys):
    with pytest.raises(SystemExit):
        cli.main(["--version"])
    assert capsys.readouterr().out.startswith("map2")


def test_main_bad_filter_kind_is_an_error(capsys):
    assert cli.main(["monitor", "kind=toaster"]) == 1
    assert "error" in capsys.readouterr().err


@pytest.mark.parametrize(
    "key, mods, expected",
    [
        ("c", frozenset({"left_ctrl"}), "^c"),
        ("!", frozenset({"left_shift"}), "\\!"),  # the character already includes shift
        ("A", frozenset({"right_shift"}), "A"),
        ("f1", frozenset({"left_shift", "left_alt"}), "!+{f1}"),
        ("f1", frozenset(), "f1"),
        ("left_ctrl", frozenset({"left_ctrl"}), "left_ctrl"),
        ("{", frozenset(), "\\{"),
    ],
)
def test_as_source(key, mods, expected):
    assert cli.as_source(key, mods) == expected


def test_monitor_prints_mapping_sources_with_modifiers(kbd):
    lines = []
    cli.monitor("/dev/input/by-id/my-keyboard", out=lines.append)
    t.settle()
    kbd.write("+leftctrl c -leftctrl +leftshift 1 f1 -leftshift")
    t.settle()
    assert lines[1:] == [
        "down left_ctrl", "down ^c", "up   ^c", "up   left_ctrl",
        "down left_shift", "down \\!", "up   \\!", "down +{f1}", "up   +{f1}", "up   left_shift",
    ]  # fmt: skip


def test_monitor_names_keys_whose_character_means_another_key(kbd):
    """"+" as a source is the main block key: keypad keys and the ISO key are printed by name."""
    lines = []
    cli.monitor("/dev/input/by-id/my-keyboard", out=lines.append)
    t.settle()
    kbd.write("a +kpplus =kpplus -kpplus +leftshift +kpslash -leftshift -kpslash 102nd")
    t.settle()
    assert lines[1:] == [
        "down a", "up   a", "down kpplus", "up   kpplus",
        "down left_shift", "down +{kpslash}", "up   left_shift", "up   kpslash",
        "down 102nd", "up   102nd",
    ]  # fmt: skip


def test_monitor_names_the_yen_key(kbd):
    map2.default(layout="jp")
    lines = []
    cli.monitor("/dev/input/by-id/my-keyboard", out=lines.append)
    t.settle()
    kbd.write("ro yen")
    t.settle()
    assert lines[1:] == ["down \\\\", "up   \\\\", "down yen", "up   yen"]


def test_monitor_output_reaches_a_pipe_line_by_line(kbd, monkeypatch):
    pipe = io.BytesIO()
    monkeypatch.setattr("sys.stdout", io.TextIOWrapper(pipe))  # block-buffered, like a pipe
    cli.monitor("/dev/input/by-id/my-keyboard")
    kbd.write("a")
    t.settle()
    assert pipe.getvalue().endswith(b"down a\nup   a\n")


def test_main_bad_regex_is_an_error(capsys):
    assert cli.main(["monitor", "["]) == 1
    assert "error" in capsys.readouterr().err
