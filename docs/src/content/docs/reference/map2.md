---
title: map2 (module)
description: Module-level functions, the Session context manager, type aliases, the command line and environment variables.
sidebar:
  order: 2
---

These functions work on the whole script: they link nodes, wait for a signal, shut down and handle
background errors. The node classes have their own pages. See
[How it works](/map2/getting-started/how-it-works/) for the overall model.

```python
import map2

# the default XKB layout for nodes created afterwards
map2.default(layout="us")

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)

# reader -> mapper -> writer
map2.link([reader, mapper, writer])

mapper.map("capslock", "{esc}")

# run until Ctrl+C / SIGTERM / SIGHUP; cleanup happens automatically
map2.wait()
```

## Functions

### `default`

```py
map2.default(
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
) -> None
```

Sets process-wide defaults. Only the options you pass change; each call can set any mix of them.
Settings that belong to one node (a chord window, a grab timeout, ...) are constructor arguments of
that node instead.

**Keyboard layout parameters**

These apply to nodes created afterwards without explicit layout options; nodes that already exist keep their
layout. If you never set them, nodes use the `XKB_DEFAULT_MODEL`/`_LAYOUT`/`_VARIANT`/`_OPTIONS` environment
variables, or `us`.

- `model` (`str`): XKB model, e.g. `"pc105"`.
- `layout` (`str`): XKB layout, e.g. `"us"` or `"de"`.
- `variant` (`str | None`): XKB variant, e.g. `"dvorak"`, or `None` for no variant. Setting another
  `layout` without a variant clears it.
- `options` (`str | None`): XKB options, e.g. `"caps:escape"`, or `None` for no options.

**Loop limit parameters**

