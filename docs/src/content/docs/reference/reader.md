---
title: Reader
description: Reads input events from the devices that match a filter, including hotplugged ones.
sidebar:
  order: 3
---

A `Reader` reads every input device (`/dev/input/event*`) that matches its filter, including ones
plugged in later, and passes their events to the nodes it is linked to. The devices it has open are
[Device](/map2/reference/device/) objects. By default the devices are *grabbed*, so the desktop only
sees what map2 sends through a [Writer](/map2/reference/writer/). See
[Choosing devices](/map2/guides/devices/) for filters and grabbing.

In the examples, replace the filter with one that matches your own device (`python -m map2 devices`
lists them).

```python
import re
import map2

# every keyboard, including ones plugged in later
keyboards = map2.Reader(filter={"kind": "keyboard"})

# one specific device (symlinks such as /dev/input/by-id/... are followed)
mouse = map2.Reader(filter="/dev/input/by-id/my-mouse")

# a regex searched in the device name
gamepad = map2.Reader(filter=re.compile("My Gamepad"), grab=False)

mapper = map2.Mapper()
map2.link([keyboards, mapper, map2.Writer(clone_from=keyboards)])
map2.wait()
```

```py
map2.Reader(
    *,
    filter: DeviceFilter | None = None,
    name: str = ...,
    grab: bool = True,
    grab_immediately: bool = False,
    grab_timeout: float = 2000,
    on_connect_timeout: float = 2000,
    model: str = ...,
    layout: str = ...,
    variant: str = ...,
    options: str = ...,
) -> Reader
```

All arguments are keyword-only.

**Raises**

- `TypeError`: unknown keyword argument, invalid filter, a non-`str` `name`,
  `grab`/`grab_immediately` not a bool, or a timeout that isn't a number.
- `ValueError`: `grab=False, grab_immediately=True`, unknown `kind` in a dict filter, a negative timeout
  or an invalid keyboard layout.
- `DeviceError`: devices match but none could be opened (the first error; subclass by errno), e.g.
  `DevicePermissionError` (see [Running without root](/map2/guides/secure-setup/)) or `DeviceBusy`. A missing
  permission raises after about 1.5 seconds, because udev may grant it a moment after the device appears.

Devices that fail to open later (hotplugged, or while others worked) are reported through the `logging`
logger `"map2"`. The Reader keeps trying to open them, so a busy device works once the other program lets go of
it.

## Options

### `filter`

- Type: `DeviceFilter | None` (`str | re.Pattern | DeviceMatcher | Callable[[DeviceInfo], object]`, or a
  list/tuple of those)
- Default: `None` (no devices)

