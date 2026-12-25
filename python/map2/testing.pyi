"""Deterministic testing utilities for map2 scripts.

Inside ``with map2.testing.session():`` every Reader/Writer/Device/Watcher created uses in-memory backends
(no devices are opened or grabbed, no uinput devices are created), time is virtual, and errors raised in the
background (callbacks, timers, device tasks) are collected and re-raised from ``settle()``/``advance()``.

Typical use::

    from map2 import testing as t

    with t.session():
        r, m, w = map2.Reader(), map2.Mapper(), map2.Writer()
        map2.link([r, m, w])
        m.map("a", "b")
        t.push(r, "+a -a")
        t.settle()
        assert t.drain(w) == "+b -b"

Untracked concurrency (threads or asyncio tasks started by user code) is not covered by ``settle()``.
"""

from collections.abc import Iterable, Mapping, Sequence
from types import TracebackType
from typing import Any, Literal, final, overload

from . import DeviceInfo, Node, Timeout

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

class CallbackError(Exception):
    """A background error that isn't a Python exception (e.g. an internal failure in a node task).

    Raised by settle()/advance()/run_timers(). Python exceptions raised by callbacks are re-raised as
    themselves, and so are the errors map2 raises for invalid callback return values (``TypeError``
    for an unsupported type, ``map2.ParseError`` for an unparsable key sequence).
    """

class SettleTimeout(Timeout):
    """settle() did not reach quiescence before its timeout (a callback is blocked, or work is stuck)."""

@final
class Event:
    """A single input event.

    Compares equal to another Event with the same type/code/value, or to a string in the event notation
    describing exactly this event (e.g. ``"+a"``). Timestamps are ignored.
    """

    @overload
    def __new__(cls, spec: str, *, type: None = None, code: None = None, value: None = None) -> Event: ...
    @overload
    def __new__(cls, spec: None = None, *, type: int, code: int, value: int) -> Event: ...
    @property
    def type(self) -> int:
        """The evdev event type number (e.g. 1 for EV_KEY)."""
    @property
    def code(self) -> int:
        """The evdev event code number (e.g. 30 for KEY_A)."""
    @property
    def value(self) -> int:
        """The event value (keys: 0 up, 1 down, 2 repeat)."""
    @property
    def name(self) -> str:
        """The evdev code name, e.g. ``"KEY_A"``."""
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...

class Events(list[Event]):
    """A list of Event that compares equal to a notation string (``Events(...) == "+a -a"``)."""

    def __eq__(self, other: object) -> bool: ...
    def __ne__(self, other: object) -> bool: ...
    __hash__: None  # type: ignore[assignment, misc]
    def __add__(self, other: str | Iterable[Event]) -> Events: ...  # type: ignore[override]

def ev(spec: str) -> Events:
    """Parse the event notation, e.g. ``ev("+left_ctrl a -left_ctrl")``.

    Items: ``+key`` down, ``-key`` up, ``=key`` repeat, ``key`` tap (down+up), ``TYPE:CODE:VALUE`` for any
    event (``rel:x:-15``, ``abs:hat0x:1``), ``|`` for SYN_REPORT. Key names are map2's own
    key names (as in ``pressed_keys``), case-insensitive, ``_``/``-`` interchangeable, same aliases as key syntax;
    ``&nav`` / ``%launch`` are virtual modifiers / keys (``"+&nav h -&nav"``).

    Raises:
        ValueError: unknown key name, invalid virtual name or malformed item.
    """

def tap(*keys: str) -> Events:
    """``tap("a", "b") == ev("+a -a +b -b")``."""

def hold(key: str, inner: str | Iterable[Event] = "") -> Events:
    """``hold("left_ctrl", tap("a")) == ev("+left_ctrl +a -a -left_ctrl")``."""

def push(node: Any, events: str | Iterable[Event | str]) -> None:
    """Inject raw events into a node, bypassing keyboard layouts.

    For a Reader or Device the events are delivered to the nodes linked after it (as if a device produced
    them); for mappers and writers they are enqueued as the node's input. Call settle() to wait for them.

    Raises:
        TypeError: ``node`` isn't a map2 node, or ``events`` has the wrong type.
        ValueError: invalid event notation.
    """

def drain(writer: Any, *, frames: bool = False) -> Events:
    """Remove and return what a Writer created in this session has written.

    SYN_REPORT events are omitted unless ``frames=True`` (then they show as ``|``).

    Raises:
        TypeError: ``writer`` isn't a map2.Writer.
    """

def peek(writer: Any, *, frames: bool = False) -> Events:
    """Like drain() without consuming the events."""

def settle(timeout: float = 5000.0) -> None:
    """Block until every event pushed or sent so far has been fully processed.

    That includes transitive effects and Python callbacks (also the coroutines of ``async def`` callbacks,
    which run in real time), but not work parked on the virtual clock (use advance()/run_timers() for that).

    Raises:
        Exception: the first background error (e.g. the exception a callback raised), re-raised as-is with a
            note saying where it happened; all collected errors (that one first) are in its ``errors``
            attribute.
        CallbackError: the first background error wasn't a Python exception.
        SettleTimeout: quiescence wasn't reached within ``timeout`` milliseconds.
        RuntimeError: called from inside a map2 callback or on a map2 thread.
    """

def advance(ms: float, *, timeout: float = 5000.0) -> None:
    """Advance the virtual clock by ``ms`` milliseconds, firing due timers in time order and settling after
    each one.

    Raises:
        RuntimeError: the session doesn't use the virtual clock.
        ValueError: ``ms`` is negative.
        Exception: like settle().
    """

