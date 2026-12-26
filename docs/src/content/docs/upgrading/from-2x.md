---
title: Upgrading from 2.x
description: Update a map2 2.x script to 3.x, starting with the edits almost every script needs.
sidebar:
  order: 1
---

map2 3.0 fixes long-standing problems (stuck keys, typos that were silently ignored, errors that
killed the process), and some of the fixes needed breaking changes. Most scripts need only a few
edits. This page compares 3.x with the last 2.x release, 2.1.1.

## Checklist

Most scripts need these edits:

1. **Python 3.10 or newer** is required.
2. **`Reader(patterns=[...])` becomes `Reader(filter=...)`.** A device path works as is.
   [Details](#readers-patterns-becomes-filter)
3. **Key callbacks run on every key state** (`"down"`, `"repeat"`, `"up"`) as `callback(key, state)`.
   Add `if state == "down":` where you want to act once per press.
   [Details](#callbacks-run-on-every-key-state)
4. **`async def` callbacks run on every key state and the node waits for them.** Add the same
   `if state == "down":` check, and move long-running work into a task.
   [Details](#async-callbacks)
5. **Code after `map2.wait()` now runs** when you press Ctrl+C.
   [Details](#map2wait-returns)

Check these if they apply to your script:

- You catch `RuntimeError` for invalid keys: catch `map2.ParseError` (a `ValueError`) instead.
  [Details](#errors-are-exceptions)
- You pass `name=` to `Writer` to name the virtual device: use `device_name=`.
  [Details](#writername-is-now-the-node-name)
- You use `Window.on_window_change`: use `Window.on("focus", ...)`, whose callback gets a dict
  instead of the class string. [Details](#windows)
- You compare axis names in `map_relative`/`map_absolute` handlers: they're now `"rel_x"`,
  `"abs_x"`, .... [Details](#axis-names-in-relative-and-absolute-handlers)
- You relied on the device being grabbed instantly, or on keys being written with a delay.
  [Details](#grabbing-waits-for-released-keys)

Typos fail loudly now: an unknown keyword argument raises `TypeError`, so a misspelled option
can't silently do nothing anymore. Run your script once after upgrading and fix what it reports.

## Readers: `patterns` becomes `filter`

2.x selected devices with a list of regular expressions matched against the whole device path:

```py
# 2.x
reader = map2.Reader(patterns=["/dev/input/by-id/usb-Logitech_Keyboard-event-kbd"])
```

In 3.x, `filter=` takes a path, a list of paths, or describes the device by what it is:

```python
import re

import map2

my_keyboard = "/dev/input/by-id/my-keyboard"  # a path, as before
my_keyboard = re.compile("My Keyboard")  # searched in the device name
my_keyboard = {"kind": "keyboard"}  # every keyboard
my_keyboard = {"vendor": 0x046D, "product": 0xC31C}  # USB ids
my_keyboard = lambda info: "Keyboard" in (info.name or "")  # any Python check

reader = map2.Reader(filter=my_keyboard)
```

To keep matching `/dev/input/by-id/...` names with a regex, match the udev `DEVLINKS` property:

```python
import re

import map2

reader = map2.Reader(filter={"properties": {"DEVLINKS": re.compile(r"by-id/.*Logitech.*-event-kbd")}})
```

All filter forms are on
[Choosing devices](/map2/guides/devices/#filter).

New in 3.x: a Reader picks up matching devices plugged in later, gives you `reader.devices`,
`on_connect` and `on_disconnect`, and releases a device's held keys when it's unplugged.
`map2.list_devices()` shows what's connected.

## Callbacks run on every key state

In 2.x a function mapped to a key was called once, on key down, with no arguments. In 3.x it is
called for every state of the key as `callback(key, state)`. Functions that take fewer parameters
still work, so a 2.x callback runs without errors but now fires on down, on every repeat and on up:

```py
# 2.x: prints once per press
def hello():
    print("hello")

mapper.map("f1", hello)
```

```python
import map2

mapper = map2.Mapper()


def hello(key, state):
    if state == "down":
        print("hello")


mapper.map("f1", hello)
```

Return values are the same as before: `None` emits nothing, a string is typed as a key sequence,
`True` forwards the original key. If you return a sequence like `"hello"`, return it only on
`"down"` too, or it's typed on every repeat and on release.

`map_fallback` handlers already received `(key, state)` in 2.x and still do; keys that don't type a
character now use canonical names such as `"left_shift"`, so check names you compare against. Chord and
hotstring callbacks (`ChordMapper`, `TextMapper`) are still called once.

See [Callbacks](/map2/guides/callbacks/).

## Async callbacks

`async def` callbacks still run on an event loop map2 runs in its own thread, with two changes:

- Like regular callbacks, they are called on every key state as `callback(key, state)`; check
  `state` to act once per press.
- 2.x started the coroutine and moved on. 3.x waits for it before the node handles the next key,
  and uses its return value like a regular callback's (return a string to type it, `True` to
  forward the key). A coroutine that sleeps for two seconds now holds up the keys behind it for
  two seconds, so start long-running work as a task:

```python
import asyncio

import map2

mapper = map2.Mapper()
tasks = set()


async def slow_task():
    await asyncio.sleep(2)
    print("done")


async def on_f2(key, state):
    if state == "down":
        task = asyncio.create_task(slow_task())  # runs on after on_f2 returns
        tasks.add(task)
        task.add_done_callback(tasks.discard)


mapper.map("f2", on_f2)
```

Exceptions raised in the coroutine are reported like other callback errors (see `map2.on_error`)
instead of ending the process, and coroutines still running at shutdown are cancelled. Only
mapping callbacks may be `async`: hotplug, window and `on_shutdown` callbacks raise `TypeError`.
See [`async def` callbacks](/map2/guides/callbacks/#async-def-callbacks).

## `map2.wait()` returns

In 2.x, Ctrl+C during `map2.wait()` ended the process on the spot. In 3.x `wait()` returns the
signal name (e.g. `"SIGINT"`) and your script continues:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

map2.wait()
print("bye")  # never ran in 2.x, runs in 3.x
```

If you had code after `map2.wait()` that wasn't meant to run, remove it. When the script ends, map2
releases every key it pressed, ungrabs the devices and removes its virtual devices, also on SIGTERM,
SIGHUP and exceptions. `map2.exit(code)` from a callback now exits cleanly through the same path.

New: `map2.shutdown()`, `map2.on_shutdown(fn)` and `with map2.session():`. See
[Running and stopping](/map2/guides/shutdown/).

## Errors are exceptions

2.x raised `RuntimeError` for most problems and ended the process for some (an exception in a
callback, an unsupported desktop for `Window`). 3.x raises map2's own exceptions, which also derive
from the matching builtin:

| Exception | Also a | Raised for |
| --- | --- | --- |
| `map2.ParseError` | `ValueError` | invalid keys and key sequences |
| `map2.DeviceError` and subclasses | `OSError` | devices that can't be opened, grabbed or created |
| `map2.DevicePermissionError` | `PermissionError` | missing access to `/dev/input` or `/dev/uinput` |
| `map2.BackendUnavailable` | `RuntimeError` | `Window()` or `VirtualWriter()` unsupported on this desktop |
| `map2.NodeClosed` | `RuntimeError` | using a node after it was closed |

```py
# 2.x
try:
    mapper.map("a", "{nonexistent}")
except RuntimeError:
    ...
```

```python
import map2

mapper = map2.Mapper()
try:
    mapper.map("a", "{nonexistent}")
except map2.ParseError as err:
    print(err)  # unknown key name 'nonexistent'
    print(err.hint)  # a suggestion, e.g. a similar key name
```

An exception raised inside a callback no longer exits the process: map2 logs the traceback (logger
`"map2"`) and keeps running. Use `map2.on_error(handler)` to handle these yourself, or
`map2.wait(raise_errors=True)` to stop the script on the first one. See
[Handling errors](/map2/guides/errors/).

Key sequences are parsed more strictly as well: `\` escapes exactly one character (write `\\` for a
backslash), `"\n"` types Enter, and unknown key names raise `map2.ParseError` with a suggestion.

## `Writer(name=...)` is now the node name

In 2.x `Writer(name="...")` set the name of the virtual device. In 3.x `name=` names the node (used
in error messages), and the device name is `device_name=`:

```py
# 2.x
writer = map2.Writer(name="My remapped keyboard", capabilities={"keys": True})
```

```python
import map2

writer = map2.Writer(device_name="My remapped keyboard", capabilities={"keys": True})
```

A 2.x script that passes `name=` keeps working, but the virtual device gets the default name
("Virtual map2 output", or the cloned device's name with `clone_from`). That matters if you match
the virtual device by name somewhere else, e.g. in a udev rule or your compositor's input config.

`clone_from=` still takes a path, and now also a `Reader` or `Device`: `Writer(clone_from=reader)`.

## Windows

`on_window_change(callback)` and `remove_on_window_change(subscription)` are gone. Use
`on("focus", callback)` and `off(subscription)`. The callback gets a dict with `class`, `instance` and
`title` instead of the class string, and is called right away with the current window:

```py
# 2.x
window = map2.Window()
window.on_window_change(lambda cls: print(cls == "firefox"))
```

```python
import map2

window = map2.Window()
window.on("focus", lambda win: print(win["class"] == "firefox"))
```

`Window()` on an unsupported desktop (see [supported desktops](/map2/guides/windows/#supported-desktops)) raises
`map2.BackendUnavailable` instead of exiting. See [Per-application mappings](/map2/guides/windows/).

## Axis names in relative and absolute handlers

`map_relative` and `map_absolute` handlers get lowercase evdev axis names such as `"rel_x"`,
`"rel_wheel"` and `"abs_x"`. If your 2.x handler compared axis names, print them once and update the
comparisons:

```python
import map2

mapper = map2.Mapper()


def on_move(axis, value):
    if axis == "rel_x":
        print("horizontal", value)
    return True  # forward the event


mapper.map_relative(on_move)
```

## Grabbing waits for released keys

2.x grabbed devices as soon as the Reader was created, so the Enter key you pressed to start the
script could get stuck. 3.x waits until no key on the device is held, then grabs (at most 2000
ms, `grab_timeout`). Options:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")  # default: grab once keys are released
# reader = map2.Reader(filter="/dev/input/by-id/my-keyboard", grab_immediately=True)  # grab right away
# reader = map2.Reader(filter="/dev/input/by-id/my-keyboard", grab=False)  # read only, don't grab
```

With `grab=False` other programs keep receiving the original events, useful for scripts that only
watch input. `reader.grab()` and `reader.ungrab()` switch at runtime.

Writers emit events in the frames they arrive in, without the 1 ms delay 2.x added after every key.
If an application relied on keys arriving slowly, please
[open an issue](https://github.com/shiro/map2/issues).

## Other changes

- Modifier prefixes `^ ! + #` match either side; `{left_ctrl}a` matches only the left one.
- When a modifier is released while a mapped key is held (`^a` mapped to `b`, release ctrl, keep
  holding `a`), `b` is released right away. In 2.x it stayed stuck.
- Mappers no longer release and re-press modifiers around every callback (which could open the
  GNOME overview or KDE launcher when meta was held).
- The default keyboard layout honors `XKB_DEFAULT_LAYOUT` and friends (still `us` when unset).
- Diagnostics go through Python's `logging` module (logger `"map2"`) instead of being printed.

## New in 3.x

Not needed for upgrading, but worth a look:

- [`ModifierMapper`](/map2/reference/modifier-mapper/): turn capslock or tab into a modifier with its
  own layer.
- Chords of more than two keys in [`ChordMapper`](/map2/reference/chord-mapper/).
- [State and control](/map2/guides/state-and-control/): `reset()`, `pressed_keys`, `is_held()`,
  `press()`/`release()`/`tap()` on every mapper.
- [Routing](/map2/guides/routing/): `unlink`, `insert_after`, per-device links.
- [Testing your scripts](/map2/guides/testing/): unit-test your script with `map2.testing`.

The full list is in the [changelog](/map2/releases/changelog/).
