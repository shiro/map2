"""X1: errors are raised in place, with Pythonic types and helpful messages; background errors re-raise from
settle() (see test_testing_api.py) and go to map2.on_error()."""

import errno
import logging
import time

import pytest

import map2
from map2 import testing as t
from waiting import HOUR

# --- hierarchy --------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "cls, bases",
    [
        ("Error", (Exception,)),
        ("ParseError", ("Error", ValueError)),
        ("DeviceError", ("Error", OSError)),
        ("DeviceNotFound", ("DeviceError",)),
        ("DevicePermissionError", ("DeviceError", PermissionError)),
        ("DeviceBusy", ("DeviceError",)),
        ("DeviceDisconnected", ("DeviceError",)),
        ("BackendUnavailable", ("Error", RuntimeError)),
        ("NodeClosed", ("Error", RuntimeError)),
    ],
)
def test_exception_hierarchy(cls, bases):
    c = getattr(map2, cls)
    assert c.__module__ == "map2"
    assert c.__doc__
    for b in bases:
        b = getattr(map2, b) if isinstance(b, str) else b
        assert issubclass(c, b), f"{cls} should subclass {b.__name__}"
    assert issubclass(c, map2.Error) or c is map2.Error


# --- parse errors -----------------------------------------------------------------------------------------


def test_unknown_key_in_map_suggests():
    with pytest.raises(map2.ParseError) as ei:
        map2.Mapper().map("leftmetaa", "b")
    e = ei.value
    assert isinstance(e, ValueError)
    assert (e.input, e.position) == ("leftmetaa", 0)
    assert "left_meta" in e.hint
    assert "leftmeta" not in e.hint.replace("leftmetaa", "")
    assert "leftmetaa" in str(e)


@pytest.mark.parametrize(
    "call",
    [
        lambda: map2.Mapper().map("a", "{notakey}"),
        lambda: map2.Mapper().map_key("a", "notakey"),
        lambda: map2.Mapper().send("{nope}"),
        lambda: map2.Mapper().send_after("{nope}"),
        lambda: map2.Mapper().press("notakey"),
        lambda: map2.Mapper().is_held("notakey"),
        lambda: map2.ModifierMapper("notakey"),
        lambda: map2.ChordMapper().map(["a", "notakey"], "b"),
        lambda: map2.TextMapper().map("é", "b"),
    ],
)
def test_parse_errors_raised_in_place(call):
    with pytest.raises(map2.ParseError) as ei:
        call()
    assert ei.value.input is not None


def test_lone_modifier_flag_hint():
    with pytest.raises(map2.ParseError, match="without a key") as ei:
        map2.Mapper().map("^", "b")
    assert "escape" in ei.value.hint


@pytest.mark.parametrize(
    "call",
    [lambda: map2.Writer().send("{nope}"), lambda: map2.Reader().send("{nope}")],
    ids=["writer", "reader"],
)
def test_send_parse_error_is_structured(call):
    with pytest.raises(map2.ParseError) as ei:
        call()
    assert ei.value.input == "{nope}"
    assert ei.value.position == 1


# --- type errors: wrong kwargs/types ----------------------------------------------------------------------


@pytest.mark.parametrize(
    "factory",
    [
        lambda: map2.Reader(foo=1),
        lambda: map2.Watcher(foo=1),
        lambda: map2.Writer(foo=1),
        lambda: map2.Mapper(foo=1),
        lambda: map2.TextMapper(foo=1),
        lambda: map2.ChordMapper(foo=1),
        lambda: map2.ModifierMapper("a", foo=1),
        lambda: map2.Window(foo=1),
        lambda: map2.VirtualWriter(foo=1),
    ],
    ids=["Reader", "Watcher", "Writer", "Mapper", "TextMapper", "ChordMapper", "ModifierMapper", "Window", "VirtualWriter"],
)
def test_all_constructors_reject_unknown_kwargs(factory):
    with pytest.raises(TypeError, match="foo"):
        factory()


def test_unknown_kwarg_did_you_mean():
    with pytest.raises(TypeError, match="did you mean 'capabilities'"):
        map2.Writer(capabilitis={"keys": True})


@pytest.mark.parametrize("kwargs", [{"layout": 123}, {"foo": 1}])
def test_default_rejects_bad_arguments(kwargs):
    with pytest.raises(TypeError):
        map2.default(**kwargs)


def test_default_validates_layout_up_front():
    with pytest.raises(ValueError, match="zz-notalayout"):
        map2.default(layout="zz-notalayout")


