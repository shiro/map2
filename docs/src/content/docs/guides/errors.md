---
title: Handling errors
description: Which exceptions map2 raises, where, and how to handle errors from callbacks running in the background.
sidebar:
  order: 17
---

map2 reports problems with ordinary Python exceptions, in two places:

- **At the call that caused them.** Constructors, `map()`, `link()`, `send()` and the rest check
  their arguments right away, so a typo in a key name fails at that line, not later while you type.
- **In the background.** Your callbacks run later, on map2's threads. Their exceptions are logged
  (or passed to your handler) and map2 keeps running.

map2 never exits your process on its own.

## Exception classes

Every map2 exception derives from `map2.Error`, and each one also derives from the matching
builtin exception, so `except ValueError` or `except OSError` catches them as well.

| Class | Also a | Raised when |
| --- | --- | --- |
| `map2.Error` | `Exception` | base class; also for failures that fit no subclass |
| `map2.ParseError` | `ValueError` | a key, key sequence or other string can't be parsed |
| `map2.DeviceError` | `OSError` | a device can't be opened, grabbed, created or used |
| `map2.DeviceNotFound` | `map2.DeviceError` | no such device, or nothing matches a filter |
| `map2.DevicePermissionError` | `map2.DeviceError`, `PermissionError` | no access to the device, see [Running without root](/map2/guides/secure-setup/) |
| `map2.DeviceBusy` | `map2.DeviceError` | another program (or another Reader) has grabbed the device |
| `map2.DeviceDisconnected` | `map2.DeviceError` | the device went away, e.g. unplugged while being grabbed |
| `map2.BackendUnavailable` | `RuntimeError` | no supported backend: `Window()` on an unsupported desktop, `VirtualWriter()` without the virtual-keyboard protocol, input devices can't be listed |
| `map2.NodeClosed` | `RuntimeError` | a node was used after `close()` or shutdown |
| `map2.Timeout` | `TimeoutError` | a call that waits, such as `sync()` or `reset()`, took longer than its `timeout` |
| `map2.LoopError` | | reported, never raised: an event went around a loop until the hop limit, see [Cycles](/map2/guides/routing/#cycles) |

Plain builtin exceptions are used for programming mistakes: `TypeError` for wrong argument types,
unknown keyword arguments, invalid filters and links in the wrong direction (with a "did you
mean" hint for typos); `ValueError` for invalid values such as an unknown `modifier_scope`,
contradictory options (`grab=False, grab_immediately=True`).
The [reference](/map2/reference/errors/) lists what each function raises.

### `ParseError`

Raised by everything that takes keys or key sequences. Its attributes point at the problem:

| Attribute | Meaning |
| --- | --- |
| `input` | the full string that failed to parse |
| `position` | 0-based character offset of the problem |
| `hint` | a suggestion, e.g. `"did you mean: pagedown, pageup?"` |

Each of them can be `None`.

```python
import map2

mapper = map2.Mapper()
try:
    mapper.map("lft_ctrl", "a")
except map2.ParseError as e:
    print(e.input, e.position, e.hint)
    # lft_ctrl 0 did you mean: left_ctrl, right_ctrl?
```

### `DeviceError`

Raised by `Reader(...)` when devices match but none of them could be opened, by
`Device.open()`, and by `grab()`/`ungrab()`. The subclass is chosen from the OS error, and the
original `OSError` is chained as `__cause__`.

| Attribute | Meaning |
| --- | --- |
| `message` | the error message (also `str(e)`) |
| `path` | the device path involved, or `None` |
| `errno` | the OS error number, or `None` |
| `strerror`, `filename` | as on `OSError`, when `errno` is set |

```python
import re
import map2

try:
    pad = map2.Device.open(re.compile("Racing Wheel"))
except map2.DeviceNotFound:
    print("plug in the wheel first")
except map2.DevicePermissionError as e:
    print("no access to", e.path, "- see the secure-setup guide")
except map2.DeviceError as e:
    print("device problem:", e, e.errno)
```

A Reader only raises when it can't open **any** of the devices present at construction. Devices
that fail when others worked, or that fail after being plugged in later, are logged as warnings
instead, see [Logging](#logging).

## Errors in callbacks

Callbacks run in the background: mapping callbacks, fallback and axis handlers, `on_connect` /
`on_disconnect`, [Window](/map2/reference/window/) callbacks, filter callables and `on_shutdown`
hooks. When one of them raises (or a mapping callback returns something invalid), map2:

1. reports the error, by default by logging the traceback through the `logging` logger `"map2"`,
2. drops the event that caused it,
3. keeps running.

An event that goes around a loop of linked nodes (or of callbacks sending keys) until the hop limit
is reported the same way, as a [`map2.LoopError`](/map2/reference/errors/#looperror) with `ctx`
holding `context` and `node`; see [Cycles](/map2/guides/routing/#cycles).

### Your own handler

`map2.on_error(handler)` replaces the default reporting. The handler is called as
`handler(exc, ctx)`, where `ctx` is a dict with `context` (a description) and, for mapping
callbacks, `node`, `key` and `state`:

```python
import map2

mapper = map2.Mapper(name="main")
mapper.map("f1", lambda key, state: 1 / 0)

def on_error(exc, ctx):
    print(f"{ctx['context']}: {exc!r}")
    # callback of 'main' for 'f1' (down): ZeroDivisionError('division by zero')

previous = map2.on_error(on_error)
map2.wait()
```

If the handler returns normally, the error is handled. If it raises, that exception is logged and
kept for `raise_errors` (below). `map2.on_error(None)` restores the default. `on_error()` returns
the previous handler.

### Stopping on the first error

While you develop a script, you may prefer a crash to a log line. `map2.wait(raise_errors=True)`
re-raises the first unhandled background exception from `wait()`:

```python
import map2

mapper = map2.Mapper()
mapper.map("f1", lambda key, state: 1 / 0)

try:
    map2.wait(raise_errors=True)
except ZeroDivisionError as e:
    print("a callback failed:", e)
    for other in getattr(e, "errors", []):
        print("  ", repr(other))
```

The exception is re-raised as itself (not wrapped). If more errors happened before `wait()` saw
the first, all of them, that first one included, are in its `errors` list attribute, and on Python
3.11+ a note mentions how many. Errors your `on_error` handler handled are not re-raised.

## Logging

map2 logs through Python's `logging` module, logger `"map2"`: tracebacks of callback errors
(level `ERROR`) and warnings such as a device that couldn't be opened or grabbed. Configure it
like any other logger:

```python
import logging

logging.basicConfig(level=logging.INFO)           # show map2's messages with timestamps etc.
logging.getLogger("map2").setLevel(logging.ERROR)  # or: hide the warnings
```

Without any logging configuration, Python prints warnings and errors to stderr.

## See also

- [Troubleshooting](/map2/troubleshooting/)
- [Errors reference](/map2/reference/errors/)
