"""Deterministic testing utilities for map2 scripts.

Inside ``with map2.testing.session():`` every Reader/Writer created uses in-memory backends (no devices are
grabbed, no uinput devices are created), time is virtual, and callback errors are collected and re-raised
from ``settle()``/``advance()``.

Typical use::

    from map2 import testing as t

    with t.session():
        r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
        map2.link([r, m, w])
        m.map("a", "b")
        t.push(r, "+a -a")
        t.settle()
        assert t.drain(w) == "+b -b"

``settle()`` also waits for the coroutines of ``async def`` callbacks (``asyncio.sleep`` there is real time).
Untracked concurrency (threads or asyncio tasks started by user code) is not covered by ``settle()``.
"""

# This file is executed inside the ``map2.testing`` module namespace by the Rust extension; the names
# ``_parse``, ``_render``, ``_drain``, ``_peek``, ``settle``, ``_session_enter``, ... are provided by Rust.

__all__ = [
    "session",
    "Session",
    "ev",
    "tap",
    "hold",
    "push",
    "drain",
    "peek",
    "settle",
    "advance",
    "run_timers",
    "now_ms",
    "pending_timers",
    "stats",
    "active",
    "Event",
    "FakeDevice",
    "add_device",
    "devices",
    "focus",
    "blur",
    "Events",
    "CallbackError",
    "SettleTimeout",
    "capture_trace",
]


class Events(list):
    """A list of Event that compares equal to a notation string (``Events(...) == "+a -a"``)."""

    def __eq__(self, other):
        if isinstance(other, str):
            other = _parse(other)
        if isinstance(other, (list, tuple)):
            return list.__eq__(self, list(other))
        return NotImplemented

    def __ne__(self, other):
        eq = self.__eq__(other)
        return eq if eq is NotImplemented else not eq

    __hash__ = None  # type: ignore[assignment]

    def __str__(self):
        return _render(self)

    def __repr__(self):
        return f"Events({_render(self)!r})"

    def __add__(self, other):
        if isinstance(other, str):
            other = _parse(other)
        return Events(list.__add__(self, list(other)))

    def __iadd__(self, other):
        if isinstance(other, str):
            other = _parse(other)
        list.extend(self, other)
        return self


def ev(spec):
    """Parse the event notation, e.g. ``ev("+left_ctrl a -left_ctrl")``.

    Items: ``+key`` down, ``-key`` up, ``=key`` repeat, ``key`` tap (down+up), ``TYPE:CODE:VALUE`` for any
    event (``rel:x:-15``, ``abs:hat0x:1``), ``|`` for SYN_REPORT. Key names are map2's own
    key names (as in ``pressed_keys``), case-insensitive, ``_``/``-`` interchangeable, same aliases as key syntax.
    """
    return Events(_parse(spec))


def tap(*keys):
    """``tap("a", "b") == ev("+a -a +b -b")``."""
    return Events(_parse(" ".join(keys)))


def hold(key, inner=""):
    """``hold("left_ctrl", tap("a")) == ev("+left_ctrl +a -a -left_ctrl")``."""
    if not isinstance(inner, str):
        inner = _render(inner)
    return Events(_parse(f"+{key} {inner} -{key}"))


def drain(writer, *, frames=False):
    """Remove and return what a Writer created in this session has written (SYN omitted unless frames=True)."""
    return Events(_drain(writer, frames=frames))


def peek(writer, *, frames=False):
    """Like drain() without consuming."""
    return Events(_peek(writer, frames=frames))


class Session:
    """Context manager returned by session(). On exit it settles and fails if callback errors were
    collected or events were dropped/nodes panicked (when ``strict``)."""

    def __init__(self, clock="virtual", errors="collect", strict=True):
        self.clock = clock
        self.errors = errors
        self.strict = strict
        self.exit_codes = []

    def __enter__(self):
        _session_enter(clock=self.clock, errors=self.errors)
        return self

    def __exit__(self, exc_type, exc, tb):
        try:
            if exc_type is None:
                settle()
                if self.strict:
                    dropped, panics = _totals()
                    if dropped or panics:
                        raise AssertionError(
                            f"map2.testing: {dropped} event(s) dropped and {panics} node panic(s) during the session"
                        )
        finally:
            self.exit_codes = _exit_requests()
            _session_exit()
        return False


def session(*, clock="virtual", errors="collect", strict=True):
    """Start a testing session (use as a context manager).

    clock: ``"virtual"`` (timers only fire via advance()/run_timers()) or ``"real"``.
    errors: ``"collect"`` (callback errors are re-raised from settle()) or ``"default"`` (production policy).
    strict: on exit, fail if any event was dropped or a node panicked.
    """
    return Session(clock=clock, errors=errors, strict=strict)


import logging as _logging


class _ListHandler(_logging.Handler):
    def __init__(self, lines):
        super().__init__(level=0)
        self._lines = lines

    def emit(self, record):
        self._lines.append(record.getMessage())


class capture_trace:
    """Turn on ``map2.trace()`` and collect its lines into a list (use as a context manager).

    ``nodes`` is passed to ``map2.trace()``. Lines are logged asynchronously: they are all in the list once
    ``settle()`` returns. On exit the previous trace state is restored. The lines still propagate to the
    ``"map2.trace"`` logger's ancestors (pytest's ``caplog`` sees them too).

    ::

        with t.session(), t.capture_trace() as lines:
            ...
            t.settle()
        assert "[Mapper 'nav'] +a => +b  (mapping \\"a\\": hold b)" in lines
    """

    def __init__(self, *, nodes=None):
        self._nodes = nodes
        self.lines = []

    def __enter__(self):
        import map2

        self._previous = _trace_state()
        self._logger = _logging.getLogger("map2.trace")
        self._handler = _ListHandler(self.lines)
        self._logger.addHandler(self._handler)
        map2.trace(True, nodes=self._nodes)
        return self.lines

    def __exit__(self, exc_type, exc, tb):
        import map2

        enabled, nodes = self._previous
        map2.trace(enabled, nodes=nodes)
        self._logger.removeHandler(self._handler)
        return False