def test_unknown_layout_is_valueerror():
    with pytest.raises(ValueError, match="zz-notalayout"):
        map2.Mapper(layout="zz-notalayout")


def test_writer_rejects_unknown_capability_key():
    with pytest.raises(TypeError, match="kyes"):
        map2.Writer(capabilities={"kyes": True})


def test_writer_capability_errors():
    with pytest.raises(TypeError, match="'mim' .did you mean 'min'"):
        map2.Writer(capabilities={"abs": {"ABS_X": {"mim": 0, "max": 9}}})
    with pytest.raises(ValueError, match="NOPE"):
        map2.Writer(capabilities={"abs": {"NOPE": True}})
    with pytest.raises(ValueError, match="ABS_X.*min must not be greater than max"):
        map2.Writer(capabilities={"abs": {"ABS_X": {"min": 1, "max": 0}}})
    with pytest.raises(ValueError, match="ABS_MT_SLOT.*at most 99"):
        map2.Writer(capabilities={"abs": {"ABS_MT_SLOT": {"min": 0, "max": 100}}})
    with pytest.raises(TypeError, match="only one of"):
        map2.Writer(capabilities={"keys": True}, clone_from="/dev/input/event0")


def test_map_wrong_types():
    m = map2.Mapper()
    with pytest.raises(TypeError, match="callable or a key sequence"):
        m.map("a", 5)

    async def cb(key, state):
        yield

    with pytest.raises(TypeError, match="async generator"):
        m.map("a", cb)


def test_chord_needs_two_keys():
    with pytest.raises(ValueError, match="at least 2"):
        map2.ChordMapper().map(["a"], "b")


def test_link_type_errors_name_the_index():
    with pytest.raises(TypeError, match="index 0"):
        map2.link([map2.Writer(), map2.Mapper()])


def test_snapshot_wrong_type():
    with pytest.raises(TypeError, match="MapperSnapshot") as ei:
        map2.Mapper().snapshot(map2.ChordMapper().snapshot())
    assert "KeyMapperSnapshot" not in str(ei.value)


def test_window_argument_errors():
    w = map2.Window()
    with pytest.raises(ValueError, match="'focus' or 'blur'"):
        w.on("foo", print)
    with pytest.raises(TypeError, match="callable"):
        w.on("focus", 5)


def test_on_error_requires_callable():
    with pytest.raises(TypeError, match="callable"):
        map2.on_error(5)


# --- device errors ----------------------------------------------------------------------------------------


def test_device_not_found():
    with pytest.raises(map2.DeviceNotFound):
        map2.Device.open("/dev/input/none")


@pytest.mark.parametrize(
    "err, cls, match",
    [
        (errno.EACCES, "DevicePermissionError", "input' group"),
        (errno.ENOENT, "DeviceNotFound", "No such file"),
        (errno.EBUSY, "DeviceBusy", None),
    ],
)
def test_device_open_errors_carry_errno_path_and_hint(err, cls, match):
    d = t.add_device("Broken", open_errno=err)
    with pytest.raises(getattr(map2, cls), match=match) as ei:
        map2.Device.open(d.path)
    e = ei.value
    assert isinstance(e, OSError)
    assert e.errno == err
    assert e.path == d.path


def test_reader_raises_if_no_matching_device_could_be_opened():
    d = t.add_device("Locked", open_errno=errno.EACCES)
    with pytest.raises(map2.DevicePermissionError):
        map2.Reader(filter=d.path)


def test_reader_waits_once_for_permissions_of_all_devices():
    # udev may set the permissions a moment after a device appears; the retries must not add up per device
    devices = [t.add_device(f"Locked {i}", kind="keyboard", open_errno=errno.EACCES) for i in range(4)]
    start = time.monotonic()
    with pytest.raises(map2.DevicePermissionError) as ei:
        map2.Reader(filter={"kind": "keyboard"})
    assert time.monotonic() - start < 6  # the retries for one device take 1.55 s
    notes = getattr(ei.value, "__notes__", None)  # Python 3.10 has none: only the first error is left there
    text = str(ei.value) + "".join(notes or [])
    assert [d.path in text for d in devices] == [True] + [notes is not None] * 3


@pytest.mark.parametrize("filter, warns", [({"kind": "keyboard"}, False), ("/dev/input/none", True)])
def test_reader_created_in_a_callback_reports_no_match_only_if_nothing_matches(caplog, filter, warns):
    t.add_device("Fake Keyboard", kind="keyboard")
    r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
    created = []
    m.map("a", lambda: created.append(map2.Reader(filter=filter)))
    map2.link([r, m, w])
    with caplog.at_level("WARNING", logger="map2"):
        t.push(r, "+a")
        t.settle()
    assert len(created) == 1
    assert any("no input device matches" in rec.getMessage() for rec in caplog.records) == warns


