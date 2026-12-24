---
title: Window
description: Calls functions when the active window changes (Hyprland and X11).
sidebar:
  order: 12
---

A `Window` watches the desktop's active window and calls your functions when it changes, typically to
switch mappings per application. It works on Hyprland and X11; elsewhere `map2.Window()` raises
`BackendUnavailable`. Callbacks run one at a time, in order, on a map2 thread, and may call any map2
method. See [Windows](/map2/guides/windows/).

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
map2.link([reader, mapper, map2.Writer(clone_from=reader)])

window = map2.Window()

def on_focus(info):
    mapper.clear_mappings()
    if info["class"] == "firefox":
        mapper.map_key("^j", "^tab")   # ctrl+j: next tab, in Firefox only

window.on("focus", on_focus)
map2.wait()
```

```py
map2.Window() -> Window
```

Raises:

- `BackendUnavailable`: unsupported desktop/platform.
- `TypeError`: any keyword argument (there are none).

## Options

None.

## Callbacks

Callbacks registered with [`on()`](#onevent-callback) get a `WindowInfo` dict:

| Key | Description |
| --- | --- |
| `class` | The window class (application id), e.g. `"firefox"`. |
| `instance` | The instance name (X11 only, empty on Hyprland). |
| `title` | The window title. |

If a callback raises, the error is reported (see [`map2.on_error`](/map2/reference/map2/#on_errorhandler))
and map2 keeps running.

## Methods

### `on(event, callback)`

Calls `callback(window)` on `"focus"` or `"blur"`:

- `"focus"`: a window got focus. A new focus callback is also called right away with the current window.
- `"blur"`: focus moved to no window (e.g. the last window was closed). The callback gets the window that
  lost focus.

Returns a subscription object for [`off()`](#offsubscription) (opaque; its runtime type is
`WindowSubscription`).

Raises:

- `ValueError`: unknown `event`.
- `TypeError`: `callback` is not callable.
- `NodeClosed`: the window watcher was closed.

```python
import map2

window = map2.Window()

def on_blur(info):
    print("no window is focused any more, the last one was", info["class"])

subscription = window.on("blur", on_blur)
```

### `off(subscription)`

Removes a subscription returned by `on()`.

Raises:

- `NodeClosed`: the window watcher was closed.

```python
import map2

window = map2.Window()
subscription = window.on("focus", lambda info: print(info["title"]))
window.off(subscription)
```

### `close()`

Stops watching the active window. Idempotent.

### `on_window_change(callback)`

Deprecated: use `on("focus", callback)` (emits `DeprecationWarning`). As in map2 2.x, `callback` gets the
window class (a `str`), not the window dict. Returns a subscription.

### `remove_on_window_change(subscription)`

Deprecated: use `off(subscription)` (emits `DeprecationWarning`).
