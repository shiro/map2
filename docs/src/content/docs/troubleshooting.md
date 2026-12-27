---
title: Troubleshooting
description: Fixes for common problems with map2 scripts.
---

Most problems come down to permissions, the wrong device, or a missing link. When in doubt, turn
on the trace first to see what map2 does with each key (see [Tracing events](#tracing-events)).

## Permission denied

```text
map2.DevicePermissionError: failed to open '/dev/input/event3': Permission denied (os error 13); add
your user to the 'input' group or set up a udev rule ...
```

Your user can't read the input device, or can't write to `/dev/uinput` (needed by `Writer`).

- Check that `groups` lists `input`. After `usermod -aG input`, log out and back in (or reboot).
- Check that `/dev/uinput` is writable for that group: `ls -l /dev/uinput` should show group
  `input` and mode `crw-rw----`. If not, add the udev rule from
  [Installation](/map2/getting-started/installation/).
- If `/dev/uinput` doesn't exist at all, load the module: `sudo modprobe uinput`.

For a setup that doesn't give every program access to your keystrokes, see
[Running without root](/map2/guides/secure-setup/). `map2.DevicePermissionError` is also a `PermissionError`,
so `except PermissionError:` catches it.

## The device isn't found

A `Reader` whose filter matches nothing is not an error: it opens no devices and waits for a
matching device to be plugged in. So the script runs, but nothing is remapped. map2 logs a warning
("no input device matches the filter yet"), and you notice it at the next step:

```text
map2.DeviceNotFound: clone_from: the Reader has no open device to clone
```

Print what the filter matches, and what's there:

```python
import map2

print(map2.list_devices("/dev/input/by-id/my-keyboard"))  # what your filter matches
print(map2.list_devices({"kind": "keyboard"}))  # all keyboards
```

- A `str` filter is a path; it must be exact (symlinks are followed). Use `re.compile(...)` to
  search the device name.
- Many keyboards show up as several devices (one for keys, one for media keys, ...). A name or
  `{"kind": "keyboard"}` filter picks up all of them.
- Unknown keys in a dict filter, or a typo in a keyword argument, raise `TypeError` right away.

See [Choosing devices](/map2/guides/devices/#filter).

## Nothing happens

The script runs without errors but your mappings have no effect:

- **Not linked.** Every node must be on a chain from the reader to a writer:
  `map2.link([reader, mapper, writer])`. Check `reader.next` and `mapper.next`.
- **Wrong device.** Print `reader.devices`: is your keyboard in it? Laptops often have an internal
  keyboard and external ones.
- **Not grabbed yet.** The grab waits until no key is held on the device (at most 2000 ms, see `grab_timeout`).
  `reader.devices[0].grabbed` tells you whether it happened.
- **Mapping doesn't match.** Matching is exact: `map("a", ...)` doesn't fire while shift is held,
  use `map("+a", ...)` for that. A callback that returns `None` drops the key.
- **The script ended.** Without `map2.wait()` at the end, the script exits and map2 cleans up.

[Tracing](#tracing-events) shows which of these it is:

- no `Reader` line: no device delivers events
- a `Mapper` line with `no mapping: passthrough`: your mapping didn't match
- no `Writer` line: the chain is broken after the last node you see

## Tracing events

`map2.trace()` makes every node log one line for each event it handles: the event it got, what it
sent on, and why. Turn it on at the top of your script:

```python
import map2

map2.trace()

reader = map2.Reader(name="kbd", filter={"name": "My Keyboard"})
mapper = map2.Mapper(name="nav")
writer = map2.Writer(name="out", clone_from=reader)
map2.link([reader, mapper, writer])

mapper.map("^h", "{left}")
map2.wait()
```

Pressing ctrl+h then prints:

```text
[Reader 'kbd' <- My Keyboard (/dev/input/event3)] +left_ctrl
[Mapper 'nav'] +left_ctrl => +left_ctrl  (no mapping: passthrough)
[Writer 'out'] +left_ctrl
[Reader 'kbd' <- My Keyboard (/dev/input/event3)] +h
[Mapper 'nav'] +h => -left_ctrl +left  (mapping "^h": hold {left})
[Writer 'out'] -left_ctrl +left
[Reader 'kbd' <- My Keyboard (/dev/input/event3)] -h
[Mapper 'nav'] -h => -left +left_ctrl  (mapping "^h": hold {left})
[Writer 'out'] -left +left_ctrl
```

Each line is `[node] input => output  (what the node did)`. Events use the
[`map2.testing` notation](/map2/guides/testing/#event-notation): `+a` down, `-a` up, `=a` repeat,
`rel:x:5` for other events, with map2's key names (`left_ctrl`, virtual names as `&nav` / `%launch`).
`nothing` means the node sent nothing on. Readers and writers have no `=>` part: a reader line is
what a device delivered, a writer line is what was written to the virtual device. Framing (`SYN`)
and scan code (`MSC`) events are left out. The notes in parentheses tell you:

- `no mapping: passthrough`: no mapping matched; the key went through unchanged.
- `mapping "^h": hold {left}`, `mapping "x": sequence`, `mapping "z": nop`: the mapping that matched
  (its trigger in key syntax) and what kind it is. Releases and repeats name the mapping their press
  used.
- `mapping "c": callback; callback returned True: passthrough`: a callback ran, and what it
  returned.
- `break-out of mapping "^a" (its modifiers changed)`: a held mapping was released early, see
  [Releasing a modifier while the key is held](/map2/guides/mapping-keys/#releasing-a-modifier-while-the-key-is-held).
- `swallowed: ...`: the key was held across `reset()` or a break-out and is ignored until released.
- `dropped -enter: ...` on a reader line: the release of a key that was held before map2 started
  reading. `not forwarded: waiting ...`: the device isn't grabbed yet because keys were held.

`map2.trace(nodes=[mapper, "out"])` traces only some nodes (nodes or names; a reader's lines also
match the device name), `map2.trace(False)` turns it off again. Without changing the script, set
the environment variable `MAP2_TRACE=1` (or `MAP2_TRACE=nav,out` for some nodes):
`MAP2_TRACE=1 python my_script.py`.

The lines go to Python's `logging` module, logger `"map2.trace"`, at DEBUG level. If you haven't
configured logging, `map2.trace()` adds a handler that prints them to stderr; with
`logging.basicConfig(...)` they come out in your format, next to your own messages (call it before
`map2.trace()`). Lines of one node are always in order; lines of different nodes can interleave
differently from the actual flow, and lines are written a moment after the event. While the trace is
off, the only cost is one flag check per event.

In tests, collect the lines with `map2.testing.capture_trace()` (or pytest's `caplog`). Like the
[testing guide](/map2/guides/testing/), this example is a test body that runs inside a testing
session:

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(name="nav"), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")

with t.capture_trace(nodes=["nav"]) as lines:
    t.push(reader, "+a")
    t.settle()

assert lines == ['[Mapper \'nav\'] +a => +b  (mapping "a": hold b)']
```

## Keys are typed twice

You see both the original and the mapped key. The reader isn't grabbing the device, so your desktop
still gets the original events while the writer adds the mapped ones. There are two causes:

- **The Reader has `grab=False`.** Remove it, the default is `True`.
- **Something else grabbed the device first**, such as another program, a second map2 script or
  another `Reader`. Creating the Reader then raises `map2.DeviceBusy`. If the grab had to wait for
  held keys, map2 logs a warning instead and keeps trying. Stop the other program.

## A key is stuck

This shouldn't happen. map2 releases every key it pressed, even when modifiers change, a device is
unplugged or the script exits. If a key is stuck anyway:

- Press and release it on the keyboard; that usually clears it.
- From your script, `map2.reset_all()` releases everything every node holds (mappings are kept).
- Stopping the script releases everything its writers hold.

If you can reproduce it, [open an issue](https://github.com/shiro/map2/issues) with the script.

## Wrong characters on non-US layouts

map2 turns characters in key sequences (`"hello"`, `"ä"`) into key presses using a keyboard layout,
US by default. If your desktop uses another layout, mapped text comes out wrong (`z` and `y`
swapped on German, for example). Tell map2 your layout before creating nodes:

```python
import map2

map2.default(layout="de")  # also model=, variant=, options=
```

Or set it for every script through the environment, e.g. `XKB_DEFAULT_LAYOUT=de`
(`XKB_DEFAULT_MODEL`, `XKB_DEFAULT_VARIANT` and `XKB_DEFAULT_OPTIONS` work too). Each node also
accepts `layout=` etc. A layout name that doesn't exist raises `ValueError`.

## `Window()` raises `BackendUnavailable`

```text
map2.BackendUnavailable: map2.Window has no backend for this session (...); supported: Hyprland
(HYPRLAND_INSTANCE_SIGNATURE), X11 (DISPLAY) and Wayland compositors with the
wlr-foreign-toplevel-management protocol such as Sway, river, Wayfire, labwc or niri (WAYLAND_DISPLAY)
```

or, in a Wayland session:

```text
map2.BackendUnavailable: the compositor does not support zwlr_foreign_toplevel_manager_v1 (...)
```

`map2.Window` supports Hyprland, X11 and wlroots-based compositors (Sway, river, Wayfire, labwc,
niri, ...) that offer the `wlr-foreign-toplevel-management` protocol. GNOME and KDE on Wayland don't
offer a way for other programs to see the focused window, so per-application mappings aren't available
there. If the first message appears on a supported desktop, the script doesn't see the session's
environment variables, e.g. when it runs as a service (see [Autostart](/map2/guides/autostart/)). Catch the
error if your script should also run without window support:

```python
import map2

try:
    window = map2.Window()
except map2.BackendUnavailable:
    window = None  # no per-app mappings on this desktop
```

## `VirtualWriter()` raises `BackendUnavailable`

`VirtualWriter` types through the Wayland virtual-keyboard protocol (`zwp_virtual_keyboard_v1`),
which wlroots-based compositors (Sway, Hyprland, ...) offer and GNOME and KDE don't. Use a regular
`Writer` there, which works everywhere `/dev/uinput` is available. See
[Writing output](/map2/guides/writing-output/).

## A callback runs three times

Key callbacks run on every key state: `"down"`, then `"repeat"` while held, then `"up"`. (In 2.x
they ran once, on down.) Check the state:

```python
import map2

mapper = map2.Mapper()


def hello(key, state):
    if state == "down":
        print("hello")


mapper.map("f1", hello)
```

Chord and hotstring callbacks run once. See [Callbacks](/map2/guides/callbacks/).

## Logging and debugging

map2 reports problems through Python's `logging` module, logger `"map2"`: a device that couldn't be
grabbed, for example, or the traceback of an exception in a callback. It only logs warnings and
errors, and Python prints those to stderr without any setup. Configure logging to get timestamps and
to see your own debug messages next to map2's:

```python
import logging

import map2

logging.basicConfig(level=logging.DEBUG, format="%(asctime)s %(name)s %(levelname)s %(message)s")
log = logging.getLogger("remap")
log.debug("starting")
```

To hide map2's warnings, raise its level: `logging.getLogger("map2").setLevel(logging.ERROR)`.

While developing, make errors in callbacks stop the script instead of only being logged:

```python
import map2

map2.wait(raise_errors=True)  # re-raises the first exception from a callback
```

To handle them yourself, install a handler with `map2.on_error(handler)`. See
[Handling errors](/map2/guides/errors/).

Other useful checks:

- `map2.trace()`: what every node does with each event, see [Tracing events](#tracing-events).
- `reader.devices`, `reader.pressed_keys`, `mapper.state()`: what map2 sees right now.
- `print()` inside a callback: is it called at all, and with which `key` and `state`?
- `map2.testing` runs your mappings against fake devices, see [Testing your scripts](/map2/guides/testing/).

## Still stuck?

Ask on [Discord](https://discord.gg/brKgH43XQN) or
[open an issue](https://github.com/shiro/map2/issues) with your script, the output with debug
logging, your distribution and desktop.