def run_timers(*, timeout: float = 5000.0) -> None:
    """Advance the virtual clock until no timers are pending.

    Raises:
        RuntimeError: the session doesn't use the virtual clock, or timers keep rescheduling themselves.
        Exception: like settle().
    """

def now_ms() -> float:
    """Milliseconds of virtual time since the session started."""

def pending_timers() -> list[float]:
    """Due times (virtual ms) of the pending timers, sorted."""

def stats() -> dict[str, dict[str, int]]:
    """Per-node counters of live nodes: ``{name: {"received", "dropped", "queued", "panics"}}``."""

def active() -> bool:
    """Whether a testing session is active."""

@final
class FakeDevice:
    """A fake input device plugged into the session's in-memory device hub (see add_device())."""

    @property
    def path(self) -> str:
        """Device node path (``/dev/input/event1000``, or the ``path`` given to add_device())."""
    @property
    def sys_path(self) -> str:
        """sysfs path (identity of the device connection)."""
    @property
    def name(self) -> str | None:
        """The device name."""
    @property
    def info(self) -> DeviceInfo:
        """The map2.DeviceInfo readers see for this device."""
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys the device reports as held (canonical names, e.g. ``frozenset({"left_ctrl", "a"})``)."""
    @property
    def grabbed(self) -> bool:
        """Whether some reader holds an exclusive grab."""
    @property
    def open_handles(self) -> int:
        """Number of open handles (readers/devices reading it)."""
    @property
    def connected(self) -> bool:
        """False once unplugged."""
    def write(self, events: str | Iterable[Event | str], *, frame: bool = True) -> None:
        """Emit events from the device, in the event notation (or a list of Event).

        With ``frame=True`` (default) and no explicit ``|`` in the input, every event becomes its own frame
        (event + SYN_REPORT), like a keyboard reporting one key at a time.

        Raises:
            RuntimeError: the device was unplugged.
            ValueError: invalid notation.
        """
    def unplug(self) -> None:
        """Unplug the device: watchers get a removal, readers see the device vanish (and send synthetic
        releases for keys they forwarded). Idempotent."""

def add_device(
    name: str = "map2 fake device",
    *,
    path: str | None = None,
    kind: str | Sequence[str] | None = None,
    vendor: int = 0,
    product: int = 0,
    bustype: int = 3,
    phys: str | None = None,
    uniq: str | None = None,
    properties: Mapping[str, str] | None = None,
    open_errno: int | None = None,
) -> FakeDevice:
    """Plug a fake input device into the session's device hub.

    Readers/Watchers/map2.Device created in the session see it like a real device (filters, grabs, hotplug
    callbacks, synthetic releases on unplug). ``kind`` sets the ``ID_INPUT_*`` udev properties (default
    keyboard; ``"mouse"``, ``"joystick"``, ...); ``properties`` adds/overrides udev properties.
    ``open_errno`` makes opening the device fail with that OS error (e.g. ``errno.EACCES``).

    Raises:
        RuntimeError: no testing session is active.
        TypeError: ``kind`` isn't a str or a list of str.
    """

def devices() -> list[FakeDevice]:
    """Fake devices currently plugged in."""

def focus(cls: str, title: str = "", instance: str = "") -> None:
    """Make a fake window the active one: "focus" callbacks of every map2.Window created in the session get
    ``{"class": cls, "title": title, "instance": instance}``.

    Raises:
        RuntimeError: no testing session is active.
    """

def blur() -> None:
    """No window is focused any more: "blur" callbacks get the previously focused window.

    Raises:
        RuntimeError: no testing session is active.
    """

class Session:
    """Context manager returned by session().

    On exit it settles and fails if background errors were collected, or (with ``strict``) if events were
    dropped or a node panicked.
    """

    clock: Literal["virtual", "real"]
    errors: Literal["collect", "default"]
    strict: bool
    exit_codes: list[int]
    """Exit codes passed to map2.exit() during the session (filled in when the session exits)."""
    def __init__(
        self,
        clock: Literal["virtual", "real"] = "virtual",
        errors: Literal["collect", "default"] = "collect",
        strict: bool = True,
    ) -> None: ...
    def __enter__(self) -> Session: ...
    def __exit__(
        self, exc_type: type[BaseException] | None, exc: BaseException | None, tb: TracebackType | None
    ) -> Literal[False]: ...

def session(
    *,
    clock: Literal["virtual", "real"] = "virtual",
    errors: Literal["collect", "default"] = "collect",
    strict: bool = True,
) -> Session:
    """Start a testing session (use as a context manager).

    Args:
        clock: ``"virtual"`` (timers only fire via advance()/run_timers()) or ``"real"``.
        errors: ``"collect"`` (background errors are re-raised from settle()) or ``"default"`` (production
            policy: log and continue).
        strict: on exit, fail if any event was dropped or a node panicked.

    Raises:
        RuntimeError: a session is already active (on enter).
        ValueError: invalid ``clock``/``errors``.
    """

class capture_trace:
    """Turn on :func:`map2.trace` and collect its lines into a list (use as a context manager).

    ``with t.capture_trace() as lines: ...``: ``lines`` is a ``list[str]``, one entry per trace line. Lines are
    logged asynchronously; they are all in the list once ``settle()`` returns. On exit the previous trace state
    is restored. The lines still propagate to the ``"map2.trace"`` logger's ancestors (pytest's ``caplog`` sees
    them too).

    Args:
        nodes: Passed to :func:`map2.trace`: only trace these nodes (nodes or node names).
    """

    lines: list[str]
    def __init__(self, *, nodes: str | Node | Iterable[str | Node] | None = None) -> None: ...
    def __enter__(self) -> list[str]: ...
    def __exit__(
        self, exc_type: type[BaseException] | None, exc: BaseException | None, tb: TracebackType | None
    ) -> Literal[False]: ...
