"""map2: remap keys, buttons and other input devices on Linux with Python scripts.

A script builds a graph of nodes: a :class:`Reader` (input devices) linked through mappers
(:class:`Mapper`, :class:`ModifierMapper`, :class:`ChordMapper`, :class:`TextMapper`) to a
:class:`Writer` (a virtual output device), then calls :func:`wait`::

    import map2

    reader = map2.Reader(filter={"kind": "keyboard"})
    mapper = map2.Mapper()
    writer = map2.Writer(clone_from=reader)
    map2.link([reader, mapper, writer])

    mapper.map("capslock", "{esc}")
    map2.wait()

Errors raised by map2 calls derive from :class:`Error`; errors raised by your callbacks in the
background are reported through :func:`on_error` / logging (see :func:`wait` ``raise_errors``).

In a callback (any function map2 calls: mapping, hotplug and window callbacks, device filters,
``on_shutdown`` hooks, the ``on_error`` handler), map2 calls never wait: calls such as ``sync()``,
``reset()``, ``Writer.flush()``, ``Device.grab()`` or :func:`shutdown` queue their work in order and
return at once, so a callback can't deadlock map2. :func:`wait` and ``map2.testing.settle()``
raise ``RuntimeError`` there. The same holds for any code running on a thread map2 started (e.g. a
``__del__``). A callback that runs longer than 2000 ms (``map2.default(slow_callback=...)``) is
reported once as an error.

Every duration in map2 is in milliseconds: timings (``ChordMapper(timeout=50)``), timeouts
(``sync(timeout=1000)``) and reported values (``NodeState.active[...]["held_for"]``). Timings and limits
have defaults that suit most setups and can all be changed: per node through constructor arguments
(``ChordMapper(timeout=...)``, ``ModifierMapper(tap_duration=...)``, ``Reader(grab_timeout=...)``, ...)
and process-wide through :func:`default`.
"""

import re
from collections.abc import Callable, Iterable, Mapping, Sequence
from types import TracebackType
from typing import Any, Literal, TypeAlias, TypedDict, TypeVar, final, overload

from . import testing as testing

__version__: str
"""The installed map2 version, e.g. ``"3.0.0"``."""

__all__ = [
    "BackendUnavailable",
    "ChordMapper",
    "Device",
    "DeviceBusy",
    "DeviceDisconnected",
    "DeviceError",
    "DeviceInfo",
    "DeviceNotFound",
    "DevicePermissionError",
    "Error",
    "LoopError",
    "Mapper",
    "ModifierMapper",
    "NodeClosed",
    "NodeState",
    "ParseError",
    "Reader",
    "Session",
    "TextMapper",
    "Timeout",
    "VirtualWriter",
    "Watcher",
    "Window",
    "Writer",
    "default",
    "exit",
    "link",
    "list_devices",
    "on_error",
    "on_shutdown",
    "reset_all",
    "session",
    "shutdown",
    "testing",
    "trace",
    "unlink",
    "wait",
]

# ---------------------------------------------------------------------------------------------------------------------
# Type aliases (stub-only; they don't exist at runtime, import them under `if TYPE_CHECKING:`)

KeyState: TypeAlias = Literal["down", "repeat", "up"]
"""The state passed to key callbacks."""

KeyCallback: TypeAlias = Callable[..., str | bool | None]
"""A callback mapped to a key, chord or hotstring, or a fallback handler.

Called as ``callback(key, state)`` where ``key`` is the character the key types with the
current modifiers (``"a"``, ``"A"`` with shift), ``"space"``/``"tab"``/``"enter"``, or the key
name (``"f1"``, ``"left_ctrl"``); for ChordMapper the chord, e.g. ``"j+k"``; for TextMapper the
matched text. ``state`` is
``"down"``, ``"repeat"`` or ``"up"``. Key callbacks run on every state. Callbacks that accept
fewer positional parameters get fewer arguments (``lambda: ...`` works), and built-in functions
such as ``map2.exit`` only get arguments for their required parameters (one that takes ``*args``,
such as ``print``, or whose signature Python can't read, such as ``d.pop`` with a dict ``d``,
still gets both); a parameter named ``ctx`` (keyword-only, or ``**kwargs``) receives a dict with
``node``, ``key``, ``state`` and node-specific entries. A callback that can't be called this way (more than two required
positional parameters, or a required keyword-only parameter other than ``ctx``) is rejected with
``TypeError`` when it is mapped.

Return value: ``None`` (or ``False``) emits nothing and drops the event, a ``str`` is a key
sequence emitted on the node's output, ``True`` forwards the original event. Any other value, an
unparsable string or an exception is reported (see :func:`on_error`) and the event is dropped.

``async def`` callbacks are called the same way; the coroutine runs on an asyncio event loop that
map2 runs in a daemon thread, and its return value is used like a regular callback's. The node
handles its next event only after the coroutine finished, so key order is preserved but a slow
coroutine delays that node (other nodes keep running). A coroutine still running after 5000 ms
(``map2.default(async_timeout=...)``) is cancelled, its event dropped and an error reported. Like any callback, a coroutine's map2 calls never
wait (``sync()`` and ``Writer.flush()`` raise ``RuntimeError`` there). Coroutines still running at shutdown are cancelled (their events are dropped). ``map2.testing.settle()`` waits for running coroutines
(``asyncio.sleep`` is real time). Async generator functions are rejected with ``TypeError``.
"""

AxisCallback: TypeAlias = Callable[..., str | bool | None]
"""A relative/absolute axis handler: ``handler(axis, value)``, e.g. ``("rel_x", 5)``.

Same arity adaptation, ``ctx`` and return values as :data:`KeyCallback` (``True`` forwards the
event).
"""

DeviceKind: TypeAlias = Literal[
    "keyboard",
    "key",
    "mouse",
    "touchpad",
    "touchscreen",
    "tablet",
    "tablet_pad",
    "joystick",
    "pointingstick",
    "trackball",
    "switch",
    "accelerometer",
]
"""Device kinds, derived from the udev ``ID_INPUT_*`` properties."""

StrMatcher: TypeAlias = str | re.Pattern[str]
"""An exact string or a compiled regex (matched with ``re.search``)."""

class DeviceMatcher(TypedDict, total=False):
    """A dict device filter: every given key must match (an empty dict raises ``TypeError``)."""

    path: StrMatcher
    name: StrMatcher
    phys: StrMatcher
    uniq: StrMatcher
    vendor: int
    product: int
    bustype: int
    kind: DeviceKind
    properties: Mapping[str, StrMatcher]

_SingleDeviceFilter: TypeAlias = str | re.Pattern[str] | DeviceMatcher | Callable[[DeviceInfo], object]

DeviceFilter: TypeAlias = _SingleDeviceFilter | list[_SingleDeviceFilter] | tuple[_SingleDeviceFilter, ...]
"""Which devices to use.

- ``str``: a device path (symlinks such as ``/dev/input/by-id/...`` are followed each time a device is
  plugged in),
- ``re.Pattern``: searched in the device name,
- :class:`DeviceMatcher` dict: all keys must match,
- ``callable(DeviceInfo) -> bool``: a filter that raises counts as "no match" (and is reported),
- a non-empty list/tuple of the above: any of them.
"""

class AbsSpec(TypedDict, total=False):
    """Range of one absolute axis in ``Writer(capabilities=...)``; every key defaults to 0."""

    value: int
    min: int
    max: int
    fuzz: int
    flat: int
    resolution: int

class Capabilities(TypedDict, total=False):
    """``Writer(capabilities=...)``: which events the virtual device can emit.

    ``abs=True`` enables every non-multitouch axis with the range 0-255; a dict enables specific
    axes (``"X"``, ``"HAT0X"``, ...), ``True`` for the default range or an :class:`AbsSpec`.
    Multitouch axes need an explicit range.
    """

    keys: bool
    buttons: bool
    rel: bool
    abs: bool | Mapping[str, bool | AbsSpec]

class DeviceCapabilities(TypedDict):
    """Supported event codes of a device (``DeviceInfo.capabilities``)."""

    keys: list[str]
    rel: list[str]
    abs: list[str]
    sw: list[str]

WindowInfo = TypedDict("WindowInfo", {"class": str, "instance": str, "title": str})
"""The window passed to :meth:`Window.on` callbacks: ``class`` (application id), ``instance``
(X11 only, empty on Hyprland and wlroots compositors) and ``title``."""

