---
title: map2.testing
description: Deterministic test utilities, in-memory devices, a virtual clock and event helpers.
sidebar:
  order: 15
---

`map2.testing` runs map2 scripts without hardware. Inside `with map2.testing.session():`

- devices are fake: nothing is opened, grabbed or created on your system,
- time is virtual and moves only when you say so,
- background errors, such as an exception in a callback, are raised by the next
  [`settle()`](#settle) or [`advance()`](#advance).

`settle()` also waits for coroutines of `async def` callbacks (their `asyncio.sleep` is real time).
It doesn't wait for threads or asyncio tasks that your code starts. See
[Testing your scripts](/map2/guides/testing/).

```py title="test_remap.py"
import map2
from map2 import testing as t

def test_capslock_is_escape():
    with t.session():
        reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
        map2.link([reader, mapper, writer])
        mapper.map("capslock", "{esc}")

        t.push(reader, "+capslock -capslock")
        t.settle()
        assert t.drain(writer) == "+esc -esc"
```

:::note
The runnable examples below omit the `with t.session():` line: they run inside a session that is already
active. Outside a session, `map2.Writer()` would create a real virtual device.
:::

## Event notation

Most functions take events as a string:

| Item | Meaning |
| --- | --- |
| `+key` | key down |
| `-key` | key up |
| `=key` | key repeat |
| `key` | tap (down + up) |
| `TYPE:CODE:VALUE` | any event, e.g. `rel:x:-15`, `abs:hat0x:1` |
| `+&nav`, `%launch` | a [virtual modifier or key](/map2/guides/virtual-keys/) |
| `\|` | `SYN_REPORT` (end of a frame) |

Key names are map2's own key names, as reported by `pressed_keys` (`left_ctrl`, `btn_left`):
case-insensitive, `_` and `-` interchangeable, same aliases as in key sequences. Events print with
the canonical names.

## Sessions

### `session`

```py
map2.testing.session(
    *,
    clock: Literal["virtual", "real"] = "virtual",
    errors: Literal["collect", "default"] = "collect",
    strict: bool = True,
) -> Session
```

Starts a testing session in a `with` block.

**Parameters**

- `clock` (`Literal["virtual", "real"]`, default `"virtual"`): `"virtual"` (timers only fire via
  `advance()`/`run_timers()`) or `"real"`.
- `errors` (`Literal["collect", "default"]`, default `"collect"`): `"collect"` (background errors are
  re-raised from `settle()`) or `"default"` (production policy: log and continue).
- `strict` (`bool`, default `True`): on exit, fail if any event was dropped or a node panicked.

**Returns**

A [`Session`](#the-session-object) context manager.

**Raises**

- `RuntimeError`: a session is already active (on enter).
- `ValueError`: invalid `clock`/`errors`.

### The `Session` object

```py
class Session:
    clock: Literal["virtual", "real"]
    errors: Literal["collect", "default"]
    strict: bool
    exit_codes: list[int]
    def __init__(self, clock="virtual", errors="collect", strict=True) -> None
    def __enter__(self) -> Session
    def __exit__(self, exc_type, exc, tb) -> Literal[False]
```

The context manager returned by `session()`. On exit it settles and fails if background errors were
collected, or (with `strict`) if events were dropped or a node panicked. `clock`, `errors` and `strict`
hold the options; `exit_codes` lists the exit codes passed to `map2.exit()`. It is filled in when the session
ends.

### `active`

```py
map2.testing.active() -> bool
```

Checks whether a testing session is active.

**Returns**

`True` inside a testing session.

```python
from map2 import testing as t

assert t.active()
```

## Feeding and reading events

### `push`

```py
map2.testing.push(node: Any, events: str | Iterable[Event | str]) -> None
```

Injects raw events into a node, bypassing keyboard layouts. For a Reader or Device the events are
delivered to the nodes linked after it (as if a device produced them); for mappers and writers they are
enqueued as the node's input. Call `settle()` to wait for them.

**Parameters**

- `node` (`Any`): the Reader, Device, mapper or Writer to feed.
- `events` (`str | Iterable[Event | str]`): a notation string or an iterable of `Event`/notation strings.

**Raises**

- `TypeError`: `node` isn't a map2 node, or `events` has the wrong type.
- `ValueError`: invalid event notation.

### `drain`

```py
map2.testing.drain(writer: Any, *, frames: bool = False) -> Events
```

Removes and returns what a Writer has written.

**Parameters**

- `writer` (`Any`): a Writer created in this session.
- `frames` (`bool`, default `False`): include `SYN_REPORT` events, shown as `|`.

**Returns**

The events, as [`Events`](#events).

**Raises**

- `TypeError`: `writer` isn't a `map2.Writer`.

### `peek`

```py
map2.testing.peek(writer: Any, *, frames: bool = False) -> Events
```

Like `drain()` without consuming the events.

**Parameters**

- `writer` (`Any`): a Writer created in this session.
- `frames` (`bool`, default `False`): include `SYN_REPORT` events, shown as `|`.

**Returns**

The events, as [`Events`](#events).

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")

t.push(reader, "+a -a")
t.settle()
assert t.peek(writer) == "+b -b"
assert t.drain(writer) == "+b -b"
assert t.drain(writer) == ""
```

### `settle`

```py
map2.testing.settle(timeout: float = 5000) -> None
```

Blocks until every event pushed or sent so far has been processed, including callbacks and
everything they send. It doesn't run timers. Use `advance()` or `run_timers()` for those.

**Parameters**

- `timeout` (`float`, default `5000`): how many milliseconds to wait at most.

**Raises**

- `Exception`: the first background error (e.g. the exception a callback raised), re-raised as-is
  with a note saying where it happened; all collected errors (that one first) are in its `errors`
  attribute.
- `CallbackError`: the first background error wasn't a Python exception.
- `SettleTimeout`: map2 was still busy after `timeout` milliseconds.
- `RuntimeError`: called in a callback or on a map2 thread.

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

def broken(key, state):
    if state == "down":
        raise RuntimeError("oops")

mapper.map("x", broken)
t.push(reader, "+x -x")
try:
    t.settle()
except RuntimeError as e:
    print("callback failed:", e)   # callback failed: oops
```

## Virtual time

### `advance`

```py
map2.testing.advance(ms: float, *, timeout: float = 5000) -> None
```

Advances the virtual clock, firing due timers in time order and settling after each one.

**Parameters**

- `ms` (`float`): milliseconds to advance by.
- `timeout` (`float`, default `5000`): how many (real) milliseconds each settling may take at most.

**Raises**

- `RuntimeError`: the session doesn't use the virtual clock.
- `ValueError`: `ms` is negative.
- `Exception`: like `settle()`.

### `run_timers`

```py
map2.testing.run_timers(*, timeout: float = 5000) -> None
```

Advances the virtual clock until no timers are pending.

**Parameters**

- `timeout` (`float`, default `5000`): how many (real) milliseconds each settling may take at most.

**Raises**

- `RuntimeError`: the session doesn't use the virtual clock, or timers keep rescheduling themselves.
- `Exception`: like `settle()`.

```python
import map2
from map2 import testing as t

reader, space, writer = map2.Reader(), map2.ModifierMapper("space"), map2.Writer()
map2.link([reader, space, writer])

t.push(reader, "space")  # a tap: the release is due 50 ms later
t.settle()
before = t.now_ms()
t.run_timers()
assert t.drain(writer) == "+space -space"
print(t.now_ms() - before)  # 50.0
```

### `now_ms`

```py
map2.testing.now_ms() -> float
```

Reads the virtual clock.

**Returns**

Milliseconds of virtual time since the session started.

### `pending_timers`

```py
map2.testing.pending_timers() -> list[float]
```

Lists when the pending timers are due.

**Returns**

The due times in virtual milliseconds, sorted.

```python
import map2
from map2 import testing as t

reader, chords, writer = map2.Reader(), map2.ChordMapper(), map2.Writer()
map2.link([reader, chords, writer])
chords.map(["j", "k"], "{esc}")

t.push(reader, "+j")      # held back: it might start a chord
t.settle()
print(t.pending_timers())  # the chord timeout
t.advance(100)             # the timeout passes: j is emitted
t.push(reader, "-j")
t.settle()
assert t.drain(writer) == "+j -j"
```

## Building events

### `ev`

```py
map2.testing.ev(spec: str) -> Events
```

Parses the [event notation](#event-notation).

**Parameters**

- `spec` (`str`): the events, e.g. `"+left_ctrl a -left_ctrl"`.

**Returns**

The events, as [`Events`](#events).

**Raises**

- `ValueError`: unknown key name, invalid virtual name or malformed item.

### `tap`

```py
map2.testing.tap(*keys: str) -> Events
```

Builds taps: `tap("a", "b") == ev("+a -a +b -b")`.

**Parameters**

- `*keys` (`str`): the keys to tap, in order.

**Returns**

The events, as [`Events`](#events).

### `hold`

```py
map2.testing.hold(key: str, inner: str | Iterable[Event] = "") -> Events
```

Builds a held key: `hold("left_ctrl", tap("a")) == ev("+left_ctrl +a -a -left_ctrl")`.

**Parameters**

- `key` (`str`): the key to hold.
- `inner` (`str | Iterable[Event]`, default `""`): what happens while it is held: a notation string or an
  iterable of `Event`.

**Returns**

The events, as [`Events`](#events).

```python
from map2 import testing as t

assert t.tap("a", "b") == "+a -a +b -b"
assert t.hold("left_ctrl", t.tap("a")) == t.ev("+left_ctrl +a -a -left_ctrl")
```

### `Event`

```py
class Event:
    def __new__(cls, spec: str) -> Event
    def __new__(cls, *, type: int, code: int, value: int) -> Event
    type: int    # read-only
    code: int    # read-only
    value: int   # read-only
    name: str    # read-only
```

A single input event, from one notation item (`Event("+a")`) or from numbers. Compares equal to another
Event with the same type/code/value, or to a string in the event notation describing exactly this event
(e.g. `"+a"`). Timestamps are ignored. Hashable.

**Attributes**

- `type`: the evdev event type number (e.g. 1 for `EV_KEY`).
- `code`: the evdev event code number (e.g. 30 for `KEY_A`).
- `value`: the event value (keys: 0 up, 1 down, 2 repeat).
- `name`: the evdev code name, e.g. `"KEY_A"`.

**Raises**

- `ValueError`: `spec` is invalid notation or describes more than one event (`"a"` is two: down and up).
- `TypeError`: neither a notation string nor all of `type`, `code` and `value` given.

```python
from map2 import testing as t

e = t.Event("+a")
assert (e.type, e.code, e.value, e.name) == (1, 30, 1, "KEY_A")
assert e == t.Event(type=1, code=30, value=1)
```

### `Events`

```py
class Events(list[Event]): ...
```

A list of `Event` that compares equal to a notation string (`Events(...) == "+a -a"`). `+` concatenates
it with a notation string or another iterable of events. Not hashable.

```python
from map2 import testing as t

assert t.ev("+a") + "-a" == "+a -a"
```

## Fake devices

### `add_device`

```py
map2.testing.add_device(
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
) -> FakeDevice
```

Plugs a fake input device into the session's device hub. Readers, Watchers and `map2.Device` created in
the session see it like a real device (filters, grabs, hotplug callbacks, synthetic releases on unplug).

**Parameters**

- `name` (`str`, default `"map2 fake device"`): the device name.
- `path` (`str | None`, default `None`): the device node path. `None` picks one, e.g.
  `/dev/input/event1000`.
- `kind` (`str | Sequence[str] | None`, default `None`): one or more device kinds (`"mouse"`, `"joystick"`,
  ...), which set the `ID_INPUT_*` udev properties. `None` is a keyboard.
- `vendor` (`int`, default `0`): USB/Bluetooth vendor id.
- `product` (`int`, default `0`): product id.
- `bustype` (`int`, default `3`): bus type (3 = USB, 5 = Bluetooth).
- `phys` (`str | None`, default `None`): physical location.
- `uniq` (`str | None`, default `None`): unique identifier.
- `properties` (`Mapping[str, str] | None`, default `None`): extra udev properties, or ones to override.
- `open_errno` (`int | None`, default `None`): makes opening the device fail with this OS error, e.g.
  `errno.EACCES`.

**Returns**

The [`FakeDevice`](#fakedevice).

**Raises**

- `RuntimeError`: no testing session is active.
- `TypeError`: `kind` isn't a `str` or a list of `str`.

```python
import errno
import re
import map2
from map2 import testing as t

t.add_device("Locked Keyboard", open_errno=errno.EACCES)
try:
    map2.Reader(filter=re.compile("Locked Keyboard"))
except map2.DevicePermissionError:
    print("no access")
```

### `devices`

```py
map2.testing.devices() -> list[FakeDevice]
```

Lists the fake devices currently plugged in.

**Returns**

The devices, as a list of [`FakeDevice`](#fakedevice).

```python
from map2 import testing as t

t.add_device("Test Mouse", kind="mouse")
assert "Test Mouse" in [device.name for device in t.devices()]
```

### `FakeDevice`

A fake input device plugged into the session's in-memory device hub, returned by `add_device()`.

| Property | Type | Description |
| --- | --- | --- |
| `path` | `str` | Device node path (`/dev/input/event1000`, or the `path` given to `add_device()`). |
| `sys_path` | `str` | sysfs path (identity of the device connection). |
| `name` | `str \| None` | The device name. |
| `info` | `DeviceInfo` | The [`map2.DeviceInfo`](/map2/reference/device/#deviceinfo) readers see for this device. |
| `pressed_keys` | `frozenset[str]` | Keys the device reports as held (canonical names, e.g. `frozenset({"left_ctrl", "a"})`). |
| `grabbed` | `bool` | Whether some reader holds an exclusive grab. |
| `open_handles` | `int` | Number of open handles (readers/devices reading it). |
| `connected` | `bool` | `False` once unplugged. |

#### `write`

```py
write(events: str | Iterable[Event | str], *, frame: bool = True) -> None
```

Emits events from the device.

**Parameters**

- `events` (`str | Iterable[Event | str]`): a notation string or an iterable of `Event`/notation
  strings.
- `frame` (`bool`, default `True`): if the input has no explicit `|`, end the frame after every
  event with a `SYN_REPORT`, like a keyboard reporting one key at a time.

**Raises**

- `RuntimeError`: the device was unplugged.
- `ValueError`: invalid notation.

#### `unplug`

```py
unplug() -> None
```

Unplugs the device: watchers get a removal, readers see the device vanish (and send releases for the
keys they forwarded). Calling it again does nothing.

```python
import map2
from map2 import testing as t

pad = t.add_device("Test Pad", kind="joystick")
reader = map2.Reader(filter={"name": "Test Pad"})
writer = map2.Writer()
reader.link_to(writer)

pad.write("+btn_south")
t.settle()
pad.unplug()               # the reader releases what it forwarded
t.settle()
assert t.drain(writer) == "+btn_south -btn_south"
```

## Fake windows

### `focus`

```py
map2.testing.focus(cls: str, title: str = "", instance: str = "") -> None
```

Makes a fake window the active one, which calls the `"focus"` callbacks of every
[`map2.Window`](/map2/reference/window/) created in the session.

**Parameters**

- `cls` (`str`): the window class, passed on as `class`.
- `title` (`str`, default `""`): the window title.
- `instance` (`str`, default `""`): the instance name.

**Raises**

- `RuntimeError`: no testing session is active.

### `blur`

```py
map2.testing.blur() -> None
```

No window is focused any more: `"blur"` callbacks get the previously focused window.

**Raises**

- `RuntimeError`: no testing session is active.

```python
import map2
from map2 import testing as t

seen = []
window = map2.Window()
window.on("focus", lambda info: seen.append(info["class"]))

window.on("blur", lambda info: seen.append("none"))
t.focus("firefox", title="Mozilla Firefox")
t.blur()
t.settle()
assert seen == ["firefox", "none"]
```

## Diagnostics

### `stats`

```py
map2.testing.stats() -> dict[str, dict[str, int]]
```

Reads the counters of every live node.

**Returns**

`{name: {"received", "dropped", "queued", "panics"}}`.

```python
import map2
from map2 import testing as t

reader, writer = map2.Reader(), map2.Writer(name="out")
reader.link_to(writer)
t.push(reader, "a")
t.settle()
print(t.stats()["out"])   # {'received': ..., 'dropped': 0, 'queued': 0, 'panics': 0}
```

### `capture_trace`

```py
map2.testing.capture_trace(
    *,
    nodes: str | Node | Iterable[str | Node] | None = None,
) -> capture_trace
```

Turns on [`map2.trace()`](/map2/reference/map2/#trace) for a `with` block and collects
the trace lines. Lines are logged asynchronously; they are all in the list once `settle()` returns. On exit the
previous trace state is restored. The lines also reach the `"map2.trace"` logger's ancestors, so pytest's
`caplog` sees them too.

**Parameters**

- `nodes` (`str | Node | Iterable[str | Node] | None`, default `None`): only trace these nodes, as for
  `map2.trace()`. `None` traces every node.

**Returns**

A context manager. `with` gives the list of lines, which is also its `lines` attribute.

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(name="nav"), map2.Writer(name="out")
map2.link([reader, mapper, writer])
mapper.map("a", "b")

with t.capture_trace() as lines:
    t.push(reader, "+a")
    t.settle()

assert '[Mapper \'nav\'] +a => +b  (mapping "a": hold b)' in lines
assert "[Writer 'out'] +b" in lines
```

## Exceptions

### `CallbackError`

```py
class CallbackError(Exception)
```

A background error that isn't a Python exception (e.g. an internal failure in a node task). Raised by
`settle()`/`advance()`/`run_timers()`. Python exceptions raised by callbacks are re-raised as themselves,
and so are the errors for invalid callback return values (`TypeError` for an unsupported type,
`map2.ParseError` for an unparsable key sequence).

### `SettleTimeout`

```py
class SettleTimeout(map2.Timeout)
```

`settle()` timed out because map2 was still busy, for example because a callback is blocked.
