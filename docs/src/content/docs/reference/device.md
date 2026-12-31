---
title: Device
description: Device (one open input device), DeviceInfo (a device description) and list_devices().
sidebar:
  order: 4
---

A `Device` is one open input device node (`/dev/input/eventN`) for one connection. Most scripts get
their devices from a [Reader](/map2/reference/reader/) (`reader.devices` and the hotplug callbacks);
[`Device.open()`](#deviceopen) opens a single
device directly. A Device is a link source: linking it routes only this device's events. A
`DeviceInfo` describes a device without opening it. See [Choosing devices](/map2/guides/devices/).

Use your own device in the filters below.

```python
import re
import map2

# list devices without opening them
for info in map2.list_devices({"kind": "keyboard"}):
    print(info.path, info.name, hex(info.vendor), hex(info.product))

# open exactly one device (raises if none or several match)
keyboard = map2.Device.open(re.compile("My Keyboard"))
map2.link([keyboard, map2.Mapper(), map2.Writer(clone_from=keyboard)])

print(keyboard.pressed_keys)
map2.wait()
```

## `list_devices`

```py
map2.list_devices(filter: DeviceFilter | None = None) -> list[DeviceInfo]
```

Lists the input devices present right now, without opening them. Also listed with the other
[module functions](/map2/reference/map2/#list_devices).

**Parameters**

- `filter` (`DeviceFilter | None`, default `None`): same forms as
  [`Reader(filter=...)`](/map2/reference/reader/#filter). `None` lists every device.

**Returns**

The matching devices as [DeviceInfo](#deviceinfo) objects.

**Raises**

- `TypeError`: invalid filter or unknown keyword argument (there are no `name=`/`kind=`/`vendor=`/
  `product=`/`path=` shortcuts; use `filter`).
- `ValueError`: unknown device `kind` in a dict filter.
- `BackendUnavailable`: input devices can't be listed.

```python
import map2

print(map2.list_devices())
mice = map2.list_devices({"kind": "mouse"})
```

## `DeviceInfo`

```py
class DeviceInfo: ...  # not constructible from Python
```

Read-only description of an input device node; no need to open it. Returned by `list_devices()`,
[`Watcher.devices`](/map2/reference/watcher/#devices) and [`Device.info`](#info), and passed to filter
callables and Watcher callbacks. Hashable and comparable.

```python
import map2

info = map2.list_devices("/dev/input/by-id/my-keyboard")[0]
print(info.name, info.kind, info.vendor)
```

### Properties

| Property | Type | Description |
| --- | --- | --- |
| `path` | `str` | Device node, e.g. `"/dev/input/event3"`. |
| `sys_path` | `str` | sysfs path of the event node. |
| `name` | `str \| None` | Device name, e.g. `"Keychron K2"`. |
| `phys` | `str \| None` | Physical location reported by the kernel, e.g. `"usb-0000:00:14.0-1/input0"`. |
| `uniq` | `str \| None` | Unique identifier (e.g. a serial or Bluetooth address), if any. |
| `vendor` | `int` | USB/Bluetooth vendor id. |
| `product` | `int` | Product id. |
| `bustype` | `int` | Bus type (e.g. 3 = USB, 5 = Bluetooth). |
| `version` | `int` | Device version. |
| `kind` | `frozenset[str]` | Device kinds, e.g. `frozenset({"keyboard", "key"})`. |
| `physical_id` | `str` | Groups the nodes of one physical device. |
| `properties` | `dict[str, str]` | udev properties of the node and its parents. |
| `capabilities` | `DeviceCapabilities` | Supported event codes: `{"keys": [...], "rel": [...], "abs": [...], "sw": [...]}`. |

## `Device`

```py
class Device: ...  # not constructible from Python
```

Obtained from [`Reader.devices`](/map2/reference/reader/#devices),
[`Reader.on_connect`](/map2/reference/reader/#on_connect) callbacks or `Device.open()`.

### `Device.open`

```py
Device.open(
    filter: DeviceFilter | None = None,
    *,
    grab: bool = True,
    grab_immediately: bool = False,
    grab_timeout: float = 2000,
) -> Device
```

Static method that opens exactly one device matching `filter`. Not hotplug-aware: the Device ends when the
device is unplugged; use a Reader to follow re-plugs. See [Choosing devices](/map2/guides/devices/#filter).

**Parameters**

- `filter` (`DeviceFilter | None`): which device to open (required). Same forms as
  [`Reader(filter=...)`](/map2/reference/reader/#filter).
- `grab` (`bool`, default `True`): grab the device. `False` is read-only: its events still reach other
  programs.
- `grab_immediately` (`bool`, default `False`): grab right away instead of waiting until no key is held.
- `grab_timeout` (`float`, default `2000`): milliseconds a grab waits for held keys to be released before it
  grabs anyway, for this call and later [`grab()`](#grab) calls. Like
  [`Reader(grab_timeout=...)`](/map2/reference/reader/#grab_timeout).

**Returns**

The opened `Device`.

**Raises**

- `TypeError`: no filter given, invalid filter, unknown keyword argument, `grab`/`grab_immediately`
  not a bool (e.g. a grab mode string such as `"immediate"`), or `grab_timeout` not a number.
- `DeviceNotFound`: no device matches.
- `ValueError`: several devices match (the message lists them), unknown `kind` in a dict filter,
  `grab=False, grab_immediately=True`, or a negative `grab_timeout`.
- `DeviceError`: opening or grabbing failed (subclass by errno).
- `BackendUnavailable`: input devices can't be listed.

```python
import map2

mouse = map2.Device.open("/dev/input/by-id/my-mouse", grab=False)
print(mouse.name, mouse.grabbed)
```

### Properties

All [DeviceInfo properties](#properties) (`path`, `sys_path`, `name`, `phys`, `uniq`, `vendor`,
`product`, `bustype`, `version`, `kind`, `physical_id`, `properties`, `capabilities`), plus:

#### `info`

- Type: `DeviceInfo`

The device's DeviceInfo.

#### `connected`

- Type: `bool`

`False` once the device was unplugged or closed (final).

#### `grabbed`

- Type: `bool`

Whether map2 currently holds an exclusive grab on the device.

#### `source_id`

- Type: `int`

Id of this connection, as seen by mappers.

#### `pressed_keys`

- Type: `frozenset[str]`

Keys currently held on the device (forwarded or not), canonical names, e.g.
`frozenset({"left_ctrl", "a"})`.

#### `next`

- Type: `list[DestinationNode]`

The nodes this device is linked to (a new list; change links with [`link_to`](#link_to)/
[`unlink_to`](#unlink_to)).

```python
import map2

keyboard = map2.Device.open("/dev/input/by-id/my-keyboard")

print(keyboard.connected, keyboard.grabbed, keyboard.source_id)
print(keyboard.pressed_keys, keyboard.is_pressed("left_ctrl"))
```

### Methods

#### `is_pressed`

```py
is_pressed(key: str) -> bool
```

Checks whether a key is held on the device.

**Parameters**

- `key` (`str`): a key name such as `"a"` or `"left_ctrl"`. A name without a side (`"ctrl"`) matches either
  side. Characters such as `"!"` don't work.

**Returns**

`True` if the key is held.

**Raises**

- `ParseError`: unknown key name.
- `ValueError`: `key` is not a key or button.

#### `abs_value`

```py
abs_value(axis: str) -> int | None
```

Reads the last value of an absolute axis.

**Parameters**

- `axis` (`str`): the axis name, e.g. `"X"` or `"HAT0X"`.

**Returns**

The value, or `None` if the device has no such axis.

**Raises**

- `ValueError`: unknown axis name.

```python
import map2

pad = map2.Device.open("/dev/input/by-id/my-gamepad", grab=False)
print(pad.abs_value("X"))  # None if the device has no X axis
```

#### `grab`

```py
grab(*, immediately: bool = False) -> None
```

Grabs the device, so other programs stop receiving its events. By default the grab waits until no key
is held on the device, but no longer than the `grab_timeout` given to `Device.open()` or the Reader
(2000 ms by default). Events are still forwarded meanwhile, so keys held now release correctly. Does nothing
if the device is already grabbed.

**Parameters**

- `immediately` (`bool`, default `False`): grab right away instead of waiting until no key is held.

**Raises**

- `DeviceError`: grabbing failed, e.g. `DeviceBusy`.

#### `ungrab`

```py
ungrab(release: bool = True) -> None
```

Ungrabs the device. Events keep being read and forwarded (like `grab=False`).

**Parameters**

- `release` (`bool`, default `True`): first release the keys map2 forwarded as held.

**Raises**

- `DeviceError`: ungrabbing failed.

```python
import map2

keyboard = map2.Device.open("/dev/input/by-id/my-keyboard", grab=False)
keyboard.grab()    # other programs stop seeing its keys
keyboard.ungrab()  # and see them again
```

#### `close`

```py
close(timeout: float = 1000) -> None
```

Stops reading: releases held keys, ungrabs and closes the device. Calling it again does nothing.

**Parameters**

- `timeout` (`float`, default `1000`): how many milliseconds to wait at most. In a callback `close()`
  returns at once.

#### `on_disconnect`

```py
on_disconnect(callback: Callable[[Device], object] | None) -> None
```

Sets a callback that runs once the device disconnects, after its keys were released.

**Parameters**

- `callback` (`Callable[[Device], object] | None`): called as `callback(device)`. `None` removes it.

**Raises**

- `TypeError`: `callback` is neither callable nor `None`, or is an `async` function.

```python
import map2

keyboard = map2.Device.open("/dev/input/by-id/my-keyboard")

keyboard.on_disconnect(lambda device: print(device.name, "is gone"))
```

#### `send`

```py
send(val: str) -> None
```

Injects a key sequence as if this device sent it. Characters use the Reader's layout. A device opened with
`Device.open()` uses the [`map2.default()`](/map2/reference/map2/#default) layout.

**Parameters**

- `val` (`str`): the [key sequence](/map2/guides/keys-and-sequences/) to send.

**Raises**

- `ParseError`: invalid key sequence.
- `DeviceDisconnected`: the device was closed or unplugged.

#### `link_to`

```py
link_to(target: DestinationNode) -> None
```

Links this device's output to `target`. Only this device's events take that route;
nodes linked to its Reader still get them too. See
[Per-device routing](/map2/guides/devices/#per-device-routing) and [Routing](/map2/guides/routing/).

**Parameters**

- `target` (`DestinationNode`): the mapper or [Writer](/map2/reference/writer/) to send events to.

**Raises**

- `TypeError`: `target` is not a destination node.

#### `unlink_to`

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

#### `unlink_to_all`

```py
unlink_to_all() -> None
```

Removes all outgoing links.

```python
import map2

keyboard = map2.Device.open("/dev/input/by-id/my-keyboard")

mapper, writer = map2.Mapper(), map2.Writer()
keyboard.link_to(mapper)
mapper.link_to(writer)

keyboard.send("hello")      # goes through the mapper
print(keyboard.next)        # [<Mapper ...>]
keyboard.unlink_to(mapper)
keyboard.close()
```