class ActiveKey(TypedDict):
    """One entry of :attr:`NodeState.active`."""

    key: str
    source: str
    trigger: str | None
    kind: Literal["passthrough", "hold", "consumed", "callback", "swallowed"]
    outputs: frozenset[str]
    held_for: float
    """Milliseconds."""

ErrorHandler: TypeAlias = Callable[[BaseException, dict[str, Any]], object]
"""``handler(exc, ctx)`` for :func:`on_error`; ``ctx`` has ``context`` and, for mapping callbacks,
``node``, ``key`` and ``state``."""

AnyMapper: TypeAlias = Mapper | ModifierMapper | ChordMapper | TextMapper
SourceNode: TypeAlias = Reader | Device | AnyMapper
"""Nodes that produce events (can be linked *from*)."""
DestinationNode: TypeAlias = AnyMapper | Writer
"""Nodes that receive events (can be linked *to*)."""
Node: TypeAlias = Reader | Device | AnyMapper | Writer

_F = TypeVar("_F", bound=Callable[[], object])

# ---------------------------------------------------------------------------------------------------------------------
# Exceptions

class Error(Exception):
    """Base class of all map2 errors.

    Raised directly for failures that fit no subclass, e.g. :meth:`VirtualWriter.send` failing or
    an input queue overflowing.
    """

class ParseError(Error, ValueError):
    """A key, key sequence or other string argument could not be parsed.

    Raised by everything that takes keys or key sequences: ``map()``/``map_key()``/``nop()`` of the
    mappers, ``ModifierMapper(key)``, ``ChordMapper.map``, ``TextMapper.map``, ``send()``,
    ``send_after()``, ``press()``/``release()``/``tap()``, ``is_held()``, ``is_pressed()``.

    Attributes:
        input: The full string that failed to parse (None if unknown).
        position: 0-based character offset of the problem, or None.
        hint: A suggestion such as "did you mean 'left_meta'?", or None.
    """

    input: str | None
    position: int | None
    hint: str | None
    def __init__(
        self, message: str, input: str | None = None, position: int | None = None, hint: str | None = None
    ) -> None: ...

class DeviceError(Error, OSError):
    """A device could not be opened, grabbed, created or used.

    Raised by ``Reader(...)`` (when devices match but none could be opened), :meth:`Device.open`,
    and ``grab()``/``ungrab()`` of :class:`Reader` and :class:`Device`. The subclass is chosen from
    the OS error (errno); the original ``OSError`` is chained as ``__cause__``.

    Attributes:
        message: The error message (also ``str(exc)``).
        path: The device path involved, or None.
        errno: The OS error number, or None.
        strerror: The message when ``errno`` is set, else None.
        filename: Same as ``path`` when ``errno`` is set, else None.
    """

    message: str
    path: str | None
    def __init__(self, message: str, errno: int | None = None, path: str | None = None) -> None: ...

class DeviceNotFound(DeviceError):
    """No such device (or it is not an input device), or nothing matches a filter.

    Raised by :meth:`Device.open` when no device matches, by ``Writer(clone_from=reader)`` when the
    Reader has no open device, and by device operations failing with ENOENT/ENXIO/ENOTTY.
    """

class DevicePermissionError(DeviceError, PermissionError):
    """Permission denied: add your user to the 'input' group or see the secure-setup docs.

    Raised when opening or grabbing a device fails with EACCES/EPERM.
    """

class DeviceBusy(DeviceError):
    """Another program (or another Reader) has grabbed the device.

    Raised when grabbing a device fails with EBUSY.
    """

class DeviceDisconnected(DeviceError):
    """The device went away (ENODEV), e.g. it was unplugged while being opened or grabbed."""

class BackendUnavailable(Error, RuntimeError):
    """No supported backend: e.g. no window backend for this desktop, or no virtual-keyboard protocol.

    Raised by ``Window()`` on an unsupported desktop, ``VirtualWriter()`` without a Wayland
    compositor offering ``zwp_virtual_keyboard_v1``, and :func:`list_devices` / :meth:`Device.open`
    when input devices can't be listed.
    """

class Timeout(Error, TimeoutError):
    """A call that waits for map2 didn't finish within its ``timeout``.

    Raised by ``reset()``, ``release_all()``, ``sync()``, :func:`reset_all` and ``Writer.flush()`` /
    ``Writer.release_all()``. The message names the node and the call, e.g.
    ``Mapper 'nav' didn't finish reset() within 500 ms``. The work is still queued and may finish later.
    """

class NodeClosed(Error, RuntimeError):
    """The node was used after close() or map2 shutdown.

    Raised e.g. by ``Writer.send()``/``flush()``/``release_all()`` after :meth:`Writer.close`,
    by mapper methods that queue work once the node's queue is gone, and by
    ``Window.on()``/``off()`` after :meth:`Window.close`.
    """

class LoopError(Error):
    """An event went around a loop until the hop limit (``map2.default(max_hops=...)``, 64) or a node's budget of
    looping events (``map2.default(max_loop_events=...)``, 1000 per burst) ran out, and was dropped.

    Linked nodes, or callbacks sending keys, kept passing it around. Never raised by a call: reported in the
    background like a callback error (:func:`on_error` gets ``ctx`` with ``context`` and ``node``), once per
    burst. The message names the key, the node that dropped it and the last nodes it went through.
    """

# ---------------------------------------------------------------------------------------------------------------------
# Module functions

def default(
    *,
    model: str = ...,
    layout: str = ...,
    variant: str | None = ...,
    options: str | None = ...,
    max_hops: int | None = ...,
    max_loop_events: int | None = ...,
    async_timeout: float | None = ...,
    slow_callback: float | None = ...,
    shutdown_timeout: float | None = ...,
) -> None:
    """Set process-wide defaults: the XKB keyboard layout used by nodes created afterwards without
    explicit layout options, the loop limits and the callback and shutdown timeouts.

    Only the given options change. Everything except the layout applies right away to every node.

    Args:
        model: XKB model, e.g. ``"pc105"``.
        layout: XKB layout, e.g. ``"us"`` or ``"de"``.
        variant: XKB variant, e.g. ``"dvorak"``, or None. Setting another layout without a variant clears it.
        options: XKB options, e.g. ``"caps:escape"``, or None.
        max_hops: Loop limit (>= 1, default 64; None restores it), applied right away: an event that went
            through this many nodes (keys sent by a callback continue the count of the key that called it)
            is dropped and reported as :class:`LoopError`.
        max_loop_events: Breadth limit (>= 1, default 1000; None turns it off), applied right away: how many
            events that went around a loop one node accepts in a burst. A loop that fans out (more events out
            than in) is cut by this long before the hop limit; the rest of the burst is dropped and reported
            as :class:`LoopError`.
        async_timeout: Milliseconds a node waits for an ``async def`` callback before cancelling
            it (> 0, default 5000; None restores it). See :data:`KeyCallback`.
        slow_callback: Milliseconds any callback may run before it is reported as slow, once per
            call (> 0, default 2000; None restores it). The callback isn't interrupted.
        shutdown_timeout: Milliseconds a shutdown may take when no ``timeout`` is passed: at
            interpreter exit, after :func:`exit`, and for :func:`shutdown` / :func:`session` (> 0, default 1000;
            None restores it).

    Raises:
        TypeError: Unknown keyword argument or a value of the wrong type.
        ValueError: The resulting layout doesn't exist (checked right away), ``max_hops`` or
            ``max_loop_events`` < 1, or a timeout that isn't a finite number > 0.
    """

def link(chain: Sequence[Node]) -> None:
    """Links nodes in order: ``link([a, b, c])`` is ``a.link_to(b)``, then ``b.link_to(c)``.

    Fewer than 2 nodes do nothing.

    Args:
        chain: The first node must be a source (Reader, Device or mapper), the last a destination
            (mapper or Writer), the ones in between mappers.

    Raises:
        TypeError: A node can't be used at its position.

    The chain may close a loop (``link([a, b, a])``); see :class:`LoopError`.
    """

def unlink(chain: Sequence[Node]) -> None:
    """Undoes :func:`link`: calls ``a.unlink_to(b)`` for each consecutive pair.

    Raises:
        TypeError: A node can't be used at its position.
    """

