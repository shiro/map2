---
title: Watcher
description: Reports input devices as they connect and disconnect, without opening or grabbing them.
sidebar:
  order: 4
---

A `Watcher` reports input devices as they are plugged in and out, **without** opening or grabbing them.
Use it for scripts that react to hardware (set things up when a gamepad connects, log devices, ...). To
read events, use a [Reader](/map2/reference/reader/). See [Devices](/map2/guides/devices/).

```python
import map2

watcher = map2.Watcher(filter={"kind": "keyboard"})

watcher.on_connect(lambda info: print("plugged in:", info.name, info.path))
watcher.on_disconnect(lambda info: print("unplugged:", info.name))

map2.wait()
```

```py
map2.Watcher(
    *,
    filter: DeviceFilter | None = None,
    name: str = ...,
    filters: DeviceFilter | None = None,
) -> Watcher
```

Without filters it reports every input device.

Raises:

- `TypeError`: unknown keyword argument (including the removed `kind=`/`vendor=`/`product=`/`path=`
  shortcuts and `node_name=`), invalid filter or a non-`str` `name`.
- `ValueError`: unknown `kind` in a dict filter.

## Options

### `filter`

- Type: `DeviceFilter | None`
- Default: `None` (every input device)

Which devices to report; same forms as [`Reader(filter=...)`](/map2/reference/reader/#filter) (see
[Devices](/map2/guides/devices/#filter)).

### `name`

- Type: `str`
- Default: an automatic name (`"Watcher 1"`, ...)

Name of this watcher, used in error messages (not a device filter).

### `filters`

- Type: `DeviceFilter | None`
- Default: `None`

Deprecated alias of [`filter`](#filter).

## Properties

### `devices`

- Type: `list[DeviceInfo]`

The matching devices currently present ([DeviceInfo](/map2/reference/device/#deviceinfo) objects).

```python
import map2

watcher = map2.Watcher(filter={"kind": "mouse"})
print([info.name for info in watcher.devices])
```

### `name`

- Type: `str`

The watcher's name (`name=`, or an automatic one).

### `closed`

- Type: `bool`

Whether `close()` was called (or map2 shut down).

## Methods

### `on_connect(handler)`

Sets the callback `handler(info)` for devices that connect, and calls it right away for devices already
present. `None` removes it.

Raises:

- `TypeError`: `handler` is neither callable nor `None`.

### `on_disconnect(handler)`

Sets the callback `handler(info)` for devices that disconnect. `None` removes it.

Raises:

- `TypeError`: `handler` is neither callable nor `None`.

### `close()`

Stops watching. Idempotent.
