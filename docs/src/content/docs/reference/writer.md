---
title: Writer
description: Writes events into a virtual output device (uinput) that the desktop sees as a real device.
sidebar:
  order: 11
---

A `Writer` creates a virtual input device (through `/dev/uinput`) and writes the events it receives into
it. The desktop sees it as one more keyboard, mouse or gamepad. Events are written in frames;
`pressed_keys` tracks what the device holds, and held keys are released on [`close()`](#closetimeout1000)
and at shutdown. Writing to `/dev/uinput` needs permission, see
[Running without root](/map2/guides/secure-setup/) and [Writing output](/map2/guides/writing-output/).

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()

# a copy of the keyboard (same name, keys and other capabilities)
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

# a virtual keyboard + mouse (the default capabilities)
extra = map2.Writer(device_name="map2 macros")
extra.send("hello{enter}")

map2.wait()
```

```py
map2.Writer(
    *,
    name: str = ...,
    device_name: str = ...,
    capabilities: Capabilities = ...,
    clone_from: str | Device | Reader = ...,
    close_delay: int = 20,
    model: str = ...,
    layout: str = ...,
    variant: str = ...,
    options: str = ...,
) -> Writer
```

All arguments are keyword-only.

Raises:

- `TypeError`: unknown keyword argument, wrong type, invalid `capabilities` or both `clone_from` and
  `capabilities`.
- `ValueError`: invalid axis in `capabilities`, invalid keyboard layout, or a negative `close_delay`.
- `DeviceNotFound`: `clone_from` is a Reader without an open device or a path that doesn't exist, or
  `/dev/uinput` is missing (load the `uinput` kernel module).
- `DevicePermissionError`: no access to `/dev/uinput` (or the `clone_from` device).
- `DeviceError`: the virtual device can't be created for another reason.

## Options

### `capabilities`

- Type: `Capabilities`
  (`{"keys": bool, "buttons": bool, "rel": bool, "abs": bool | dict[str, bool | AbsSpec]}`, every
  key optional)
- Default: keys, buttons and relative axes

Which events the virtual device can emit.

- `keys`: all keyboard keys.
- `buttons`: mouse and gamepad buttons (`btn_left`, `btn_south`, ...).
- `rel`: relative axes (mouse motion, wheels).
- `abs`: absolute axes (gamepad sticks and triggers, tablets). `True` enables every non-multitouch axis
  with the range 0-255, starting at 128. A dict enables specific axes (`"X"`, `"HAT0X"`, ...): `True` for that
  range, or an `AbsSpec` with the keys `value`, `min`, `max`, `fuzz`, `flat`, `resolution` (all `int`, default
  0). Multitouch axes need an explicit range.

Can't be combined with [`clone_from`](#clone_from). See
[Mice and gamepads](/map2/guides/mouse-and-gamepads/).

```python
import map2

mouse = map2.Writer(capabilities={"rel": True, "buttons": True})

pad = map2.Writer(capabilities={
    "buttons": True,
    "abs": {
        "X": {"min": -32768, "max": 32767, "flat": 128},
        "Y": {"min": -32768, "max": 32767, "flat": 128},
        "HAT0X": True,  # range 0-255
    },
})
```

### `clone_from`

- Type: `str | Device | Reader`

Copies the name and capabilities of a device: a device path, a [Device](/map2/reference/device/) or a
[Reader](/map2/reference/reader/) (its first open device). Can't be combined with
[`capabilities`](#capabilities).

```python
import map2

writer = map2.Writer(clone_from="/dev/input/by-id/my-gamepad")
```

### `device_name`

- Type: `str`
- Default: `"Virtual map2 output"`, or the cloned device's name

Name of the virtual device, as shown to the desktop (e.g. in `libinput list-devices`).

### `name`

- Type: `str`
- Default: an automatic name (`"Writer 1"`, ...)

Node name used in error messages.

### `close_delay`

- Type: `int`
- Default: `20`

How many milliseconds the Writer waits between releasing its held keys and destroying the virtual
device when it [closes](#closetimeout1000) or map2 shuts down. This gives programs that read the
device directly, such as games and other remappers, time to see the releases. `0` destroys it right
away.

### `model`, `layout`, `variant`, `options`

- Type: `str`
- Default: the [`map2.default()`](/map2/reference/map2/#defaultoptions) values

XKB keyboard layout used to turn characters in [`send()`](#sendval) into keys.

## Properties

### `pressed_keys`

- Type: `frozenset[str]`

Keys currently held on the output device (canonical names), e.g. `frozenset({"left_ctrl", "a"})`.
A key held by several sources (two keyboards, or a keyboard and [`send()`](#sendval)) is held until the
last one releases it, see
[several sources](/map2/guides/writing-output/#several-sources-into-one-writer).

### `closed`

- Type: `bool`

Whether the writer was closed.

### `name`

- Type: `str`

The node name (`name=`, or an automatic one).

### `prev`

- Type: `list[SourceNode]`

The nodes linked to this writer (a new list; change links with [`link_from`](#link_fromtarget)/
[`unlink_from`](#unlink_fromtarget)).

## Methods

### `send(val)`

Writes a [key sequence](/map2/guides/keys-and-sequences/) to the virtual device. `send()` holds keys
on its own: releasing a key that a linked source also holds doesn't release it on the device, and a
`{key up}` for a key `send()` didn't press is ignored.

Raises:

- `ParseError`: invalid key sequence.
- `NodeClosed`: the writer was closed.

```python
import map2

writer = map2.Writer()
writer.send("{ctrl down}s{ctrl up}")
```

### `release_all(timeout=1000)`

Releases every key this writer holds, whoever holds it (after the events already queued), and forgets
the holds: later releases of those keys from linked sources aren't written. Returns `None` once the
releases are written. In a callback it queues them and returns at once.

Raises:

- `NodeClosed`: the writer was closed.
- `Timeout`: the releases weren't written within `timeout` milliseconds.

### `flush(timeout=1000)`

Waits until every event queued so far is written. Returns `None`.

Raises:

- `NodeClosed`: the writer was closed.
- `Timeout`: the events weren't written within `timeout` milliseconds.
- `RuntimeError`: called in a callback or on a map2 thread, where it can't wait.

### `close(timeout=1000)`

Writes what is queued, releases every held key and destroys the virtual device (after
[`close_delay`](#close_delay) if it released keys). Calling it again does nothing. Afterwards
`send()` raises `NodeClosed`. Waits at most `timeout` milliseconds; in a callback it returns at
once.

`flush()`, `release_all()` and `close()` together:

```python
import map2

writer = map2.Writer()
writer.send("{shift down}")
writer.flush()              # wait until it is written
print(writer.pressed_keys)  # frozenset({'left_shift'})
writer.release_all()        # let go of everything
writer.close()
print(writer.closed)        # True
```

### `link_from(target)`

Links `target`'s output to this writer.

Raises:

- `TypeError`: `target` is not a source node.

### `unlink_from(target)`

Removes the link from `target`; returns whether it existed. Keys that only `target` held are released.

Raises:

- `TypeError`: `target` is not a source node.

### `unlink_from_all()`

Removes all incoming links.

### `unlink_all()`

Removes all links (same as [`unlink_from_all`](#unlink_from_all)).

```python
import map2

keyboard, mouse, writer = map2.Reader(), map2.Reader(), map2.Writer()

writer.link_from(keyboard)
writer.link_from(mouse)
print(writer.prev)          # both readers
writer.unlink_from(mouse)
writer.unlink_from_all()
```