def list_devices(filter: DeviceFilter | None = None) -> list[DeviceInfo]:
    """Lists input devices (without opening them), optionally filtered like ``Reader(filter=...)``.

    Example: ``list_devices({"kind": "keyboard"})``.

    Raises:
        TypeError: Invalid filter or unknown keyword argument (there are no ``name=``/``kind=``/
            ``vendor=``/``product=``/``path=`` shortcuts; use ``filter``).
        ValueError: Unknown device ``kind`` in a dict filter.
        BackendUnavailable: Input devices can't be listed.
    """

def wait(*, signals: Sequence[str] | None = None, timeout: float | None = None, raise_errors: bool = False) -> str | None:
    """Blocks until one of ``signals`` arrives, ``map2.exit()`` is called from a callback, or ``timeout`` milliseconds pass.

    Inside ``map2.testing.session()`` it returns None immediately.

    Args:
        signals: Signal names to wait for; default ``("SIGINT", "SIGTERM", "SIGHUP")``. Their
            handlers are replaced while waiting (main thread only) and restored afterwards.
        timeout: Milliseconds to wait, or None for no limit.
        raise_errors: Re-raise the first error raised by a callback in the background (the others
            are in its ``errors`` attribute).

    Returns:
        The signal name (e.g. ``"SIGINT"``), or None on timeout.

    Raises:
        SystemExit: After ``map2.exit(code)`` from a callback (map2 is shut down first).
        RuntimeError: Called from a callback or a map2 thread.
        ValueError: Unknown signal name.
        BaseException: With ``raise_errors=True``, the first unhandled background exception.
    """

def exit(code: int | None = None) -> None:
    """Exits the script cleanly with ``code`` (default 0).

    From the main thread, shuts down and raises ``SystemExit(code)``; from a callback, makes
    ``wait()`` (or the main thread) do that once the callback returned. Repeated calls while an exit is already
    pending are ignored (the first ``code`` wins), so a callback that calls ``exit()`` on both key down and key
    up raises only one ``SystemExit``. Inside ``map2.testing.session()`` the exit is only recorded.

    Raises:
        SystemExit: When called from the main thread.
    """

def shutdown(timeout: float | None = None) -> None:
    """Release every key map2 pressed, ungrab all devices and destroy all virtual devices.

    Runs the :func:`on_shutdown` hooks, closes every Reader (held keys are released through the
    graph), waits for the mappers, then closes every Writer. Finally every existing node is closed:
    Readers and Writers (``closed`` is True) and mappers refuse ``send()``, ``press()`` and the other
    methods that feed or drive them with :class:`NodeClosed`. Nodes created afterwards are open.
    Idempotent. Runs automatically at interpreter exit. In a callback it starts the shutdown and returns at once.

    Waits for a shutdown that a callback or another thread has started, within the same ``timeout``. So a
    hook that waits for a thread which calls ``shutdown()`` is held up for that call's whole ``timeout``. The
    end of the script gives a running shutdown that one's own ``timeout``, counted again from each hook, and
    half a second more.

    Args:
        timeout: Upper bound in milliseconds for the whole sequence, except for the hooks, which aren't
            interrupted; None uses ``map2.default(shutdown_timeout=...)`` (1000).
    """

def on_shutdown(callback: _F) -> _F:
    """Registers ``callback()`` to run at the start of the next shutdown (devices still grabbed, writers alive).

    Each hook runs once: at the first shutdown after it was registered, in registration order. A
    later shutdown (``map2.shutdown()`` after ``with map2.session():``, then interpreter exit) does
    not run it again; register it again to run it again. Hooks registered inside a
    ``map2.testing.session()`` are dropped when that session ends.

    Returns ``callback``, so it can be used as a decorator. Errors it raises are reported like
    other background errors.

    Raises:
        TypeError: ``callback`` is not callable, or is an ``async`` function.
    """

def session(*, timeout: float | None = None) -> Session:
    """``with map2.session(): ...`` shuts map2 down (see :func:`shutdown`) when the block ends.

    Args:
        timeout: Passed to :func:`shutdown`.
    """

def on_error(handler: ErrorHandler | None) -> ErrorHandler | None:
    """Install a handler for errors raised in background callbacks.

    Covers mapping callbacks, hotplug and window callbacks, device filters and on_shutdown hooks.
    The handler is called as ``handler(exc, ctx)``, where ``ctx`` is a dict with ``context`` (a
    description) and, depending on the source, ``node``, ``key``, ``state``. If the handler returns
    normally the error is considered handled; if it raises, that exception is logged and kept for
    ``map2.wait(raise_errors=True)``. ``None`` restores the default (log the traceback through the
    ``logging`` logger "map2").

    Returns:
        The previous handler (or None).

    Raises:
        TypeError: ``handler`` is neither callable nor None, or is an ``async`` function.
    """

def trace(enabled: bool = True, *, nodes: str | Node | Iterable[str | Node] | None = None) -> None:
    """Turn the debug trace on or off: while on, every node logs one line per event it handles.

    Lines go to the ``logging`` logger ``"map2.trace"`` at DEBUG level, for example::

        [Reader 'kbd' <- My Keyboard (/dev/input/event3)] +a
        [Mapper 'nav'] +a => +b  (mapping "a": hold b)
        [Writer 'out'] +b

    Each line shows the node, the event it got (in the :mod:`map2.testing` notation), what it emitted
    and how it decided (passthrough, the mapping that matched, what a callback returned, break-outs,
    swallowed keys). SYN and MSC events are left out. Turning the trace on sets the logger's level to
    DEBUG and, if no logging handler is configured (``logging.basicConfig()``, pytest), adds one that
    prints the lines to stderr. The environment variable ``MAP2_TRACE`` turns it on at import
    (``1``/``all``, or comma-separated node names).

    When off, the cost is one atomic load per event. Lines are produced in the node tasks and logged
    from a separate thread, in order per node; across nodes the order is best effort.

    Args:
        enabled: Turn the trace on (default) or off.
        nodes: Only trace these nodes: nodes or node names (a Reader's device lines also match the
            device name). ``None`` traces every node.

    Raises:
        TypeError: ``nodes`` contains something that is neither a str nor a node.
    """

def reset_all(timeout: float = 1000.0) -> None:
    """``reset()`` on every live node (mappers first, writers last) and wait for them.

    In a callback the resets are queued in order and it returns at once.

    Raises:
        Timeout: Some node didn't finish within ``timeout`` milliseconds.
    """

@final
class Session:
    """Context manager returned by :func:`session`: shuts down when the block ends, whatever the cause."""

    def __enter__(self) -> Session: ...
    def __exit__(
        self, exc_type: type[BaseException] | None, exc: BaseException | None, tb: TracebackType | None, /
    ) -> Literal[False]:
        """Runs :func:`shutdown`; never suppresses the exception."""

# ---------------------------------------------------------------------------------------------------------------------
# Devices

@final
class DeviceInfo:
    """Read-only description of an input device node (no need to open it).

    Returned by :func:`list_devices`, :attr:`Watcher.devices`, :attr:`Device.info` and passed to
    filter callables. Hashable and comparable. Not constructible from Python.
    """

    @property
    def path(self) -> str:
        """Device node, e.g. "/dev/input/event3"."""
    @property
    def sys_path(self) -> str:
        """sysfs path of the event node."""
    @property
    def name(self) -> str | None:
        """Device name, e.g. "Keychron K2"."""
    @property
    def phys(self) -> str | None:
        """Physical location reported by the kernel, e.g. "usb-0000:00:14.0-1/input0"."""
    @property
    def uniq(self) -> str | None:
        """Unique identifier (e.g. a serial or Bluetooth address), if any."""
    @property
    def vendor(self) -> int:
        """USB/Bluetooth vendor id."""
    @property
    def product(self) -> int:
        """Product id."""
    @property
    def bustype(self) -> int:
        """Bus type (e.g. 3 = USB, 5 = Bluetooth)."""
    @property
    def version(self) -> int:
        """Device version."""
    @property
    def kind(self) -> frozenset[str]:
        """Device kinds, e.g. frozenset({"keyboard", "key"})."""
    @property
    def physical_id(self) -> str:
        """Groups the nodes of one physical device."""
    @property
    def properties(self) -> dict[str, str]:
        """udev properties of the node and its parents."""
    @property
    def capabilities(self) -> DeviceCapabilities:
        """Supported event codes: {"keys": [...], "rel": [...], "abs": [...], "sw": [...]}."""
    def __eq__(self, value: object, /) -> bool: ...
    def __hash__(self) -> int: ...