# --- closed nodes -----------------------------------------------------------------------------------------


def test_closed_writer_raises_nodeclosed():
    w = map2.Writer(name="w1")
    w.close(timeout=HOUR)
    with pytest.raises(map2.NodeClosed, match="w1"):
        w.send("a")


def test_closed_reader_raises_nodeclosed():
    r = map2.Reader()
    r.close(timeout=HOUR)
    with pytest.raises(map2.NodeClosed):
        r.send("a")


# --- backends ---------------------------------------------------------------------------------------------


@pytest.fixture
def outside_session(monkeypatch):
    """Leave the testing session (real backends), with no display server in the environment."""
    for var in ("DISPLAY", "WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE"):
        monkeypatch.delenv(var, raising=False)
    t._session_exit()
    try:
        yield
    finally:
        t._session_enter()


def test_window_without_backend_is_backendunavailable(outside_session):
    with pytest.raises(map2.BackendUnavailable, match="Hyprland.*X11"):
        map2.Window()


def test_window_without_wayland_compositor_is_backendunavailable(outside_session, monkeypatch, tmp_path):
    # a Wayland session that is neither Hyprland nor X11 tries the wlr foreign-toplevel backend
    monkeypatch.setenv("WAYLAND_DISPLAY", str(tmp_path / "no-such-socket"))
    with pytest.raises(map2.BackendUnavailable, match="wlr-foreign-toplevel-management"):
        map2.Window()


def test_virtual_writer_without_wayland_is_backendunavailable(outside_session):
    with pytest.raises(map2.BackendUnavailable, match="Wayland"):
        map2.VirtualWriter()


# --- background errors: on_error and logging --------------------------------------------------------------


@pytest.fixture
def default_errors():
    """Session with the production error policy (no collection by map2.testing)."""
    t._session_exit()
    t._session_enter(errors="default")
    yield
    map2.on_error(None)


def test_on_error_handler_gets_exception_and_context(default_errors):
    seen = []
    map2.on_error(lambda exc, ctx: seen.append((exc, ctx)))
    r, m, w = map2.Reader(), map2.Mapper(name="m"), map2.Writer()
    map2.link([r, m, w])

    def boom(key, state):
        raise KeyError("boom")

    m.map("a", boom)
    t.push(r, "+a")
    t.settle()
    assert len(seen) == 1
    exc, ctx = seen[0]
    assert isinstance(exc, KeyError)
    assert "m" in str(ctx.get("context", "")) or ctx.get("node") == "m"
    # the failing event was dropped, the chain keeps working
    t.push(r, "-a b")
    t.settle()
    assert t.drain(w) == "b"


def test_unhandled_background_error_is_logged(default_errors, caplog):
    r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("a", lambda key, state: 1 / 0)
    with caplog.at_level(logging.ERROR, logger="map2"):
        t.push(r, "+a")
        t.settle()
    assert any("ZeroDivisionError" in (rec.exc_text or "") + rec.getMessage() for rec in caplog.records)


def test_wait_raise_errors_reraises_first_background_error(default_errors):
    r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("b", lambda key, state: [][1])
    t.push(r, "b")
    t.settle()
    t._session_exit()
    t._session_enter(errors="default")  # a new session doesn't see the errors of the one before
    r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
    map2.link([r, m, w])
    m.map("a", lambda key, state: 1 / 0)
    t.push(r, "+a")
    t.settle()
    t._session_exit()  # wait() returns immediately inside a session; use a timeout outside
    try:
        with pytest.raises(ZeroDivisionError):
            map2.wait(timeout=500, raise_errors=True, signals=())
    finally:
        t._session_enter(errors="default")


# --- mapping-time validation ------------------------------------------------------------------------------


@pytest.mark.parametrize("node", [map2.Mapper, map2.ModifierMapper], ids=["Mapper", "ModifierMapper"])
@pytest.mark.parametrize(
    "src", ["{relative X 5}", "{relative Y -3}", "{absolute X 5}"]
)
def test_motion_as_mapping_source_is_a_parse_error(node, src):
    m = node("capslock") if node is map2.ModifierMapper else node()
    for call in (lambda: m.map(src, "b"), lambda: m.map_key(src, "b"), lambda: m.nop(src)):
        with pytest.raises((map2.ParseError, ValueError)) as ei:
            call()
        assert isinstance(ei.value, map2.ParseError) and isinstance(ei.value, ValueError)
        assert ei.value.input == src
        assert "map_relative" in ei.value.hint