Which devices to read. This is the only way to select devices; see
[Choosing devices](/map2/guides/devices/#filter) for a walkthrough.

- `str`: a device path, e.g. `"/dev/input/event3"`. Not a regular expression. Symlinks such as
  `/dev/input/by-id/...` are followed each time a device is plugged in, so the filter keeps matching when the
  device gets another event number.
- `re.Pattern`: searched (`re.search`) in the device name.
- `dict` ([`DeviceMatcher`](/map2/reference/map2/#type-aliases)): every given key must match. Values are
  an exact `str` or an `re.Pattern`, an `int` for `vendor`/`product`/`bustype`, a device kind for `kind`.

  | Key | Matches |
  | --- | --- |
  | `path` | the device node, e.g. `/dev/input/event3` |
  | `name` | the device name, e.g. `"Keychron K2"` |
  | `phys` | the physical location, e.g. `"usb-0000:00:14.0-2/input0"` |
  | `uniq` | the unique id (serial or Bluetooth address), if any |
  | `vendor`, `product`, `bustype` | USB/Bluetooth ids, e.g. `{"vendor": 0x046d}` |
  | `kind` | one of `keyboard`, `key`, `mouse`, `touchpad`, `touchscreen`, `tablet`, `tablet_pad`, `joystick`, `pointingstick`, `trackball`, `switch`, `accelerometer` |
  | `properties` | a dict of udev properties, e.g. `{"ID_INPUT_KEYBOARD": "1"}` |

- callable: called with a [DeviceInfo](/map2/reference/device/#deviceinfo) before the device is opened;
  return a truthy value to use it. A filter that raises counts as "no match" (and is reported).
- a non-empty list/tuple of the above: a device is used if **any** of them matches.

Unknown dict keys and an empty dict raise `TypeError`. `None` (the default) opens no devices: the
Reader only emits what you [`send()`](#send).

```python
import re
import map2

reader = map2.Reader(filter=[
    {"name": re.compile("My Keyboard"), "vendor": 0x046d},
    lambda info: "mouse" in info.kind,
])
```

### `name`

- Type: `str`
- Default: an automatic name (`"Reader 1"`, ...)

Name of this node, used in error messages. It is not a device filter: to match devices by name use
`filter=re.compile(...)` or `filter={"name": ...}`.

### `grab`

- Type: `bool`
- Default: `True`

Grab the devices, so only map2 sees their events. The grab waits until no key is held on the device
(at most [`grab_timeout`](#grab_timeout)), so a key held while the script starts (Enter in the
terminal) doesn't get stuck. `False`: read-only, events are not consumed and other programs still
receive them; don't link such a Reader to a Writer, or keys arrive twice.

```python
import map2

# read-only hotkeys: the desktop still gets every key
watch = map2.Reader(filter={"kind": "keyboard"}, grab=False)
hotkeys = map2.Mapper()
watch.link_to(hotkeys)
hotkeys.map("^!t", lambda key, state: print("ctrl+alt+t", state))
map2.wait()
```

### `grab_immediately`

- Type: `bool`
- Default: `False`

Grab right away instead of waiting until no key is held on the device. `grab=False,
grab_immediately=True` raises `ValueError`.

### `grab_timeout`

- Type: `float` (milliseconds)
- Default: `2000`

How long a grab waits for the keys held on a device to be released. If a key is still down then,
map2 logs a warning and grabs anyway. Applies to every device of this Reader, also ones that connect
later, and to [`grab()`](#grab-1).

```python
import map2

# give yourself more time to let go of Enter after starting the script
reader = map2.Reader(filter={"kind": "keyboard"}, grab_timeout=5000)
```

### `on_connect_timeout`

- Type: `float` (milliseconds)
- Default: `2000`

How long a device's events are held back while the [`on_connect`](#on_connect) callback runs.
If it hasn't returned by then, map2 logs a warning and starts delivering the events anyway (the
callback keeps running).

### `model`, `layout`, `variant`, `options`

- Type: `str`
- Default: the [`map2.default()`](/map2/reference/map2/#default) values

XKB keyboard layout used to parse [`send()`](#send) sequences.

## Properties

### `devices`

- Type: `list[Device]`

The devices currently open by this reader (live [Device](/map2/reference/device/) objects).

### `closed`

- Type: `bool`

Whether `close()` was called (or map2 shut down).

### `name`

- Type: `str`

The node name (`name=`, or an automatic one).

### `next`

- Type: `list[DestinationNode]`

The nodes this reader is linked to (a new list; change links with [`link_to`](#link_to)/
[`unlink_to`](#unlink_to)).

### `pressed_keys`

- Type: `frozenset[str]`

Keys currently held on any of the reader's devices, as canonical names, e.g.
`frozenset({"left_ctrl", "a"})`.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")

print([device.name for device in reader.devices])
print(reader.pressed_keys, reader.is_pressed("left_shift"))
```

## Methods

### `on_connect`

```py
on_connect(handler: Callable[[Device], object] | None) -> None
```

Sets the callback for devices that connect. It is called right away for devices that are already connected.
Device events are held back until it returns (at most [`on_connect_timeout`](#on_connect_timeout)), so you can
link the device first. Inside it, `device.grab()`, `device.ungrab()` and `device.send()` work and take effect
before the first event is delivered (for example `Reader(grab=False)` plus `device.grab()` for the devices you
want).

Returning `False` (exactly `False`) rejects the device, whether it was already open or connects later:
it is released, ungrabbed and closed, and `on_disconnect` isn't called for it. See
[per-device routing](/map2/guides/devices/#per-device-routing) for per-device mappings.

**Parameters**

- `handler` (`Callable[[Device], object] | None`): called as `handler(device)`. `None` removes it.

**Raises**

- `TypeError`: `handler` is neither callable nor `None`, or is an `async` function.

```python
import map2

keyboards = map2.Reader(filter={"kind": "keyboard"})
out = map2.Writer()
laptop, external = map2.Mapper(), map2.Mapper()
laptop.link_to(out)
external.link_to(out)

def route(device):
    if device.name == "My Keyboard":
        device.link_to(external)
    else:
        device.link_to(laptop)

keyboards.on_connect(route)
map2.wait()
```

### `on_disconnect`

```py
on_disconnect(handler: Callable[[Device], object] | None) -> None
```

Sets the callback for devices that disconnect. Releases for keys held on the device have already been sent
when it runs. Closing the Reader disconnects its devices too, so it also runs then, but not for a device that
`on_connect` wasn't called for because of the close.

**Parameters**

- `handler` (`Callable[[Device], object] | None`): called as `handler(device)`. `None` removes it.

**Raises**

- `TypeError`: `handler` is neither callable nor `None`, or is an `async` function.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
reader.on_disconnect(lambda device: print("unplugged:", device.name))
```

### `link_to`

```py
link_to(target: DestinationNode) -> None
```

Links this reader's output to `target`. Links apply to all current and future devices.

**Parameters**

- `target` (`DestinationNode`): the mapper or [Writer](/map2/reference/writer/) to send events to.

**Raises**

- `TypeError`: `target` is not a destination node.

### `unlink_to`

```py
unlink_to(target: DestinationNode) -> bool
```

Removes the link to `target`.

**Parameters**

- `target` (`DestinationNode`): the node to unlink.

**Returns**

`True` if the link existed.

**Raises**

- `TypeError`: `target` is not a destination node.

### `unlink_to_all`

```py
unlink_to_all() -> None
```

Removes all outgoing links.

### `unlink_all`

```py
unlink_all() -> None
```

Removes all links (same as [`unlink_to_all`](#unlink_to_all)).

```python
import map2

reader, first, second = map2.Reader(), map2.Mapper(), map2.Mapper()

reader.link_to(first)
reader.unlink_to(first)
reader.link_to(second)
print(reader.next)       # [<Mapper ...>]
reader.unlink_to_all()
```

### `insert_after`

```py
insert_after(target: AnyMapper) -> None
```

Inserts a mapper between this reader and the nodes it is linked to.

**Parameters**

- `target` (`AnyMapper`): the mapper to insert.

**Raises**

- `TypeError`: `target` is not a mapper.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
writer = map2.Writer(clone_from=reader)
reader.link_to(writer)

# reader -> mapper -> writer
mapper = map2.Mapper()
reader.insert_after(mapper)
```

### `send`

```py
send(val: str) -> None
```

Emits a key sequence on this reader's output, as if a device sent it.

**Parameters**

- `val` (`str`): the [key sequence](/map2/guides/keys-and-sequences/) to send.

**Raises**

- `ParseError`: invalid key sequence.
- `NodeClosed`: the reader was closed.

```python
import map2

reader = map2.Reader()
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer()])

reader.send("{ctrl down}a{ctrl up}")
```

### `is_pressed`

```py
is_pressed(key: str) -> bool
```

Checks whether a key is held on any of the reader's devices.

**Parameters**

- `key` (`str`): a key name such as `"a"` or `"left_ctrl"`. A name without a side (`"ctrl"`) matches either
  side. Characters such as `"!"` don't work.

**Returns**

`True` if the key is held.

**Raises**

- `ParseError`: unknown key name.
- `ValueError`: `key` is not a key or button.

### `grab`

```py
grab(*, immediately: bool = False) -> None
```

Grabs every device, once no key is held on it (at most [`grab_timeout`](#grab_timeout) later). Devices
connecting later are grabbed the same way.

**Parameters**

- `immediately` (`bool`, default `False`): grab right away instead of waiting until no key is held.

**Raises**

- `DeviceError`: grabbing a device failed, e.g. `DeviceBusy`.

### `ungrab`

```py
ungrab(release: bool = True) -> None
```

Ungrabs every device. Devices connecting later are not grabbed. Events keep flowing to the linked nodes
(read-only).

**Parameters**

- `release` (`bool`, default `True`): first release the keys that are held.

**Raises**

- `DeviceError`: ungrabbing a device failed.

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer(clone_from=reader)])

# ctrl+alt+p pauses the remapping: the desktop gets the keyboard back
def pause(key, state):
    if state == "down":
        reader.ungrab()

mapper.map("^!p", pause)
```

### `close`

```py
close(timeout: float = 1000) -> None
```

Stops reading: releases keys held on the devices, ungrabs and closes them, and stops watching for new
devices. The Reader's links are removed once the releases went out. Calling it again does nothing. A Reader stays alive until `close()` or shutdown even
without a variable holding it.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most for the releases to go out.
  Past it the Reader finishes closing in the background. In a callback `close()` returns at once.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")

reader.close()        # the keyboard works normally again
print(reader.closed)  # True
```
