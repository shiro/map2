---
title: map2.testing
description: Deterministic test utilities, in-memory devices, a virtual clock and event helpers.
sidebar:
  order: 15
---

`map2.testing` runs map2 scripts without hardware. Inside `with map2.testing.session():` every Reader,
Writer, Device and Watcher uses in-memory backends (no devices are opened or grabbed, no uinput devices
are created), time is virtual, and errors raised in the background (callbacks, timers, device tasks) are
collected and re-raised from [`settle()`](#settletimeout5000)/[`advance()`](#advancems--timeout5000).
`settle()` also waits for coroutines of `async def` callbacks (their `asyncio.sleep` is real time). Untracked
concurrency (threads or asyncio tasks started by your code) is not covered by `settle()`. See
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

Key names are map2's own key names, as reported by `pressed_keys` (`left_ctrl`, `btn_left`): case-insensitive, `_` and `-` interchangeable, same aliases as in key sequences. Events print with the canonical names.

## Sessions

### `session(*, clock="virtual", errors="collect", strict=True)`

```py
def session(
    *,
    clock: Literal["virtual", "real"] = "virtual",
    errors: Literal["collect", "default"] = "collect",
    strict: bool = True,
) -> Session
```

Starts a testing session; use it as a context manager.

- `clock`: `"virtual"` (timers only fire via `advance()`/`run_timers()`) or `"real"`.
- `errors`: `"collect"` (background errors are re-raised from `settle()`) or `"default"` (production
  policy: log and continue).
- `strict`: on exit, fail if any event was dropped or a node panicked.

Raises:

- `RuntimeError`: a session is already active (on enter).
- `ValueError`: invalid `clock`/`errors`.

### `Session`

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

### `active()`

Returns whether a testing session is active.

```python
from map2 import testing as t

assert t.active()
```

## Feeding and reading events

### `push(node, events)`

Injects raw events into a node, bypassing keyboard layouts. For a Reader or Device the events are
delivered to the nodes linked after it (as if a device produced them); for mappers and writers they are
enqueued as the node's input. Call `settle()` to wait for them.

- `events`: a notation string or an iterable of `Event`/notation strings.

Raises:

- `TypeError`: `node` isn't a map2 node, or `events` has the wrong type.
- `ValueError`: invalid event notation.

### `drain(writer, *, frames=False)`

Removes and returns what a Writer created in this session has written, as [`Events`](#events).
`SYN_REPORT` events are omitted unless `frames=True` (then they show as `|`).

Raises:

- `TypeError`: `writer` isn't a `map2.Writer`.

### `peek(writer, *, frames=False)`

Like `drain()` without consuming the events.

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

### `settle(timeout=5000)`

Blocks until every event pushed or sent so far has been fully processed, including transitive effects
and Python callbacks, but not work parked on the virtual clock (use `advance()`/`run_timers()` for that).

Raises:

- `Exception`: the first background error (e.g. the exception a callback raised), re-raised as-is with a
  note saying where it happened; all collected errors (that one first) are in its `errors` attribute.
- `CallbackError`: the first background error wasn't a Python exception.
- `SettleTimeout`: quiescence wasn't reached within `timeout` milliseconds.
- `RuntimeError`: called from inside a map2 callback.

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

### `advance(ms, *, timeout=5000)`

Advances the virtual clock by `ms` milliseconds, firing due timers in time order and settling after each
one.

Raises:

- `RuntimeError`: the session doesn't use the virtual clock.
- `ValueError`: `ms` is negative.
- `Exception`: like `settle()`.

### `run_timers(*, timeout=5000)`

Advances the virtual clock until no timers are pending.

Raises:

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

### `now_ms()`

Milliseconds of virtual time since the session started.

### `pending_timers()`

Due times (virtual ms) of the pending timers, sorted.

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

### `ev(spec)`

Parses the [event notation](#event-notation) into [`Events`](#events), e.g. `ev("+left_ctrl a -left_ctrl")`.

Raises:

- `ValueError`: unknown key name or malformed item.

### `tap(*keys)`

`tap("a", "b") == ev("+a -a +b -b")`.

### `hold(key, inner="")`

`hold("left_ctrl", tap("a")) == ev("+left_ctrl +a -a -left_ctrl")`. `inner` is a notation string or an
iterable of `Event`.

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

- `type`: the evdev event type number (e.g. 1 for `EV_KEY`).
- `code`: the evdev event code number (e.g. 30 for `KEY_A`).
- `value`: the event value (keys: 0 up, 1 down, 2 repeat).
- `name`: the evdev code name, e.g. `"KEY_A"`.

Raises:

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

### `add_device(name="map2 fake device", *, path=None, kind=None, vendor=0, product=0, bustype=3, phys=None, uniq=None, properties=None, open_errno=None)`

```py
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
) -> FakeDevice
```

Plugs a fake input device into the session's device hub. Readers, Watchers and `map2.Device` created in
the session see it like a real device (filters, grabs, hotplug callbacks, synthetic releases on unplug).
`kind` sets the `ID_INPUT_*` udev properties (default keyboard; `"mouse"`, `"joystick"`, ...);
`properties` adds/overrides udev properties. `open_errno` makes opening the device fail with that OS
error (e.g. `errno.EACCES`).

Raises:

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

### `devices()`

Returns the fake devices currently plugged in, as a list of `FakeDevice`.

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

#### `write(events, *, frame=True)`

Emits events from the device, in the event notation (or a list of `Event`). With `frame=True` (default)
and no explicit `|` in the input, every event becomes its own frame (event + `SYN_REPORT`), like a
keyboard reporting one key at a time.

Raises:

- `RuntimeError`: the device was unplugged.
- `ValueError`: invalid notation.

#### `unplug()`

Unplugs the device: watchers get a removal, readers see the device vanish (and send synthetic releases for
keys they forwarded). Idempotent.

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

### `focus(cls, title="", instance="")`

Makes a fake window the active one: `"focus"` callbacks of every [`map2.Window`](/map2/reference/window/)
created in the session get `{"class": cls, "title": title, "instance": instance}`.

Raises:

- `RuntimeError`: no testing session is active.

### `blur()`

No window is focused any more: `"blur"` callbacks get the previously focused window.

Raises:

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

### `stats()`

Per-node counters of live nodes: `{name: {"received", "dropped", "queued", "panics"}}`.

```python
import map2
from map2 import testing as t

reader, writer = map2.Reader(), map2.Writer(name="out")
reader.link_to(writer)
t.push(reader, "a")
t.settle()
print(t.stats()["out"])   # {'received': ..., 'dropped': 0, 'queued': 0, 'panics': 0}
```

### `capture_trace(*, nodes=None)`

```py
class capture_trace:
    lines: list[str]
    def __init__(self, *, nodes: str | Node | Iterable[str | Node] | None = None) -> None
    def __enter__(self) -> list[str]
    def __exit__(self, exc_type, exc, tb) -> Literal[False]
```

Context manager: turns on [`map2.trace()`](/map2/reference/map2/#traceenabledtrue--nodesnone) (with
`nodes`) and collects the trace lines into the list it returns. Lines are logged asynchronously; they
are all in the list once `settle()` returns. On exit the previous trace state is restored. The lines
also reach the `"map2.trace"` logger's ancestors, so pytest's `caplog` sees them too.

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

`settle()` did not reach quiescence before its timeout (a callback is blocked, or work is stuck).