@final
class Device:
    """One open input device node, for one connection.

    Obtained from :attr:`Reader.devices`, ``Reader.on_connect`` callbacks or :meth:`Device.open`.
    A Device is a link source: linking it routes only this device's events. Not constructible
    from Python.
    """

    @property
    def path(self) -> str:
        """Device node, e.g. "/dev/input/event3"."""
    @property
    def sys_path(self) -> str:
        """sysfs path of the event node."""
    @property
    def name(self) -> str | None:
        """Device name."""
    @property
    def phys(self) -> str | None:
        """Physical location reported by the kernel."""
    @property
    def uniq(self) -> str | None:
        """Unique identifier, if any."""
    @property
    def vendor(self) -> int:
        """Vendor id."""
    @property
    def product(self) -> int:
        """Product id."""
    @property
    def bustype(self) -> int:
        """Bus type."""
    @property
    def version(self) -> int:
        """Device version."""
    @property
    def kind(self) -> frozenset[str]:
        """Device kinds, e.g. frozenset({"keyboard", "key"})."""
    @property
    def physical_id(self) -> str:
        """Groups the nodes of one physical device."""
    @property
    def properties(self) -> dict[str, str]:
        """udev properties of the node and its parents."""
    @property
    def capabilities(self) -> DeviceCapabilities:
        """Supported event codes."""
    @property
    def info(self) -> DeviceInfo:
        """The device's DeviceInfo."""
    @property
    def connected(self) -> bool:
        """False once the device was unplugged or closed (final)."""
    @property
    def grabbed(self) -> bool:
        """Whether map2 currently holds an exclusive grab on the device."""
    @property
    def source_id(self) -> int:
        """Id of this connection, as seen by mappers."""
    @staticmethod
    def open(
        filter: DeviceFilter | None = None,
        *,
        grab: bool = True,
        grab_immediately: bool = False,
        grab_timeout: float = 2000.0,
    ) -> Device:
        """Opens exactly one device matching ``filter`` (same forms as ``Reader(filter=...)``).

        Not hotplug-aware: the Device ends when the device is unplugged.

        Args:
            filter: Which device to open (required; see :data:`DeviceFilter`).
            grab: Grab the device (default). ``False``: read-only, its events still reach other programs.
            grab_immediately: Grab right away instead of waiting until no key is held.
            grab_timeout: Milliseconds a grab waits for held keys to be released before grabbing
                anyway (default 2000; applies to this call and to :meth:`grab`).

        Raises:
            TypeError: No filter given, invalid filter, unknown keyword argument, ``grab``/
                ``grab_immediately`` not a bool (e.g. a grab mode string such as ``"immediate"``), or
                ``grab_timeout`` not a number.
            DeviceNotFound: No device matches.
            ValueError: Several devices match, unknown ``kind`` in a dict filter,
                ``grab=False, grab_immediately=True``, or a negative ``grab_timeout``.
            DeviceError: Opening or grabbing failed (subclass by errno).
            BackendUnavailable: Input devices can't be listed.
        """
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys currently held on the device (forwarded or not), canonical names, e.g. ``frozenset({"left_ctrl", "a"})``."""
    def is_pressed(self, key: str) -> bool:
        """Whether ``key`` is held on the device.

        A modifier without a side (``"ctrl"``) matches either side.

        Raises:
            ParseError: Unknown key name.
            ValueError: ``key`` is not a key or button.
        """
    def abs_value(self, axis: str) -> int | None:
        """Last value of an absolute axis (e.g. "X", "HAT0X"), or None if the device has no such axis.

        Raises:
            ValueError: Unknown axis name.
        """
    def grab(self, *, immediately: bool = False) -> None:
        """Grabs the device (other programs stop receiving its events).

        By default the grab waits until no key is held on the device (at most ``grab_timeout``, 2000 ms;
        events keep being forwarded meanwhile, so keys held now still release correctly); ``immediately=True`` grabs
        right away. Does nothing if the device is already grabbed. In a callback it returns at once;
        a failure is then reported like other background errors.

        Raises:
            DeviceError: Grabbing failed, e.g. :class:`DeviceBusy`.
        """
    def ungrab(self, release: bool = True) -> None:
        """Ungrabs the device. With ``release=True``, keys map2 forwarded as held are released first.

        Events keep being read and forwarded (like ``grab=False``).

        Raises:
            DeviceError: Ungrabbing failed.
        """
    def close(self, timeout: float = 1000.0) -> None:
        """Stops reading: releases held keys, ungrabs and closes the device. Idempotent.

        Waits (at most ``timeout`` milliseconds) until that is done, except in a callback.
        """
    def on_disconnect(self, callback: Callable[[Device], object] | None) -> None:
        """Calls ``callback(device)`` once the device disconnects (after its keys were released). None removes it.

        Raises:
            TypeError: ``callback`` is neither callable nor None, or is an ``async`` function.
        """
    def send(self, val: str) -> None:
        """Injects a key sequence as if this device sent it.

        Characters use the Reader's layout, or the :func:`map2.default` one for a device opened with :meth:`open`.

        Raises:
            ParseError: Invalid key sequence.
        """
    def link_to(self, target: DestinationNode) -> None:
        """Link this device's output to ``target``.

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to(self, target: DestinationNode) -> bool:
        """Remove the link to ``target``; returns whether it existed.

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to_all(self) -> None:
        """Remove all outgoing links."""
    @property
    def next(self) -> list[DestinationNode]:
        """The nodes this device is linked to (a new list; change links with :meth:`link_to`/:meth:`unlink_to`)."""

@final
class Reader:
    """Reads input events from device nodes (``/dev/input/event*``).

    Devices matching the filter are opened (and grabbed, see ``grab``) when the constructor
    returns, and hotplugged devices are opened as they appear. Without any filter the Reader opens
    no devices and only emits what you :meth:`send`.
    """

    def __new__(
        cls,
        *,
        filter: DeviceFilter | None = None,
        name: str = ...,
        grab: bool = True,
        grab_immediately: bool = False,
        grab_timeout: float = 2000.0,
        on_connect_timeout: float = 2000.0,
        model: str = ...,
        layout: str = ...,
        variant: str = ...,
        options: str = ...,
    ) -> Reader:
        """Create a Reader.

        Args:
            filter: Which devices to read (see :data:`DeviceFilter`), e.g. ``re.compile("Keychron")``
                or ``{"kind": "keyboard"}``. None: no devices, the Reader only emits what you :meth:`send`.
            name: Name of this node, used in error messages (not a device filter).
            grab: Grab the devices (default), so only map2 sees their events. ``False``: read-only,
                events are not consumed and other programs still receive them.
            grab_immediately: Grab right away instead of waiting until no key is held on the device
                (keys held while a script starts would otherwise get stuck).
            grab_timeout: Milliseconds a grab waits for held keys to be released before grabbing
                anyway (default 2000), for every device of this reader.
            on_connect_timeout: Milliseconds a device's events are held back while :meth:`on_connect`
                runs; past it they are delivered anyway and a warning is logged (default 2000).
            model: XKB model used to parse :meth:`send` sequences.
            layout: XKB layout.
            variant: XKB variant.
            options: XKB options.

        Raises:
            TypeError: Unknown keyword argument, invalid filter, a non-``str`` ``name``,
                ``grab``/``grab_immediately`` not a bool, or a timeout that isn't a number.
            ValueError: ``grab=False, grab_immediately=True``, unknown ``kind`` in a dict filter, or
                a negative timeout.
            DeviceError: Devices match but none could be opened (the first error; subclass by errno).
            ValueError: Invalid keyboard layout.
        """
    @property
    def devices(self) -> list[Device]:
        """The devices currently open by this reader (live ``Device`` objects)."""
    @property
    def closed(self) -> bool:
        """Whether ``close()`` was called (or map2 shut down)."""
    @property
    def name(self) -> str:
        """The node name (``name=``, or an automatic one)."""
    @property
    def next(self) -> list[DestinationNode]:
        """The nodes this reader is linked to (a new list; change links with :meth:`link_to`/:meth:`unlink_to`)."""
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys currently held on any of the reader's devices (canonical names)."""
    def on_connect(self, handler: Callable[[Device], object] | None) -> None:
        """Sets the callback for devices that connect.

        It is called right away for devices that are already connected. Device events are held
        back until it returns (at most ``on_connect_timeout``). Returning ``False`` (exactly ``False``, not just a falsy value)
        rejects the device, whether it was already open or connects later: the Reader stops
        reading it, releases its held keys, ungrabs and closes it, and ``on_disconnect`` is not
        called for it. ``None`` removes the callback.

        ``device.grab()``, ``device.ungrab()`` and ``device.send()`` can be called inside it; they
        take effect before the first event is delivered.

        Raises:
            TypeError: ``handler`` is neither callable nor None, or is an ``async`` function.
        """
    def on_disconnect(self, handler: Callable[[Device], object] | None) -> None:
        """Sets the callback for devices that disconnect.

        Releases for keys held on the device have already been sent when it runs. Closing the Reader
        disconnects its devices too, so it also runs then, but not for a device that ``on_connect`` wasn't
        called for because of the close. ``None`` removes it.

        Raises:
            TypeError: ``handler`` is neither callable nor None, or is an ``async`` function.
        """
    def link_to(self, target: DestinationNode) -> None:
        """Link this reader's output to ``target``.

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to(self, target: DestinationNode) -> bool:
        """Remove the link to ``target``; returns whether it existed.

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to_all(self) -> None:
        """Remove all outgoing links."""
    def insert_after(self, target: AnyMapper) -> None:
        """Insert ``target`` between this reader and the nodes it is linked to.

        Raises:
            TypeError: ``target`` is not a mapper.
        """
    def unlink_all(self) -> None:
        """Remove all links (same as :meth:`unlink_to_all`)."""
    def send(self, val: str) -> None:
        """Emit a key sequence on this reader's output, as if a device sent it.

        Raises:
            ParseError: Invalid key sequence.
            NodeClosed: The reader was closed.
        """
    def is_pressed(self, key: str) -> bool:
        """Whether ``key`` is held on any of the reader's devices.

        A modifier without a side (``"ctrl"``) matches either side.

        Raises:
            ParseError: Unknown key name.
            ValueError: ``key`` is not a key or button.
        """
    def grab(self, *, immediately: bool = False) -> None:
        """Grabs every device, once no key is held on it (at most ``grab_timeout`` later) or right away
        with ``immediately=True``.

        Devices connecting later are grabbed the same way. In a callback it returns at once; failures
        are then reported like other background errors.

        Raises:
            DeviceError: Grabbing a device failed, e.g. :class:`DeviceBusy`.
        """
    def ungrab(self, release: bool = True) -> None:
        """Ungrabs every device (with ``release=True``, held keys are released first).

        Devices connecting later are not grabbed. Events keep flowing (read-only).

        Raises:
            DeviceError: Ungrabbing a device failed.
        """
    def close(self, timeout: float = 1000.0) -> None:
        """Stops reading: releases keys held on the devices, ungrabs and closes them, stops watching for new devices.

        Idempotent. Waits at most ``timeout`` milliseconds for the releases to go out (then removes the
        links); past it the reader finishes closing in the background. In a callback it returns at
        once; the links are removed once the releases went out.
        """

