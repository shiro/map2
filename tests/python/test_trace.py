"""map2.trace(): per-node trace lines on the "map2.trace" logger, MAP2_TRACE, testing.capture_trace()."""

import logging
import os
import subprocess
import sys

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT


@pytest.fixture(autouse=True)
def trace_off():
    """Every test starts and ends with tracing off."""
    map2.trace(False)
    yield
    map2.trace(False)


def graph():
    r, m, w = map2.Reader(name="kbd"), map2.Mapper(name="nav"), map2.Writer(name="out")
    map2.link([r, m, w])
    return r, m, w


def test_off_by_default_logs_nothing(caplog):
    caplog.set_level(logging.DEBUG, logger="map2.trace")
    r, m, w = graph()
    m.map("a", "b")
    t.push(r, "+a -a")
    t.settle()
    assert t.drain(w) == "+b -b"
    assert [rec for rec in caplog.records if rec.name == "map2.trace"] == []


def test_lines_on_the_logger_with_caplog(caplog):
    r, m, w = graph()
    m.map("a", "b")
    map2.trace()
    # settle between events: the order across nodes is only best effort
    t.push(r, "+a")
    t.settle()
    t.push(r, "-a")
    t.settle()
    lines = [rec.getMessage() for rec in caplog.records if rec.name == "map2.trace"]
    assert all(rec.levelno == logging.DEBUG for rec in caplog.records if rec.name == "map2.trace")
    assert lines == [
        "[Reader 'kbd'] +a  (testing.push())",
        "[Mapper 'nav'] +a => +b  (mapping \"a\": hold b)",
        "[Writer 'out'] +b",
        "[Reader 'kbd'] -a  (testing.push())",
        "[Mapper 'nav'] -a => -b  (mapping \"a\": hold b)",
        "[Writer 'out'] -b",
    ]


def test_what_the_mapper_did():
    r, m, w = graph()
    m.map("^h", "{left}")
    m.map("x", "hi")
    m.map("c", lambda key, state: True)
    m.map("d", lambda key, state: None)
    m.nop("z")
    with t.capture_trace(nodes=["nav"]) as lines:
        t.push(r, "+left_ctrl +h -h -left_ctrl x c d z q")
        t.settle()
    assert lines == [
        "[Mapper 'nav'] +left_ctrl => +left_ctrl  (no mapping: passthrough)",
        "[Mapper 'nav'] +h => -left_ctrl +left  (mapping \"^h\": hold {left})",
        "[Mapper 'nav'] -h => -left +left_ctrl  (mapping \"^h\": hold {left})",
        "[Mapper 'nav'] -left_ctrl => -left_ctrl  (passthrough)",
        "[Mapper 'nav'] +x => +h -h +i -i  (mapping \"x\": sequence)",
        "[Mapper 'nav'] -x => nothing  (mapping \"x\")",
        "[Mapper 'nav'] +c => +c  (mapping \"c\": callback; callback returned True: passthrough)",
        "[Mapper 'nav'] -c => -c  (mapping \"c\": callback; callback returned True: passthrough)",
        "[Mapper 'nav'] +d => nothing  (mapping \"d\": callback; callback returned nothing to emit)",
        "[Mapper 'nav'] -d => nothing  (mapping \"d\": callback; callback returned nothing to emit)",
        "[Mapper 'nav'] +z => nothing  (mapping \"z\": nop)",
        "[Mapper 'nav'] -z => nothing  (mapping \"z\")",
        "[Mapper 'nav'] +q => +q  (no mapping: passthrough)",
        "[Mapper 'nav'] -q => -q  (passthrough)",
    ]


def test_break_out_and_swallowed_release():
    r, m, w = graph()
    m.map("^a", "b")
    with t.capture_trace(nodes=["nav"]) as lines:
        t.push(r, "+left_ctrl +a -left_ctrl -a")
        t.settle()
    assert lines[2] == "[Mapper 'nav'] -left_ctrl => -b  (passthrough; break-out of mapping \"^a\" (its modifiers changed))"
    assert lines[3] == (
        "[Mapper 'nav'] -a => nothing  "
        "(swallowed: held across reset()/release_all() or a break-out, ignored until released)"
    )


def test_control_messages_and_send():
    r, m, w = graph()
    with t.capture_trace(nodes=[m]) as lines:
        m.press("^c")
        m.reset(timeout=HOUR)
        m.send("k")
        m.sync(timeout=HOUR)
        t.settle()
    assert lines == [
        "[Mapper 'nav'] press(\"^c\") => +left_ctrl +c",
        "[Mapper 'nav'] reset() => -c -left_ctrl",
        "[Mapper 'nav'] +k => +k  (sent with send(); no mapping: passthrough)",
        "[Mapper 'nav'] -k => -k  (sent with send(); passthrough)",
    ]


