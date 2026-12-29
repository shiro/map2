"""Shared fixtures for the map2 pytest suite.

Every test runs inside ``map2.testing.session()`` (memory backends, virtual clock, callback errors collected
and re-raised from settle()). On teardown the session settles and fails the test if events were dropped or
a node panicked.
"""

import functools
import os
import pathlib
import signal
import tempfile

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT

# The tests, and the scripts they start, must not find the desktop they run on.
for name in ("DISPLAY", "WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "XDG_SESSION_TYPE"):
    os.environ.pop(name, None)


# A shell starts background jobs with Ctrl+C ignored, and Python leaves it like that. Several tests send it.
signal.signal(signal.SIGINT, signal.default_int_handler)


# On a busy machine more than the default 5 s can pass before everything is processed.
for name in ("settle", "advance", "run_timers"):
    setattr(t, name, functools.partial(getattr(t, name), timeout=LIMIT * 1000))


def pytest_configure(config):
    # (also registered in pyproject.toml; repeated so the suite works from any rootdir)
    config.addinivalue_line("markers", "uinput: needs /dev/uinput and root-ish permissions (CI smoke job only)")
    config.addinivalue_line("markers", "map2_session(**kwargs): arguments for the test's map2.testing.session()")


def pytest_collection_modifyitems(config, items):
    """Real-device tests only run when selected explicitly with ``-m uinput``."""
    expr = config.getoption("-m") or ""
    if "uinput" in expr and "not uinput" not in expr:
        return
    skip = pytest.mark.skip(reason="real uinput test: run with `pytest -m uinput` (as root, CI smoke job)")
    for item in items:
        if item.get_closest_marker("uinput"):
            item.add_marker(skip)


@pytest.hookimpl(wrapper=True, tryfirst=True)
def pytest_runtest_makereport(item, call):
    rep = yield
    if rep.when == "call":
        item._map2_call_failed = rep.failed or hasattr(rep, "wasxfail")
    return rep


@pytest.fixture(autouse=True)
def session(request):
    if request.node.get_closest_marker("uinput"):
        # real-device smoke tests run outside a testing session
        yield None
        return
    marker = request.node.get_closest_marker("map2_session")
    s = t.session(**{"clock": "virtual", "errors": "collect", **(marker.kwargs if marker else {})})
    s.__enter__()
    # nothing is too slow on a busy machine, unless a test sets a limit. The shutdowns of a test must end before
    # pytest-timeout does its part: the exception that this raises in one ends the process like a second Ctrl+C, without
    # a report. A minute for each is enough for the few that a test makes, even if all of them hang
    map2.default(slow_callback=HOUR, async_timeout=HOUR, shutdown_timeout=LIMIT * 1000 / 4)
    try:
        yield s
    finally:
        # a test (or docs example) may have turned the trace on or set an error handler
        map2.trace(False)
        map2.on_error(None)
        if getattr(request.node, "_map2_call_failed", False):
            # the test already failed (or xfailed): don't pile a teardown error on top
            s.__exit__(AssertionError, None, None)
        else:
            s.__exit__(None, None, None)


@pytest.fixture
def socket_dir():
    """A directory for Unix sockets, whose paths are limited to 107 bytes: `tmp_path` can be longer."""
    with tempfile.TemporaryDirectory(prefix="map2-", dir="/tmp") as path:
        yield pathlib.Path(path)


@pytest.fixture
def chain():
    """``r, *nodes, w = chain(node1, node2, ...)``: Reader -> nodes... -> Writer, all memory-backed."""

    def make(*nodes):
        r, w = map2.Reader(name="r"), map2.Writer(name="w")
        map2.link([r, *nodes, w])
        return (r, *nodes, w)

    return make


@pytest.fixture
def io(chain):
    """``io = io_factory(node)``; returns a helper with ``io(input) -> output`` semantics:
    push the input (event notation) into the Reader, settle, and return what the Writer wrote."""

    class IO:
        def __init__(self, *nodes):
            self.r, *self.nodes, self.w = chain(*nodes)

        def __call__(self, events="", *, advance=None, run_timers=False):
            if events:
                t.push(self.r, events)
            t.settle()
            if advance is not None:
                t.advance(advance)
            if run_timers:
                t.run_timers()
            return t.drain(self.w)

    return IO


def pytest_assertrepr_compare(op, left, right):
    if op == "==" and isinstance(left, t.Events):
        right_ev = t.ev(right) if isinstance(right, str) else t.Events(right)
        out = ["Events differ:", f"  got:      {left}", f"  expected: {right_ev}"]
        a, b = list(left), list(right_ev)
        for i in range(max(len(a), len(b))):
            if i >= len(a) or i >= len(b) or a[i] != b[i]:
                out.append(f"  first difference at index {i}")
                break
        return out
    return None