@final
class Watcher:
    """Reports input devices as they connect and disconnect, without opening or grabbing them."""

    def __new__(
        cls,
        *,
        filter: DeviceFilter | None = None,
        name: str = ...,
    ) -> Watcher:
        """Create a Watcher; without filters it reports every input device.

        Args:
            filter: Which devices to report (see :data:`DeviceFilter`).
            name: Name of this watcher, used in error messages (not a device filter).

        Raises:
            TypeError: Unknown keyword argument, invalid filter or a non-``str`` ``name``.
            ValueError: Unknown ``kind`` in a dict filter.
        """
    @property
    def devices(self) -> list[DeviceInfo]:
        """The matching devices currently present (``DeviceInfo`` objects)."""
    @property
    def name(self) -> str:
        """The watcher's name (``name=``, or an automatic one)."""
    @property
    def closed(self) -> bool:
        """Whether ``close()`` was called (or map2 shut down)."""
    def on_connect(self, handler: Callable[[DeviceInfo], object] | None) -> None:
        """Sets the callback for devices that connect (and calls it right away for devices already present).

        ``None`` removes it.

        Raises:
            TypeError: ``handler`` is neither callable nor None, or is an ``async`` function.
        """
    def on_disconnect(self, handler: Callable[[DeviceInfo], object] | None) -> None:
        """Sets the callback ``handler(info)`` for devices that disconnect. ``None`` removes it.

        Raises:
            TypeError: ``handler`` is neither callable nor None, or is an ``async`` function.
        """
    def close(self) -> None:
        """Stops watching. Idempotent."""

# ---------------------------------------------------------------------------------------------------------------------
# Mappers

@final
class NodeState:
    """Immutable, internally consistent snapshot of a node, taken after it finished processing a message.

    Not synchronised with events still in flight; use ``node.sync()`` when that matters. Returned by
    ``state()`` of the mappers; not constructible from Python.
    """

    @property
    def seq(self) -> int:
        """Number of messages the node has processed."""
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys held on the input side, merged over all sources (including ones ignored after ``reset()``)."""
    @property
    def pressed_keys_by_source(self) -> dict[str, frozenset[str]]:
        """Keys held on the input side per source (``"upstream"``, ``"script"``, ``"source <n>"``)."""
    @property
    def modifiers(self) -> frozenset[str]:
        """Modifiers used for matching: held, not consumed by a mapping, not ignored after ``reset()``.

        Sided names (``"left_ctrl"``) and virtual modifiers (``"&nav"``).
        """
    @property
    def output_keys(self) -> frozenset[str]:
        """Keys this node currently holds down on its output."""
    @property
    def active(self) -> tuple[ActiveKey, ...]:
        """The held input keys and what they are doing.

        A tuple of dicts with ``key``, ``source``, ``trigger`` (mapping source in key syntax, or
        None), ``kind`` (``"passthrough"``, ``"hold"``, ``"consumed"``, ``"callback"``,
        ``"swallowed"``), ``outputs`` (keys it holds downstream) and ``held_for`` (milliseconds).
        """
    @property
    def buffer(self) -> str | None:
        """TextMapper: recently typed text used for matching. None for other nodes."""
    @property
    def pending(self) -> tuple[str, ...] | None:
        """ChordMapper: keys buffered while waiting for the chord timeout (not yet emitted). None for other nodes."""
    @property
    def consumed(self) -> frozenset[str] | None:
        """ChordMapper: keys that fired a chord; their release is swallowed. None for other nodes."""
    @property
    def trigger_down(self) -> bool | None:
        """ModifierMapper: the node's trigger key is held. None for other nodes."""
    @property
    def tap_pending(self) -> bool | None:
        """ModifierMapper: releasing the trigger now would fire the click action. None for other nodes."""
    @property
    def holding(self) -> bool | None:
        """ModifierMapper: the trigger currently acts as its ``hold=`` key (pressed downstream). None for other nodes."""