def test_device_lines_and_disconnect():
    dev = t.add_device(name="My Keyboard", kind="keyboard")
    r = map2.Reader(name="kbd", filter={"name": "My Keyboard"})
    m, w = map2.Mapper(name="nav"), map2.Writer(name="out")
    map2.link([r, m, w])
    m.map("a", "b")
    with t.capture_trace() as lines:
        dev.write("+a")
        t.settle()
        dev.unplug()
        t.settle()
    header = f"[Reader 'kbd' <- My Keyboard ({dev.path})]"
    assert lines == [
        f"{header} +a",
        "[Mapper 'nav'] +a => +b  (mapping \"a\": hold b)",
        "[Writer 'out'] +b",
        f"{header} -a  (device closed: releasing held keys)",
        "[Mapper 'nav'] -a => -b  (mapping \"a\": hold b)",
        "[Writer 'out'] -b",
    ]


def test_node_filter_matches_device_name():
    dev = t.add_device(name="My Keyboard", kind="keyboard")
    r = map2.Reader(name="kbd", filter={"name": "My Keyboard"})
    m, w = map2.Mapper(name="nav"), map2.Writer(name="out")
    map2.link([r, m, w])
    with t.capture_trace(nodes=["My Keyboard", "out"]) as lines:
        # settle between events: a Reader and a Writer trace what they get at once as one line
        dev.write("+a")
        t.settle()
        dev.write("-a")
        t.settle()
    header = f"[Reader 'kbd' <- My Keyboard ({dev.path})]"
    assert lines == [f"{header} +a", "[Writer 'out'] +a", f"{header} -a", "[Writer 'out'] -a"]


def test_chord_mapper_notes():
    r, c, w = map2.Reader(name="kbd"), map2.ChordMapper(name="chords"), map2.Writer(name="out")
    map2.link([r, c, w])
    c.map(["a", "b"], "x")
    with t.capture_trace(nodes=["chords"]) as lines:
        t.push(r, "+a +b -a -b")
        t.settle()
    assert lines[:2] == [
        "[ChordMapper 'chords'] +a => nothing  (held back: waiting for a chord)",
        "[ChordMapper 'chords'] +b => +x -x  (chord \"a+b\" fired)",
    ]


def test_capture_trace_restores_previous_state():
    map2.trace(True, nodes=["other"])
    with t.capture_trace():
        assert t._trace_state() == (True, None)  # type: ignore[attr-defined]
    assert t._trace_state() == (True, ["other"])  # type: ignore[attr-defined]
    map2.trace(False)
    assert t._trace_state() == (False, None)  # type: ignore[attr-defined]


def test_nodes_argument_validation():
    with pytest.raises(TypeError, match="node names"):
        map2.trace(nodes=[1])
    with pytest.raises(TypeError, match="iterable"):
        map2.trace(nodes=1)
    map2.trace(nodes="nav")
    assert t._trace_state() == (True, ["nav"])  # type: ignore[attr-defined]


def _run_isolated(code, env):
    """Runs `code` in a fresh interpreter (logging unconfigured), returns its stderr."""
    proc = subprocess.run(
        [sys.executable, "-c", code],
        env={**os.environ, **env},
        capture_output=True,
        text=True,
        timeout=LIMIT,
    )
    assert proc.returncode == 0, proc.stderr
    return proc.stderr


SCRIPT = """
import map2
from map2 import testing as t
{enable}
with t.session():
    r, m, w = map2.Reader(name="kbd"), map2.Mapper(name="nav"), map2.Writer(name="out")
    map2.link([r, m, w])
    m.map("a", "b")
    t.push(r, "+a")
    t.settle()
"""


def test_trace_prints_to_stderr_without_logging_config():
    err = _run_isolated(SCRIPT.format(enable="map2.trace()"), {"MAP2_TRACE": ""})
    assert "[Mapper 'nav'] +a => +b  (mapping \"a\": hold b)\n" in err
    assert "[Writer 'out'] +b\n" in err


def test_env_var_enables_trace_at_import():
    err = _run_isolated(SCRIPT.format(enable=""), {"MAP2_TRACE": "out"})
    lines = err.splitlines()
    # (a "-b  (closed: releasing held keys)" line may follow at exit)
    assert lines[0] == "[Writer 'out'] +b"
    assert all(line.startswith("[Writer 'out']") for line in lines)
    assert _run_isolated(SCRIPT.format(enable=""), {"MAP2_TRACE": "0"}) == ""


def test_virtual_names_in_trace_lines():
    r, base, nav, w = map2.Reader(name="kbd"), map2.Mapper(name="base"), map2.Mapper(name="nav"), map2.Writer(name="out")
    map2.link([r, base, nav, w])
    base.map("capslock", "{&nav}")
    base.map("f13", "{%launch}")
    nav.map("{&nav}h", "{left}")
    with t.capture_trace(nodes=["base", "nav"]) as lines:
        t.push(r, "+capslock +h -h -capslock")
        t.settle()
        base.press("{&nav}a")
        base.release("a")
        t.settle()
    assert "[Mapper 'base'] +capslock => +&nav  (mapping \"{capslock}\": hold {&nav})" in lines
    assert "[Mapper 'nav'] +h => -&nav +left  (mapping \"{&nav}h\": hold {left})" in lines
    assert any(line.startswith("[Mapper 'base'] press(\"{&nav}a\") => +&nav +a") for line in lines), lines
