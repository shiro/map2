---
title: Watcher
description: Reports input devices as they connect and disconnect, without opening or grabbing them.
sidebar:
  order: 5
---

A `Watcher` reports input devices as they are plugged in and out, **without** opening or grabbing them.
Use it for scripts that react to hardware (set things up when a gamepad connects, log devices, ...). To
read events, use a [Reader](/map2/reference/reader/). See [Choosing devices](/map2/guides/devices/).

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
) -> Watcher
```

Without filters it reports every input device.

**Raises**

- `TypeError`: unknown keyword argument, invalid filter or a non-`str` `name`.
- `ValueError`: unknown `kind` in a dict filter.

## Options

### `filter`

- Type: `DeviceFilter | None`
- Default: `None` (every input device)

Which devices to report; same forms as [`Reader(filter=...)`](/map2/reference/reader/#filter) (see
[Choosing devices](/map2/guides/devices/#filter)).

### `name`

- Type: `str`
- Default: an automatic name (`"Watcher 1"`, ...)

Name of this watcher, used in error messages (not a device filter).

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

### `on_connect`

```py
on_connect(handler: Callable[[DeviceInfo], object] | None) -> None
```

Sets the callback for devices that connect, and calls it right away for devices already present.

**Parameters**

- `handler` (`Callable[[DeviceInfo], object] | None`): called as `handler(info)` with a
  [DeviceInfo](/map2/reference/device/#deviceinfo). `None` removes it.

**Raises**

- `TypeError`: `handler` is neither callable nor `None`, or is an `async` function.

### `on_disconnect`

```py
on_disconnect(handler: Callable[[DeviceInfo], object] | None) -> None
```

Sets the callback for devices that disconnect.

**Parameters**

- `handler` (`Callable[[DeviceInfo], object] | None`): called as `handler(info)` with a
  [DeviceInfo](/map2/reference/device/#deviceinfo). `None` removes it.

**Raises**

- `TypeError`: `handler` is neither callable nor `None`, or is an `async` function.

### `close`

```py
close() -> None
```

Stops watching. Calling it again does nothing.

```python
import map2

watcher = map2.Watcher()
watcher.close()
print(watcher.closed)  # True
```