class _MapperBase:
    """Methods shared by Mapper, ModifierMapper, ChordMapper and TextMapper (stub-only base class)."""

    @property
    def modifiers(self) -> frozenset[str]:
        """Modifiers used for matching (held, not consumed by a mapping), e.g. ``frozenset({'left_ctrl', '&nav'})``."""
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys held on this node's input (canonical names)."""
    @property
    def output_keys(self) -> frozenset[str]:
        """Keys this node currently holds down on its output (canonical names)."""
    @property
    def name(self) -> str:
        """The node name (``name=``, or an automatic one)."""
    @property
    def next(self) -> list[DestinationNode]:
        """The nodes this node is linked to (a new list; change links with :meth:`link_to`/:meth:`unlink_to`)."""
    @property
    def prev(self) -> list[SourceNode]:
        """The nodes linked to this node (a new list; change links with :meth:`link_from`/:meth:`unlink_from`)."""
    def link_to(self, target: DestinationNode) -> None:
        """Link this node's output to ``target``.

        Loops, also to the node itself, are allowed (see :class:`LoopError`).

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to(self, target: DestinationNode) -> bool:
        """Remove the link to ``target``; returns whether it existed.

        Raises:
            TypeError: ``target`` is not a destination node.
        """
    def unlink_to_all(self) -> None:
        """Remove all outgoing links."""
    def link_from(self, target: SourceNode) -> None:
        """Link ``target``'s output to this node.

        Raises:
            TypeError: ``target`` is not a source node.
        """
    def unlink_from(self, target: SourceNode) -> bool:
        """Remove the link from ``target``; returns whether it existed.

        Raises:
            TypeError: ``target`` is not a source node.
        """
    def unlink_from_all(self) -> None:
        """Remove all incoming links."""
    def unlink_all(self) -> None:
        """Remove all incoming and outgoing links."""
    def insert_before(self, target: AnyMapper) -> None:
        """Insert ``target`` between this node and the nodes linked to it (``prev -> target -> self``).

        Raises:
            TypeError: ``target`` is not a mapper.
        """
    def insert_after(self, target: AnyMapper) -> None:
        """Insert ``target`` between this node and the nodes it is linked to (``self -> target -> next``).

        Raises:
            TypeError: ``target`` is not a mapper.
        """
    def send(self, val: str) -> None:
        """Feed a key sequence into this node's input, as if it came from upstream (it goes through the mappings).

        Keys pressed this way are tracked separately and released by ``reset()``.

        Raises:
            ParseError: Invalid key sequence.
            NodeClosed: map2 shut down (see ``closed``).
        """
    def send_after(self, val: str) -> None:
        """Emit a key sequence on this node's output (bypassing the mappings).

        ``{x down}`` stays held until ``{x up}`` or ``reset()``.

        Raises:
            ParseError: Invalid key sequence.
            NodeClosed: map2 shut down (see ``closed``).
        """
    def state(self) -> NodeState:
        """One consistent snapshot of the node's state. Lock-free; safe from any thread and from callbacks."""
    def is_held(self, key: str, *, side: Literal["input", "output"] = "input") -> bool:
        """True if ``key`` is held.

        Kind names (``"ctrl"``) match either side, sided names (``"left_ctrl"``) that side.
        Virtual modifiers and keys are written ``"&nav"`` / ``"%launch"``; a name that was never
        used is not held. On the input side, modifiers are checked against ``modifiers`` (what
        matching sees).

        Raises:
            ParseError: Unknown key name.
            ValueError: ``side`` is not "input" or "output", an invalid virtual name, or a name used
                as the other kind.
        """
    def reset(self, *, wait: bool = True, timeout: float = 1000.0) -> None:
        """Release every key this node holds downstream and clear transient state.

        Keys currently held on the input are ignored until they are pressed again, and the text
        buffer, pending chord and pending tap are cleared. Mappings are kept (see
        ``clear_mappings()``). Never waits in a callback: the reset is queued in order and it returns at once.

        Raises:
            NodeClosed: map2 shut down (see ``closed``).
            Timeout: ``wait`` is true and the node didn't finish within ``timeout`` milliseconds.
        """
    def release_all(self, *, wait: bool = True, timeout: float = 1000.0) -> None:
        """Release every key this node holds downstream and ignore keys currently held on the input until they are pressed again.

        Mappings and buffers are kept. Never waits in a callback: it is queued in order and returns at once.

        Raises:
            NodeClosed: map2 shut down (see ``closed``).
            Timeout: ``wait`` is true and the node didn't finish within ``timeout`` milliseconds.
        """
    def press(self, key: str) -> None:
        """Hold ``key`` on the output side (single-key syntax, modifier flags allowed: ``"^c"``).

        Tracked, so ``reset()`` releases it.

        Raises:
            ParseError: ``key`` is not a single key (with optional modifier flags).
            NodeClosed: map2 shut down (see ``closed``).
        """
    def release(self, key: str) -> None:
        """Drop a hold taken with ``press()``. Keys also held by an active mapping stay down.

        Raises:
            ParseError: ``key`` is not a single key.
            NodeClosed: map2 shut down (see ``closed``).
        """
    def tap(self, key: str) -> None:
        """Tap ``key`` (with modifier flags) on the output side.

        Raises:
            ParseError: ``key`` is not a single key (with optional modifier flags).
            NodeClosed: map2 shut down (see ``closed``).
        """
    def sync(self, timeout: float = 1000.0) -> None:
        """Block until every event queued to this node before the call has been processed.

        Raises:
            NodeClosed: map2 shut down (see ``closed``).
            Timeout: The node didn't finish within ``timeout`` milliseconds.
            RuntimeError: Called in a callback or on a map2 thread, where it can't wait.
        """
    def clear_mappings(self) -> None:
        """Remove all mappings and handlers. Keys held right now still release correctly."""
    @property
    def closed(self) -> bool:
        """Whether map2 shut down. Afterwards ``send()``, ``send_after()``, ``press()``, ``release()``,
        ``tap()``, ``reset()``, ``release_all()`` and ``sync()`` raise :class:`NodeClosed`; configuring
        the node (``map()``, ``clear_mappings()``, ...) and reading its state still work."""

@final
class _MapperSnapshot:
    """Opaque mapping snapshot returned by :meth:`Mapper.snapshot` (runtime name ``MapperSnapshot``)."""

@final
class _ModifierMapperSnapshot:
    """Opaque mapping snapshot returned by :meth:`ModifierMapper.snapshot`."""

@final
class _ChordMapperSnapshot:
    """Opaque mapping snapshot returned by :meth:`ChordMapper.snapshot`."""

@final
class _TextMapperSnapshot:
    """Opaque mapping snapshot returned by :meth:`TextMapper.snapshot`."""

@final
class Mapper(_MapperBase):
    """Remaps keys.

    Mappings are looked up when a key goes down; its repeat and release always follow what the
    press did. Callbacks mapped to a key run on every state (``down``, ``repeat``, ``up``) as
    ``callback(key, state)`` (see :data:`KeyCallback` for arguments and return values).
    """

    def __new__(
        cls,
        *,
        name: str | None = None,
        model: str | None = None,
        layout: str | None = None,
        variant: str | None = None,
        options: str | None = None,
        modifier_scope: Literal["shared", "physical", "node"] = "shared",
    ) -> Mapper:
        """Create a Mapper.

        Args:
            name: Node name used in error messages and ``ctx["node"]``.
            model: XKB model; the layout options default to ``map2.default(...)`` / ``XKB_DEFAULT_*`` / ``us``.
            layout: XKB layout.
            variant: XKB variant.
            options: XKB options.
            modifier_scope: Which held modifiers a key is matched against: ``"shared"`` (any
                device), ``"physical"`` (same physical device, e.g. all event nodes of one
                receiver) or ``"node"`` (same device node).

        Raises:
            ValueError: Invalid ``modifier_scope`` or keyboard layout.
        """
    def map(self, src: str, dst: str | KeyCallback) -> None:
        """Map ``src`` to a key sequence string or a callable.

        ``src`` is a key with optional modifiers and state, e.g. ``"a"``, ``"^a"``,
        ``"{left_ctrl}a"``, ``"{&nav}h"`` (virtual modifier), ``"%launch"`` (virtual key),
        ``"a down"``. A leading ``*`` (``"*{&nav}h"``) also matches while extra modifiers are held;
        exact mappings win over ``*`` ones. A key without state mapped to a single key holds that
        key while the source is held (``"{&nav}"`` holds a virtual modifier); mapped to a longer
        sequence, the sequence is typed on press.
        Callables are called on every state as ``callback(key, state)``; the return value is
        ``None``/``False`` (drop), a key sequence string (emit) or ``True`` (forward the event).

        Raises:
            ParseError: Invalid ``src`` or ``dst`` key sequence.
            TypeError: ``dst`` is neither a string nor a callable, or is an async generator function.
        """
    def map_key(self, src: str, dst: str) -> None:
        """Map a key to a single key action (``map_key("a", "b")``, ``map_key("a down", "{b down}")``).

        Raises:
            ParseError: Invalid ``src`` or ``dst``.
        """
    def map_fallback(self, handler: KeyCallback) -> None:
        """Call ``handler(key, state)`` for every key event that has no mapping.

        Return values as for ``map()`` (``True`` forwards the event, ``None`` drops it).

        Raises:
            TypeError: ``handler`` is not callable, or is an async generator function.
        """
    def map_relative(self, handler: AxisCallback) -> None:
        """Call ``handler(axis, value)`` for relative events (``"rel_x"``, 5).

        Return ``True`` to forward the event, a key sequence string to emit it, ``None`` to drop the event.

        Raises:
            TypeError: ``handler`` is not callable, or is an async generator function.
        """
    def map_absolute(self, handler: AxisCallback) -> None:
        """Call ``handler(axis, value)`` for absolute events.

        Return ``True`` to forward the event, a key sequence string to emit it, ``None`` to drop the event.

        Raises:
            TypeError: ``handler`` is not callable, or is an async generator function.
        """
    def nop(self, src: str) -> None:
        """Make ``src`` do nothing.

        Raises:
            ParseError: Invalid ``src``.
        """
    @overload
    def snapshot(self, existing: None = None) -> _MapperSnapshot:
        """Return a snapshot of the mappings and handlers."""
    @overload
    def snapshot(self, existing: _MapperSnapshot) -> None:
        """Restore a snapshot of the mappings and handlers."""