These apply right away to every node. See [Cycles](/map2/guides/routing/#cycles).

- `max_hops` (`int | None`, initially `64`): how many nodes an event may go through, at least 1. `None`
  restores 64. An event over the limit is dropped and reported as
  [`map2.LoopError`](/map2/reference/errors/#looperror); keys sent by a callback count as continuing
  the key that called it.
- `max_loop_events` (`int | None`, initially `1000`): how many events that went around a loop (through more
  than 8 nodes) one node accepts per burst, at least 1. `None` turns the limit off. A loop that fans out is
  cut by this long before the hop limit. The rest of the burst is dropped and reported as
  [`map2.LoopError`](/map2/reference/errors/#looperror). A burst ends after 500 ms without looping events.

**Timeout parameters**

These are in milliseconds, greater than 0, and apply right away. `None` restores the initial value.

- `async_timeout` (`float | None`, initially `5000`): how long a node waits for an `async def` callback before
  cancelling it. See [`async def` callbacks](/map2/guides/callbacks/#async-def-callbacks).
- `slow_callback` (`float | None`, initially `2000`): how long any callback may run before it is reported as
  slow, once per call. The callback keeps running; the report only tells you its node is stuck behind it. See
  [Slow work and `async`](/map2/guides/callbacks/#slow-work-and-async).
- `shutdown_timeout` (`float | None`, initially `1000`): the upper bound of a shutdown that isn't given a
  `timeout`: at interpreter exit, after [`exit()`](#exit), and for [`shutdown()`](#shutdown) and
  [`session()`](#session) without one.

**Raises**

- `TypeError`: unknown keyword argument or a value of the wrong type.
- `ValueError`: the resulting layout doesn't exist (checked right away), `max_hops` or
  `max_loop_events` is below 1, or a timeout isn't a finite number greater than 0.
  Nothing is changed then.

```python
import map2

map2.default(layout="de")
# nodes created from now on type and parse keys with the German layout
mapper = map2.Mapper()

map2.default(max_hops=16)   # cut loops after 16 nodes
map2.default(max_loop_events=200)   # a node takes at most 200 looping events per burst

# a script whose async callbacks call a slow web API, and that releases a lot on exit
map2.default(async_timeout=15_000, slow_callback=5000, shutdown_timeout=3000)
```

### `link`

```py
map2.link(chain: Sequence[Node]) -> None
```

Links nodes in order: `link([a, b, c])` is `a.link_to(b)`, then `b.link_to(c)`. Fewer than 2 nodes do
nothing. The chain may close a loop (`link([a, b, a])`). See [Routing](/map2/guides/routing/) and
[Cycles](/map2/guides/routing/#cycles).

**Parameters**

- `chain` (`Sequence[Node]`): the nodes to link. The first must be a source
  ([Reader](/map2/reference/reader/), [Device](/map2/reference/device/) or a mapper), the last a destination
  (a mapper or a [Writer](/map2/reference/writer/)), and the ones in between mappers.

**Raises**

- `TypeError`: a node can't be used at its position.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
first, second = map2.Mapper(), map2.Mapper()
writer = map2.Writer(clone_from=reader)

map2.link([reader, first, second, writer])
```

### `unlink`

```py
map2.unlink(chain: Sequence[Node]) -> None
```

Undoes [`link`](#link): calls `a.unlink_to(b)` for each consecutive pair.

**Parameters**

- `chain` (`Sequence[Node]`): the nodes to unlink, in the same form as for `link`.

**Raises**

- `TypeError`: a node can't be used at its position.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

# take the mapper out again
map2.unlink([reader, mapper, writer])
```

### `list_devices`

```py
map2.list_devices(filter: DeviceFilter | None = None) -> list[DeviceInfo]
```

Lists the input devices present right now, without opening them. Also described on the
[Device](/map2/reference/device/#list_devices) page.

**Parameters**

- `filter` (`DeviceFilter | None`, default `None`): same forms as
  [`Reader(filter=...)`](/map2/reference/reader/#filter). `None` lists every device.

**Returns**

The matching devices as [DeviceInfo](/map2/reference/device/#deviceinfo) objects.

**Raises**

- `TypeError`: invalid filter or unknown keyword argument (there are no `name=`/`kind=`/`vendor=`/
  `product=`/`path=` shortcuts; use `filter`).
- `ValueError`: unknown device `kind` in a dict filter.
- `BackendUnavailable`: input devices can't be listed.

```python
import map2

for info in map2.list_devices({"kind": "keyboard"}):
    print(info.path, info.name)
```

### `wait`

```py
map2.wait(
    *,
    signals: Sequence[str] | None = None,
    timeout: float | None = None,
    raise_errors: bool = False,
) -> str | None
```

Blocks until one of `signals` arrives, [`map2.exit()`](#exit) is called from a callback, or
`timeout` milliseconds pass. Code after `wait()` runs normally; cleanup (see [`shutdown`](#shutdown))
happens when the script ends. Inside `map2.testing.session()` it returns `None` immediately.

**Parameters**

- `signals` (`Sequence[str] | None`, default `None`): signal names to wait for. `None` means `("SIGINT",
  "SIGTERM", "SIGHUP")`. Their handlers are replaced while waiting (main thread only) and restored
  afterwards.
- `timeout` (`float | None`, default `None`): milliseconds to wait, or `None` for no limit.
- `raise_errors` (`bool`, default `False`): re-raise the first error raised by a callback in the background
  (the others are in its `errors` attribute). See [Handling errors](/map2/guides/errors/).

**Returns**

The signal name (e.g. `"SIGINT"`), or `None` on timeout.

**Raises**

- `SystemExit`: after `map2.exit(code)` from a callback (map2 is shut down first).
- `ValueError`: unknown signal name.
- `RuntimeError`: called in a callback or on a map2 thread.
- `BaseException`: with `raise_errors=True`, the first unhandled background exception.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer(clone_from=reader)])

sig = map2.wait(signals=["SIGINT", "SIGUSR1"], raise_errors=True)
print("stopped by", sig)
```

### `exit`

```py
map2.exit(code: int | None = None) -> None
```

Exits the script cleanly. From the main thread, shuts down and raises `SystemExit(code)`; from a callback,
makes `wait()` (or the main thread) do that. Inside `map2.testing.session()` the exit is only recorded.

Calling `exit()` again while an exit is already pending does nothing: the first `code` wins, and only
one `SystemExit` is raised.

**Parameters**

- `code` (`int | None`, default `None`): the exit status. `None` means 0.

**Raises**

- `SystemExit`: when called from the main thread.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer(clone_from=reader)])

# ctrl+alt+q stops the script with exit status 0
mapper.map("^!q", lambda: map2.exit())
map2.wait()
```

### `shutdown`

```py
map2.shutdown(timeout: float | None = None) -> None
```

Releases every key map2 pressed, ungrabs all devices and destroys all virtual devices. Runs the
[`on_shutdown`](#on_shutdown) hooks, closes every Reader (held keys are released through the
graph), waits for the mappers, then closes every Writer. Finally every existing node is closed:
Readers, Watchers and Writers report `closed` and the mappers raise `NodeClosed` from `send()`, `press()` and
the other methods that feed or drive them (configuring them with `map()` still works). Nodes created
afterwards are open. Calling it again does nothing. It runs by itself when the script ends, so you
rarely need it. See [Running and stopping](/map2/guides/shutdown/).

If a callback or another thread has started a shutdown that is still running, `shutdown()` first waits for it,
within the same `timeout`, and returns without closing anything if that runs out. A hook that waits for a thread
which calls `shutdown()` is therefore held up for that call's whole `timeout`, with the devices still grabbed.

The end of the script waits longer, since it would cut the other shutdown off: at least until half a second after
that one's own `timeout`, which counts again from the start of each hook. If that isn't enough either, it logs a
warning and the script ends. The same happens if other shutdowns keep starting past the script's own
`shutdown_timeout`.

**Parameters**

- `timeout` (`float | None`, default `None`): upper bound in milliseconds for the whole sequence. `None`
  uses [`map2.default(shutdown_timeout=...)`](#default), 1000 unless changed; the shutdowns map2 runs
  on its own (at interpreter exit, after `exit()`) use that too. `on_shutdown` hooks aren't interrupted:
  they take the time they need.

Release the devices before the script does something else:

```python
import map2

writer = map2.Writer()
writer.send("{mute}")
map2.shutdown()        # the virtual device is gone, the script goes on
print(writer.closed)   # True
```

### `on_shutdown`

```py
map2.on_shutdown(callback: F) -> F
```

Registers `callback` to run at the start of the next shutdown, while devices are still grabbed and
writers alive (it may still send keys).

Each hook runs once, at the first shutdown after it was registered, in registration order. A later
shutdown (`map2.shutdown()` after `with map2.session():`, then interpreter exit) doesn't run it again;
register it again to run it again. Hooks registered inside a
[`map2.testing.session()`](/map2/reference/testing/) are dropped when that session ends.

**Parameters**

- `callback` (`Callable[[], object]`): called without arguments. Errors it raises are reported like other background errors.

**Returns**

`callback`, so `on_shutdown` can be used as a decorator.

**Raises**

- `TypeError`: `callback` is not callable, or is an `async` function.

```python
import map2

@map2.on_shutdown
def bye():
    print("map2 stopping")
```

### `session`

```py
map2.session(*, timeout: float | None = None) -> Session
```

Shuts map2 down (see [`shutdown`](#shutdown)) when a `with map2.session():` block ends, whatever
the cause.

**Parameters**

- `timeout` (`float | None`, default `None`): passed to `shutdown()`. `None` uses the `shutdown_timeout`
  default.

**Returns**

A [`Session`](#the-session-object) context manager.

```python
import map2

with map2.session():
    reader = map2.Reader(filter={"kind": "keyboard"})
    mapper = map2.Mapper()
    map2.link([reader, mapper, map2.Writer(clone_from=reader)])
    map2.wait()
# here: keys released, devices ungrabbed, virtual devices removed
```

### `on_error`

```py
map2.on_error(handler: ErrorHandler | None) -> ErrorHandler | None
```

Installs a handler for errors raised in background callbacks: mapping callbacks, hotplug and window
callbacks, device filters and `on_shutdown` hooks.

If the handler returns normally the error is considered handled; if it raises, that exception is logged
and kept for `map2.wait(raise_errors=True)`. See [Handling errors](/map2/guides/errors/).

**Parameters**

- `handler` (`ErrorHandler | None`): called as `handler(exc, ctx)`, where `ctx` is a dict with `context` (a
  description) and, depending on the source, `node`, `key`, `state`. `None` restores the default, which logs
  the traceback through the `logging` logger `"map2"`.

**Returns**

The previous handler, or `None`.

**Raises**

- `TypeError`: `handler` is neither callable nor `None`, or is an `async` function.

```python
import map2

def report(exc, ctx):
    print("callback failed:", ctx["context"], exc)

map2.on_error(report)
```

### `reset_all`

```py
map2.reset_all(timeout: float = 1000) -> None
```

Calls [`reset()`](/map2/reference/mapper/#reset) on every live node (mappers
first, writers last) and waits for them. In a callback the resets are queued in order and the call returns
at once.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most.

**Raises**

- `Timeout`: some node didn't finish within `timeout` milliseconds.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer(clone_from=reader)])

# ctrl+alt+r: panic button, release everything map2 holds
def panic():
    map2.reset_all()

mapper.map("^!r", panic)
map2.wait()
```

### `trace`

```py
map2.trace(
    enabled: bool = True,
    *,
    nodes: str | Node | Iterable[str | Node] | None = None,
) -> None
```

Turns the debug trace on or off. While it is on, every node logs one line per event: what it got,
what it sent on and why. Events are written in the
[`map2.testing` notation](/map2/guides/testing/#event-notation):

```text
[Reader 'kbd' <- My Keyboard (/dev/input/event3)] +a
[Mapper 'nav'] +a => +b  (mapping "a": hold b)
[Writer 'out'] +b
```

The lines go to the `logging` logger `"map2.trace"` at DEBUG level. Turning the trace on sets that
logger's level to DEBUG and, if no logging handler is configured (`logging.basicConfig()`, pytest),
adds one that prints the lines to stderr. The environment variable `MAP2_TRACE` turns it on when map2
is imported: `1` (or `all`) for every node, or comma-separated node names. Lines of one node are in
order; across nodes the order is best effort. Off, it costs one flag check per event. See
[Tracing events](/map2/troubleshooting/#tracing-events) for how to read the lines, and
[`capture_trace()`](/map2/reference/testing/#capture_trace) to collect them in tests.

**Parameters**

- `enabled` (`bool`, default `True`): turn the trace on or off.
- `nodes` (`str | Node | Iterable[str | Node] | None`, default `None`): only trace these nodes, given as
  nodes or node names (a reader's lines also match the device name). `None` traces every node.

**Raises**

- `TypeError`: `nodes` contains something that is neither a `str` nor a node.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper(name="nav")
map2.link([reader, mapper, map2.Writer(clone_from=reader)])
mapper.map("capslock", "{esc}")

# only the mapper: what does it do with each key?
map2.trace(nodes=[mapper])
map2.wait()
```

## The `Session` object

```py
class Session:
    def __enter__(self) -> Session
    def __exit__(self, exc_type, exc, tb, /) -> Literal[False]
```

The context manager returned by [`map2.session()`](#session). Leaving the block runs
`shutdown()`, whatever the cause (normal end, exception, `SystemExit`). `__exit__` never suppresses the
exception. Create it with `map2.session()`, not directly.

## Type aliases

The stubs define aliases for type annotations. They don't exist at runtime, so import them under
`if TYPE_CHECKING:`:

```python
from typing import TYPE_CHECKING

import map2

if TYPE_CHECKING:
    from map2 import KeyCallback, KeyState

def on_key(key: str, state: "KeyState") -> str | None:
    return "x" if state == "down" else None

handler: "KeyCallback" = on_key
mapper = map2.Mapper()
mapper.map("a", handler)
```

| Alias | Definition |
| --- | --- |
| `KeyState` | `Literal["down", "repeat", "up"]`: the state passed to key callbacks. |
| `KeyCallback` | `Callable[..., str \| bool \| None]`: a callback mapped to a key, chord or hotstring, or a fallback handler, see [Callbacks](/map2/guides/callbacks/). |
| `AxisCallback` | `Callable[..., str \| bool \| None]`: a relative/absolute axis handler `handler(axis, value)`, e.g. `("rel_x", 5)`. |
| `DeviceKind` | `Literal["keyboard", "key", "mouse", "touchpad", "touchscreen", "tablet", "tablet_pad", "joystick", "pointingstick", "trackball", "switch", "accelerometer"]`, derived from the udev `ID_INPUT_*` properties. |
| `StrMatcher` | `str \| re.Pattern[str]`: an exact string or a compiled regex (matched with `re.search`). |
| `DeviceMatcher` | `TypedDict` with the optional keys `path`, `name`, `phys`, `uniq` (`StrMatcher`), `vendor`, `product`, `bustype` (`int`), `kind` (`DeviceKind`), `properties` (`Mapping[str, StrMatcher]`). Every given key must match; an empty dict raises `TypeError`. |
| `DeviceFilter` | `str`, `re.Pattern`, `DeviceMatcher`, `Callable[[DeviceInfo], object]`, or a list/tuple of those, see [`Reader(filter=...)`](/map2/reference/reader/#filter) and [Choosing devices](/map2/guides/devices/#filter). |
| `AbsSpec` | `TypedDict` with the optional `int` keys `value`, `min`, `max`, `fuzz`, `flat`, `resolution` (each defaults to 0): the range of one absolute axis. |
| `Capabilities` | `TypedDict` with the optional keys `keys`, `buttons`, `rel` (`bool`) and `abs` (`bool \| Mapping[str, bool \| AbsSpec]`), see [`Writer(capabilities=...)`](/map2/reference/writer/#capabilities). |
| `DeviceCapabilities` | `TypedDict` with `keys`, `rel`, `abs`, `sw` (each `list[str]`): `DeviceInfo.capabilities`. |
| `WindowInfo` | `TypedDict` with `class`, `instance`, `title` (each `str`): passed to [`Window.on`](/map2/reference/window/) callbacks. |
| `ActiveKey` | `TypedDict`: one entry of [`NodeState.active`](/map2/reference/node-state/#activekey). |
| `ErrorHandler` | `Callable[[BaseException, dict[str, Any]], object]`: `handler(exc, ctx)` for [`on_error`](#on_error). |
| `AnyMapper` | `Mapper \| ModifierMapper \| ChordMapper \| TextMapper` |
| `SourceNode` | `Reader \| Device \| AnyMapper`: nodes that produce events (can be linked *from*). |
| `DestinationNode` | `AnyMapper \| Writer`: nodes that receive events (can be linked *to*). |
| `Node` | `Reader \| Device \| AnyMapper \| Writer` |

## `__version__`

- Type: `str`

The installed version of map2:

```python
import map2

print(map2.__version__)
```

## Command line

`python -m map2` has two helpers for finding devices and keys:

| Command | What it does |
| --- | --- |
| `python -m map2 devices` | lists every input device with its path, name, kinds and `vendor:product` id |
| `python -m map2 monitor [FILTER]` | prints key names and movement, without grabbing the device |
| `python -m map2 --version` | prints the map2 version |

`FILTER` is a device path, a regex searched in the device name, or `key=value` pairs separated by commas. The
keys are those of a [dict filter](/map2/reference/reader/#filter), except `properties`; `name` is a regex.
Without a filter, `monitor` reads all keyboards.

```bash
python -m map2 monitor                                # all keyboards
python -m map2 monitor /dev/input/event5              # one device
python -m map2 monitor "Logitech"                     # name contains Logitech
python -m map2 monitor kind=mouse,vendor=0x046d       # both must match
```

See [Finding key names](/map2/guides/keys-and-sequences/#finding-key-names) for the output.

## Environment variables

| Variable | Effect |
| --- | --- |
| `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_MODEL`, `XKB_DEFAULT_VARIANT`, `XKB_DEFAULT_OPTIONS` | the keyboard layout when neither the node nor [`map2.default()`](#default) sets one |
| `MAP2_TRACE` | turns on [`trace()`](#trace) at import: `1` for every node, or a list of node names such as `nav,out` |

[`map2.Window`](/map2/guides/windows/#supported-desktops) also reads your desktop session's variables to find
out where it runs.
