---
title: Errors
description: The map2 exception classes, their builtin bases and attributes, and where each is raised.
sidebar:
  order: 14
---

map2 raises normal Python exceptions at the call that caused them: constructors, `map()`, `link()`,
`send()` and so on check their arguments right away. Every map2 exception derives from `map2.Error` and
also from the matching builtin, so `except ValueError` or `except PermissionError` work too. Wrong
argument types and unknown keyword arguments raise plain `TypeError`. Errors raised by your callbacks in
the background are reported instead (see [`map2.on_error`](/map2/reference/map2/#on_errorhandler) and
[Handling errors](/map2/guides/errors/)).

```python
import map2

try:
    reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
except map2.DevicePermissionError as e:
    print("no access:", e)   # the message says how to fix it
except map2.DeviceError as e:
    print("device problem:", e.errno, e.path)

mapper = map2.Mapper()
try:
    mapper.map("lefmeta", "a")
except map2.ParseError as e:
    print(e.input, e.position, e.hint)   # lefmeta 0 did you mean: left_meta, left, right_meta?
```

## Hierarchy

| Class | Bases |
| --- | --- |
| [`Error`](#error) | `Exception` |
| [`ParseError`](#parseerror) | `Error`, `ValueError` |
| [`DeviceError`](#deviceerror) | `Error`, `OSError` |
| [`DeviceNotFound`](#devicenotfound) | `DeviceError` |
| [`DevicePermissionError`](#devicepermissionerror) | `DeviceError`, `PermissionError` |
| [`DeviceBusy`](#devicebusy) | `DeviceError` |
| [`DeviceDisconnected`](#devicedisconnected) | `DeviceError` |
| [`BackendUnavailable`](#backendunavailable) | `Error`, `RuntimeError` |
| [`NodeClosed`](#nodeclosed) | `Error`, `RuntimeError` |
| [`Timeout`](#timeout) | `Error`, `TimeoutError` |
| [`LoopError`](#looperror) | `Error` |

## `Error`

```py
class Error(Exception)
```

Base class of all map2 errors. Raised directly for failures that fit no subclass, e.g.
[`VirtualWriter.send`](/map2/reference/virtual-writer/#sendval) failing. A callback that runs longer than
[`slow_callback`](/map2/reference/map2/#defaultoptions) is reported as an `Error` too.

## `ParseError`

```py
class ParseError(Error, ValueError):
    input: str | None
    position: int | None
    hint: str | None
    def __init__(self, message: str, input: str | None = None, position: int | None = None, hint: str | None = None) -> None
```

A key, key sequence or other string argument could not be parsed. Raised by everything that takes keys or
key sequences: `map()`/`map_key()`/`nop()` of the mappers, `ModifierMapper(key)`, `ChordMapper.map`,
`TextMapper.map`, `send()`, `send_after()`, `press()`/`release()`/`tap()`, `is_held()`, `is_pressed()`.
See [Keys and key sequences](/map2/guides/keys-and-sequences/).

Attributes:

- `input`: the full string that failed to parse (`None` if unknown).
- `position`: 0-based character offset of the problem, or `None`.
- `hint`: a suggestion such as `"did you mean: left_meta, left_alt, left_ctrl?"`, or `None`.

## `DeviceError`

```py
class DeviceError(Error, OSError):
    message: str
    path: str | None
    def __init__(self, message: str, errno: int | None = None, path: str | None = None) -> None
```

A device could not be opened, grabbed, created or used. Raised by `Reader(...)` (when devices match
but none could be opened),
[`Device.open`](/map2/reference/device/#deviceopenfilter--grabtrue-grab_immediatelyfalse-grab_timeout2000),
and `grab()`/`ungrab()` of [Reader](/map2/reference/reader/) and [Device](/map2/reference/device/).
The subclass is chosen from the OS error (errno); the original `OSError` is chained as `__cause__`.

Attributes:

- `message`: the error message (also `str(exc)`).
- `path`: the device path involved, or `None`.
- `errno`: the OS error number, or `None`.
- `strerror`: the message when `errno` is set, else `None`.
- `filename`: same as `path` when `errno` is set, else `None`.

## `DeviceNotFound`

```py
class DeviceNotFound(DeviceError)
```

No such device (or it is not an input device), or nothing matches a filter. Raised by `Device.open` when
no device matches, by `Writer(clone_from=reader)` when the Reader has no open device, by `Writer(...)` when
`/dev/uinput` is missing, and by device operations failing with ENOENT/ENXIO/ENOTTY.

## `DevicePermissionError`

```py
class DevicePermissionError(DeviceError, PermissionError)
```

Permission denied: add your user to the `input` group or see [Running without root](/map2/guides/secure-setup/).
Raised when opening or grabbing a device, or creating a virtual one, fails with EACCES/EPERM.

## `DeviceBusy`

```py
class DeviceBusy(DeviceError)
```

Another program (or another Reader) has grabbed the device. Raised when grabbing a device fails with
EBUSY.

## `DeviceDisconnected`

```py
class DeviceDisconnected(DeviceError)
```

The device went away (ENODEV), e.g. it was unplugged while being opened or grabbed. Also raised by
[`Device.send`](/map2/reference/device/#sendval) on a closed or unplugged device.

## `BackendUnavailable`

```py
class BackendUnavailable(Error, RuntimeError)
```

No supported backend: e.g. no window backend for this desktop, or no virtual-keyboard protocol. Raised by
[`Window()`](/map2/reference/window/) on an unsupported desktop,
[`VirtualWriter()`](/map2/reference/virtual-writer/) without a Wayland compositor offering
`zwp_virtual_keyboard_v1`, and [`list_devices`](/map2/reference/map2/#list_devicesfilternone) /
`Device.open` when input devices can't be listed.

```python
import map2

try:
    window = map2.Window()
except map2.BackendUnavailable:
    window = None   # no per-application mappings on this desktop
```

## `NodeClosed`

```py
class NodeClosed(Error, RuntimeError)
```

The node was used after `close()` or map2 shutdown. Raised e.g. by `Writer.send()`/`flush()`/
`release_all()` after [`Writer.close`](/map2/reference/writer/#closetimeout1000), by mapper methods that
queue work once the node's queue is gone, and by `Window.on()`/`off()` after
[`Window.close`](/map2/reference/window/#close).

```python
import map2

writer = map2.Writer()
writer.close()
try:
    writer.send("a")
except map2.NodeClosed:
    print("writer is closed")
```

## `Timeout`

```py
class Timeout(Error, TimeoutError)
```

A call that waits for map2 didn't finish within its `timeout`. Raised by `reset()`, `release_all()`
and `sync()` of the nodes, [`map2.reset_all()`](/map2/reference/map2/#reset_alltimeout1000), and
`Writer.flush()` / `Writer.release_all()`. The message names the node and the call. The work is still
queued, so it may finish a moment later. `map2.testing.SettleTimeout` is a subclass.

```python
import map2

mapper = map2.Mapper(name="nav")
try:
    mapper.sync(timeout=500)
except map2.Timeout as e:
    print(e)   # Mapper 'nav' didn't finish sync() within 500 ms
```

In a callback these calls never wait, so they don't raise `Timeout`: `reset()` and `release_all()` are
queued and return, and `sync()` and `flush()` raise `RuntimeError`.

## `LoopError`

```py
class LoopError(Error)
```

An event went through as many nodes as the hop limit allows
([`map2.default(max_hops=...)`](/map2/reference/map2/#defaultoptions),
64 by default) and was dropped: linked nodes, or callbacks sending keys, keep passing it around in a
loop. Never raised by a call: it is reported in the background like a callback error (to
[`map2.on_error`](/map2/reference/map2/#on_errorhandler), whose `ctx` has `context` and `node`, or to
the log), once per burst. The message names the key, the node that dropped it and the last nodes it
went through. The same error reports a node that went over its budget of looping events
([`map2.default(max_loop_events=...)`](/map2/reference/map2/#defaultoptions),
1000 per burst): the message then says so and the rest of the burst is dropped at that node. See
[Cycles](/map2/guides/routing/#cycles).

```py
map2.LoopError: 'a' (press) was dropped at Mapper 'm': it went through 64 nodes, the limit
(map2.default(max_hops=...)) is 64. The node graph or a callback keeps sending it around in a loop.
Last nodes: 'm' -> 'm' -> 'm' -> 'm' -> 'm' -> 'm'
```