@final
class ModifierMapper(_MapperBase):
    """Turns a key into a custom modifier.

    While the trigger key is held, other keys use this node's mappings; keys pressed while it is
    up pass through. Tapping the trigger alone runs the click action (by default it types the
    trigger key itself). Regular and virtual modifiers always pass through and don't cancel the tap.

    With ``hold`` the trigger is a dual-role key: when a key without a mapping in this node is
    pressed while the trigger is held, the trigger starts acting as ``hold`` (pressed downstream
    until the trigger is released) and the key is forwarded. ``ModifierMapper("capslock",
    hold="left_ctrl")`` with ``map_click("{esc}")`` is escape when tapped, ctrl when held.
    """

    def __new__(
        cls,
        key: str,
        *,
        hold: str | None = None,
        hold_after: int | None = None,
        tap_duration: int = 50,
        name: str | None = None,
        model: str | None = None,
        layout: str | None = None,
        variant: str | None = None,
        options: str | None = None,
        modifier_scope: Literal["shared", "physical", "node"] = "shared",
    ) -> ModifierMapper:
        """Create a ModifierMapper.

        Args:
            key: The trigger key (a plain key such as ``"tab"``, ``"capslock"`` or a virtual key ``"%layer"``).
            hold: Makes the trigger a dual-role key: a single key (``"left_ctrl"``, ``"{f13}"``, ``"&nav"``)
                pressed downstream once another key without a mapping (and without a fallback
                handler) is pressed while the trigger is held, released with the trigger. Explicit
                mappings win and run with ``hold`` lifted; regular modifiers don't engage it.
            hold_after: The trigger also becomes ``hold`` after being held this many
                milliseconds without another key (then its release doesn't click). Requires ``hold``.
            tap_duration: How long the default click holds the trigger key down, in milliseconds
                (default 50). Some applications miss shorter taps.
            name: Node name used in error messages and ``ctx["node"]``.
            model: XKB model.
            layout: XKB layout.
            variant: XKB variant.
            options: XKB options.
            modifier_scope: See :class:`Mapper`.

        Raises:
            ParseError: Invalid trigger ``key`` or ``hold`` key.
            ValueError: Invalid ``modifier_scope``, ``hold_after`` (not positive, or without
                ``hold``), ``tap_duration`` (not positive) or keyboard layout.
        """
    def map(self, src: str, dst: str | KeyCallback) -> None:
        """Map ``src`` to ``dst`` while the trigger key is held (same syntax and semantics as ``Mapper.map``).

        Raises:
            ParseError: Invalid ``src`` or ``dst`` key sequence.
            TypeError: ``dst`` is neither a string nor a callable, or is an async generator function.
        """
    def map_key(self, src: str, dst: str) -> None:
        """Map a key to a single key action while the trigger key is held (see ``Mapper.map_key``).

        Raises:
            ParseError: Invalid ``src`` or ``dst``.
        """
    def map_click(self, dst: str | KeyCallback) -> None:
        """What tapping the trigger alone does: a key sequence string or a callable.

        The callable is called as ``callback(key, state)`` with state ``"up"``. Default: tap the
        trigger key (held for ``tap_duration``).

        Raises:
            ParseError: Invalid key sequence.
            TypeError: ``dst`` is neither a string nor a callable, or is an async generator function.
        """
    def map_fallback(self, handler: KeyCallback) -> None:
        """Call ``handler(key, state)`` for keys pressed while the trigger is held that have no mapping.

        Raises:
            TypeError: ``handler`` is not callable, or is an async generator function.
        """
    def nop(self, src: str) -> None:
        """Make ``src`` do nothing while the trigger key is held.

        Raises:
            ParseError: Invalid ``src``.
        """
    def interrupt(self) -> None:
        """Act as if another key was pressed while the trigger is held.

        Only the click is cancelled: the trigger keeps acting as a modifier until it is released,
        it just won't run the click action then. With ``hold``, the trigger starts acting as its
        hold key right away (pressed now, released with the trigger). Does nothing while the
        trigger is up. Use it to let input that doesn't pass through this node count, e.g. a mouse
        click on another device::

            caps = map2.ModifierMapper("capslock", hold="left_ctrl")
            caps.map_click("{esc}")
            def on_mouse(key, state):
                if state == "down":
                    caps.interrupt()
                return True  # forward the click

            mouse_mapper.map_fallback(on_mouse)

        Queued in order with the node's input; never waits, so it is safe in callbacks.

        Raises:
            NodeClosed: map2 shut down (see ``closed``).
        """
    @overload
    def snapshot(self, existing: None = None) -> _ModifierMapperSnapshot:
        """Return a snapshot of the mappings and handlers (see ``Mapper.snapshot``)."""
    @overload
    def snapshot(self, existing: _ModifierMapperSnapshot) -> None:
        """Restore a snapshot of the mappings and handlers."""

@final
class ChordMapper(_MapperBase):
    """Maps chords (keys pressed together within ``timeout`` milliseconds, default 50) to sequences or callbacks.

    Keys that don't form a chord pass through. Chord callbacks are called once when the chord
    fires, as ``callback(chord, state)``, e.g. ``("j+k", "down")``.
    """

    def __new__(
        cls,
        *,
        name: str | None = None,
        model: str | None = None,
        layout: str | None = None,
        variant: str | None = None,
        options: str | None = None,
        timeout: int = 50,
    ) -> ChordMapper:
        """Create a ChordMapper.

        Args:
            name: Node name used in error messages and ``ctx["node"]``.
            model: XKB model.
            layout: XKB layout.
            variant: XKB variant.
            options: XKB options.
            timeout: How close together (in milliseconds) the keys of a chord must be pressed.
                A key that could start a chord is held back this long before it is typed, so keep
                it short. 1 to 1000.

        Raises:
            ValueError: Invalid keyboard layout or ``timeout``.
        """
    def map(self, keys: Sequence[str], to: str | KeyCallback, /) -> None:
        """Map a chord (2 or more plain keys, e.g. ``["j", "k"]``) to a key sequence string or a callable.

        The callable is called as ``callback(chord, state)``; return values as for ``Mapper.map``.
        (Both parameters are positional-only.)

        Raises:
            ParseError: Invalid key name or key sequence.
            ValueError: Fewer than 2 different keys, or a modifier key in the chord.
            TypeError: ``to`` is neither a string nor a callable, or is an async generator function.
        """
    @overload
    def snapshot(self, existing: None = None) -> _ChordMapperSnapshot:
        """Return a snapshot of the mappings (see ``Mapper.snapshot``)."""
    @overload
    def snapshot(self, existing: _ChordMapperSnapshot) -> None:
        """Restore a snapshot of the mappings."""

@final
class TextMapper(_MapperBase):
    """Hotstrings: when the typed text ends with a mapped string, it is replaced.

    The text is erased with backspaces and replaced by the mapping (a key sequence), or a callback
    ``callback(text, "down")`` runs. All input passes through unchanged. Typing with
    ctrl, left alt or meta held, Delete, Enter, Escape, Tab, navigation keys and mouse buttons reset
    the buffer.
    """

    def __new__(
        cls,
        *,
        name: str | None = None,
        model: str | None = None,
        layout: str | None = None,
        variant: str | None = None,
        options: str | None = None,
        callback_delay: int = 10,
    ) -> TextMapper:
        """Create a TextMapper.

        Args:
            name: Node name used in error messages and ``ctx["node"]``.
            model: XKB model.
            layout: XKB layout (used to know which characters keys type).
            variant: XKB variant.
            options: XKB options.
            callback_delay: Before a hotstring callback runs, the typed text is erased with
                backspaces; the callback waits this many milliseconds per erased character so
                applications have processed them (default 10, 0 runs it right away).

        Raises:
            ValueError: Invalid keyboard layout or a negative ``callback_delay``.
        """
    def map(self, text: str, to: str | KeyCallback, /) -> None:
        """Map typed text to a key sequence string or a callable ``callback(text, "down")``.

        ``text`` is plain text, taken literally, each character typeable on the node's layout.
        (Both parameters are positional-only.)

        Raises:
            ValueError: ``text`` is empty.
            ParseError: ``text`` contains a character the layout can't type, or
                ``to`` is an invalid key sequence.
            TypeError: ``to`` is neither a string nor a callable, or is an async generator function.
        """
    @overload
    def snapshot(self, existing: None = None) -> _TextMapperSnapshot:
        """Return a snapshot of the mappings (see ``Mapper.snapshot``)."""
    @overload
    def snapshot(self, existing: _TextMapperSnapshot) -> None:
        """Restore a snapshot of the mappings."""

