---
title: Writer
description: Writes events into a virtual output device (uinput) that the desktop sees as a real device.
sidebar:
  order: 11
---

A `Writer` creates a virtual input device (through `/dev/uinput`) and writes the events it receives into
it. The desktop sees it as one more keyboard, mouse or gamepad. Events are written in frames;
`pressed_keys` tracks what the device holds, and held keys are released on [`close()`](#close)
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
) -> Writer
```

All arguments are keyword-only.

**Raises**

- `TypeError`: unknown keyword argument, wrong type, invalid `capabilities` or both `clone_from` and
  `capabilities`.
- `ValueError`: invalid axis in `capabilities`, an id outside 0 to 0xffff, invalid keyboard layout, or a
  negative `close_delay`.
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
[`capabilities`](#capabilities). [`phys` and the ids](#vendor-product-bustype-version) aren't copied.

```python
import map2

writer = map2.Writer(clone_from="/dev/input/by-id/my-gamepad")
```

### `device_name`

- Type: `str`
- Default: `"Virtual map2 output"`, or the cloned device's name

Name of the virtual device, as shown to the desktop (e.g. in `libinput list-devices`).

### `vendor`, `product`, `bustype`, `version`

- Type: `int`
- Default: `0`

Ids of the virtual device, from 0 to 0xffff. They are the same as in
[DeviceInfo](/map2/reference/device/#deviceinfo), and work with [`clone_from`](#clone_from) and
[`capabilities`](#capabilities). Common bus types are 3 (USB), 5 (Bluetooth) and 0x11 (PS/2). See
[Device ids](/map2/guides/writing-output/#device-ids).

```python
import map2

writer = map2.Writer(device_name="My virtual keyboard", bustype=3, vendor=0x046D, product=0xC31C)
```

### `phys`

- Type: `str`
- Default: none

Physical location of the virtual device, e.g. `"my-script/input0"`.

### `name`

- Type: `str`
- Default: an automatic name (`"Writer 1"`, ...)

Node name used in error messages.

### `close_delay`

- Type: `int`
- Default: `20`

When the Writer [closes](#close) or map2 shuts down, how many milliseconds the virtual
device stays after its last event. This gives the desktop and other programs that read the device
time to see it. `0` destroys the device right away.

### `model`, `layout`, `variant`, `options`

- Type: `str`
- Default: the [`map2.default()`](/map2/reference/map2/#default) values

XKB keyboard layout used to turn characters in [`send()`](#send) into keys.

## Properties

### `pressed_keys`

- Type: `frozenset[str]`

Keys currently held on the output device (canonical names), e.g. `frozenset({"left_ctrl", "a"})`.
A key held by several sources (two keyboards, or a keyboard and [`send()`](#send)) is held until the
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

The nodes linked to this writer (a new list; change links with [`link_from`](#link_from)/
[`unlink_from`](#unlink_from)).

## Methods

### `send`

```py
send(val: str) -> None
```

Writes a key sequence to the virtual device. `send()` holds keys on its own: releasing a key that a linked
source also holds doesn't release it on the device, and a `{key up}` for a key `send()` didn't press is ignored.

**Parameters**

- `val` (`str`): the [key sequence](/map2/guides/keys-and-sequences/) to write.

**Raises**

- `ParseError`: invalid key sequence.
- `NodeClosed`: the writer was closed.

```python
import map2

writer = map2.Writer()
writer.send("{ctrl down}s{ctrl up}")
```

### `release_all`

```py
release_all(timeout: float = 1000) -> None
```

Releases every key this writer holds, whoever holds it (after the events already queued), and forgets
the holds: later releases of those keys from linked sources aren't written. Returns once the releases are
written. In a callback it queues them and returns at once.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most.

**Raises**

- `NodeClosed`: the writer was closed.
- `Timeout`: the releases weren't written within `timeout` milliseconds.

### `flush`

```py
flush(timeout: float = 1000) -> None
```

Waits until every event queued so far is written.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most.

**Raises**

- `NodeClosed`: the writer was closed.
- `Timeout`: the events weren't written within `timeout` milliseconds.
- `RuntimeError`: called in a callback or on a map2 thread, where it can't wait.

### `close`

```py
close(timeout: float = 1000) -> None
```

Writes what is queued, releases every held key and destroys the virtual device (after
[`close_delay`](#close_delay)). Calling it again does nothing. Afterwards `send()` raises `NodeClosed`.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most. In a callback `close()`
  returns at once.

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

### `link_from`

```py
link_from(target: SourceNode) -> None
```

Links `target`'s output to this writer.

**Parameters**

- `target` (`SourceNode`): the [Reader](/map2/reference/reader/), [Device](/map2/reference/device/) or
  mapper to receive events from.

**Raises**

- `TypeError`: `target` is not a source node.

### `unlink_from`

```py
unlink_from(target: SourceNode) -> bool
```

Removes the link from `target`. Keys that only `target` held are released.

**Parameters**

- `target` (`SourceNode`): the node to unlink.

**Returns**

`True` if the link existed.

**Raises**

- `TypeError`: `target` is not a source node.

### `unlink_from_all`

```py
unlink_from_all() -> None
```

Removes all incoming links.

### `unlink_all`

```py
unlink_all() -> None
```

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