def test_motion_as_destination_is_still_allowed():
    map2.Mapper().map("a", "{relative X 5}")


def test_callback_with_too_many_required_parameters_is_rejected_at_map_time():
    m = map2.Mapper()
    with pytest.raises(TypeError, match="3 required positional"):
        m.map("a", lambda key, state, extra: None)
    with pytest.raises(TypeError, match="3 required positional"):
        m.map_fallback(lambda a, b, c: None)
    with pytest.raises(TypeError, match="required keyword-only.*extra"):
        m.map("a", lambda key, state, *, extra: None)


def test_callback_arities_that_map2_can_call_are_accepted():
    m = map2.Mapper()

    def kw(key, state, *, ctx):
        pass

    for cb in (
        lambda: None,
        lambda key: None,
        lambda key, state: None,
        lambda key, state, extra=1: None,
        lambda key, state, ctx: None,
        lambda *args: None,
        lambda *args, **kwargs: None,
        lambda key, state, *, other=1: None,
        kw,
        print,
        len,
        str.upper,
    ):
        m.map("a", cb)


def test_modified_motion_as_mapping_source_is_a_parse_error():
    with pytest.raises(map2.ParseError):
        map2.Mapper().map("ctrl+{relative X 5}", "b")


def test_validation_with_virtual_and_wildcard_sources():
    m = map2.Mapper()
    for src in ("{&nav}h", "%launch", "*{&nav}h", "*capslock"):
        m.map(src, lambda key, state: None)
        with pytest.raises(TypeError, match="3 required positional"):
            m.map(src, lambda key, state, extra: None)
    with pytest.raises(map2.ParseError):
        m.map("*{relative X 5}", "b")


def test_async_callback_with_too_many_required_parameters_is_rejected():
    async def cb(key, state, extra):
        pass

    with pytest.raises(TypeError, match="3 required positional"):
        map2.Mapper().map("a", cb)


# --- timeouts never panic ---------------------------------------------------------------------------------


@pytest.mark.parametrize("timeout", [float("inf"), 1e20, float("nan"), -1.0])
def test_huge_or_odd_timeouts_dont_panic(timeout):
    m = map2.Mapper()
    w = map2.Writer()
    # a zero timeout may raise map2.Timeout; the point is that nothing panics
    for call in (m.sync, m.reset, m.release_all, w.flush, w.release_all):
        try:
            call(timeout=timeout)
        except map2.Timeout:
            pass
    t.settle(timeout=timeout if timeout == timeout and timeout > 0 else 5000)


def test_long_unknown_key_name_gets_no_suggestions():
    # comparing this one with every key name would take minutes
    with pytest.raises(map2.ParseError) as ei:
        map2.Mapper().press("{" + "a" * 2_000_000 + "}")
    assert "did you mean" not in str(ei.value)


def test_short_unknown_key_name_still_gets_suggestions():
    with pytest.raises(map2.ParseError, match="esc"):
        map2.Mapper().press("{escc}")


# --- unlink validates positions like link -----------------------------------------------------------------


def test_unlink_with_a_writer_as_source_is_a_type_error():
    w, m = map2.Writer(), map2.Mapper()
    with pytest.raises(TypeError, match="index 0 to be a source"):
        map2.unlink([w, m])
    r = map2.Reader()
    with pytest.raises(TypeError, match="index 1 to be a destination"):
        map2.unlink([m, r])
    map2.link([m, w])
    map2.unlink([m, w])
    assert m.next == []


def test_version_matches_cargo_toml():
    import pathlib
    import re

    cargo = (pathlib.Path(__file__).resolve().parents[2] / "Cargo.toml").read_text()
    version = re.search(r'^version = "([^"]+)"', cargo, re.M).group(1).replace("-", "")
    assert map2.__version__ == version
    assert map2.map2.__version__ == version


def test_another_layout_does_not_inherit_the_default_variant():
    map2.default(layout="us", variant="dvorak")
    w = map2.Writer()
    w.send("s")
    t.settle()
    assert t.drain(w) == "semicolon"
    w = map2.Writer(layout="fr")
    w.send("a")
    t.settle()
    assert t.drain(w) == "q"
    with pytest.raises(ValueError, match="layout 'fr', variant 'colemak'"):
        map2.Mapper(layout="fr", variant="colemak")