# ---------------------------------------------------------------------------------------------------------------------
# Output

@final
class Writer:
    """Writes events into a virtual output device (uinput).

    Events are written in frames; ``pressed_keys`` tracks what the device holds, and held keys are
    released on :meth:`close`/shutdown.
    """

    def __new__(
        cls,
        *,
        name: str = ...,
        device_name: str = ...,
        phys: str = ...,
        vendor: int = ...,
        product: int = ...,
        bustype: int = ...,
        version: int = ...,
        capabilities: Capabilities = ...,
        clone_from: str | Device | Reader = ...,
        close_delay: int = 20,
        model: str = ...,
        layout: str = ...,
        variant: str = ...,
        options: str = ...,
    ) -> Writer:
        """Create a Writer and its virtual device.

        Args:
            name: Node name used in error messages.
            device_name: Name of the virtual device (default ``"Virtual map2 output"`` or the cloned
                device's name).
            phys: Physical location of the virtual device (default: none).
            vendor: Vendor id of the virtual device, 0 to 0xffff like the other ids (default 0).
            product: Product id.
            bustype: Bus type (e.g. 3 = USB, 5 = Bluetooth, 0x11 = PS/2).
            version: Device version.
            capabilities: Events the device can emit (default: keys, buttons and relative axes).
            clone_from: Copy name and capabilities of a device: a path, a :class:`Device` or a
                :class:`Reader` (its first open device). ``phys`` and the ids aren't copied. Can't be
                combined with ``capabilities``.
            close_delay: On :meth:`close`, how long the device stays after its last event, in
                milliseconds, so programs reading it see everything (default 20; 0 destroys it
                right away).
            model: XKB model used to turn characters in :meth:`send` into keys.
            layout: XKB layout.
            variant: XKB variant.
            options: XKB options.

        Raises:
            TypeError: Unknown keyword argument, wrong type, invalid ``capabilities`` or both
                ``clone_from`` and ``capabilities``.
            ValueError: Invalid axis in ``capabilities``, an id outside 0 to 0xffff, invalid keyboard
                layout or a negative ``close_delay``.
            DeviceNotFound: ``clone_from`` is a Reader without an open device, or a path that
                doesn't exist.
            DevicePermissionError: No access to ``/dev/uinput`` (or the ``clone_from`` device).
            DeviceError: The virtual device can't be created for another reason.
        """
    @property
    def pressed_keys(self) -> frozenset[str]:
        """Keys currently held on the output device (canonical names), e.g. ``frozenset({"left_ctrl", "a"})``.

        Holds are counted per source (each device, each linked node, :meth:`send`): a key stays held until
        the last source holding it releases it.
        """
    @property
    def closed(self) -> bool:
        """Whether the writer was closed."""
    @property
    def name(self) -> str:
        """The node name (``name=``, or an automatic one)."""
    @property
    def prev(self) -> list[SourceNode]:
        """The nodes linked to this writer (a new list; change links with :meth:`link_from`/:meth:`unlink_from`)."""
    def link_from(self, target: SourceNode) -> None:
        """Link ``target``'s output to this writer.

        Raises:
            TypeError: ``target`` is not a source node.
        """
    def unlink_from(self, target: SourceNode) -> bool:
        """Remove the link from ``target``; returns whether it existed. Keys only ``target`` held are released.

        Raises:
            TypeError: ``target`` is not a source node.
        """
    def unlink_from_all(self) -> None:
        """Remove all incoming links."""
    def unlink_all(self) -> None:
        """Remove all links (same as :meth:`unlink_from_all`)."""
    def send(self, val: str) -> None:
        """Write a key sequence to the virtual device.

        ``send()`` holds keys on its own: releasing a key that a linked source also holds doesn't release
        it on the device, and a key-up for a key ``send()`` didn't press is ignored.

        Raises:
            ParseError: Invalid key sequence.
            NodeClosed: The writer was closed.
        """
    def release_all(self, timeout: float = 1000.0) -> None:
        """Releases every key this writer holds, whoever holds it (after the events already queued).

        The holds are forgotten: later releases of those keys from linked sources aren't written.
        Returns once the releases are written. In a callback it queues the releases and returns at once.

        Raises:
            NodeClosed: The writer was closed.
            Timeout: The releases weren't written within ``timeout`` milliseconds.
        """
    def flush(self, timeout: float = 1000.0) -> None:
        """Waits until every event queued so far is written.

        Raises:
            NodeClosed: The writer was closed.
            Timeout: The events weren't written within ``timeout`` milliseconds.
            RuntimeError: Called in a callback or on a map2 thread, where it can't wait.
        """
    def close(self, timeout: float = 1000.0) -> None:
        """Writes what is queued, releases every held key and destroys the virtual device.

        Idempotent; afterwards ``send()`` raises :class:`NodeClosed`. In a callback it returns at once.
        """

@final
class VirtualWriter:
    """Types text through the Wayland compositor's virtual-keyboard protocol (``zwp_virtual_keyboard_v1``).

    Works on wlroots-based compositors (Sway, Hyprland, ...) without uinput access. Not a node: it
    can't be linked.
    """

    def __new__(cls) -> VirtualWriter:
        """Connect to the compositor and create a virtual keyboard.

        Raises:
            BackendUnavailable: No Wayland compositor, or it lacks ``zwp_virtual_keyboard_v1``.
            TypeError: Any keyword argument (there are none).
        """
    def send(self, val: str) -> None:
        """Types ``val`` through the compositor's virtual-keyboard protocol.

        ``val`` is literal text (each character is typed), not a key sequence. Connects again if the
        compositor was restarted.

        Raises:
            BackendUnavailable: The compositor is gone.
            Error: Typing failed, also because the connection broke meanwhile. The first part of ``val``
                may have been typed.
        """

# ---------------------------------------------------------------------------------------------------------------------
# Windows

@final
class _WindowSubscription:
    """Handle returned by :meth:`Window.on`, for :meth:`Window.off` (runtime name ``WindowSubscription``)."""

@final
class Window:
    """Calls functions when the active window changes (Hyprland, X11, and Wayland compositors with
    the ``wlr-foreign-toplevel-management`` protocol such as Sway, river, Wayfire, labwc or niri).

    On wlroots compositors ``class`` is the Wayland ``app_id`` and ``instance`` is empty.

    Callbacks run one at a time, in order, on a map2 thread, and may call any map2 method.
    """

    def __new__(cls) -> Window:
        """Start watching the active window.

        Raises:
            BackendUnavailable: Unsupported desktop/platform (e.g. GNOME or KDE on Wayland, which
                lack ``wlr-foreign-toplevel-management``).
            TypeError: Any keyword argument (there are none).
        """
    def on(self, event: Literal["focus", "blur"], callback: Callable[[WindowInfo], object]) -> _WindowSubscription:
        """Calls ``callback(window)`` on ``"focus"`` or ``"blur"``.

        ``"focus"``: a window got focus or changed its title (also called right away with the current window).
        ``"blur"``: focus moved to no window (called with the window that lost focus). ``window`` is
        a dict with ``class``, ``instance`` and ``title``.

        Returns:
            A subscription for :meth:`off`.

        Raises:
            ValueError: Unknown ``event``.
            TypeError: ``callback`` is not callable, or is an ``async`` function.
            NodeClosed: The window watcher was closed.
        """
    def off(self, subscription: _WindowSubscription) -> None:
        """Removes a subscription returned by ``on()``. Does nothing with a subscription of another Window.

        Raises:
            NodeClosed: The window watcher was closed.
        """
    def close(self) -> None:
        """Stops watching the active window. Idempotent."""
