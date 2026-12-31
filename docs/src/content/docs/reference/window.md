---
title: Window
description: Calls functions when the active window changes (Hyprland, X11, Sway and other wlroots-based compositors).
sidebar:
  order: 13
---

A `Window` watches the desktop's active window and calls your functions when it changes, typically
to switch mappings per application. It works on Hyprland, X11 and Wayland compositors with the
`wlr-foreign-toplevel-management` protocol (Sway, river, Wayfire, labwc, niri, ...); elsewhere
`map2.Window()` raises `BackendUnavailable`. Callbacks run one at a time, in order, on a map2
thread, and may call any map2 method. See [Per-application mappings](/map2/guides/windows/).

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

**Raises**

- `BackendUnavailable`: unsupported desktop/platform.
- `TypeError`: any keyword argument (there are none).

## Options

None.

## Callbacks

Callbacks registered with [`on()`](#on) get a `WindowInfo` dict:

| Key | Description |
| --- | --- |
| `class` | The window class (application id), e.g. `"firefox"`. |
| `instance` | The instance name (X11 only, empty on Hyprland and wlroots-based compositors). |
| `title` | The window title. |

If a callback raises, the error is reported (see [`map2.on_error`](/map2/reference/map2/#on_error))
and map2 keeps running.

## Methods

### `on`

```py
on(
    event: Literal["focus", "blur"],
    callback: Callable[[WindowInfo], object],
) -> WindowSubscription
```

Calls a function when the active window changes:

- `"focus"`: a window got focus, or the title of the focused window changed. A new focus callback is
  also called right away with the current window.
- `"blur"`: focus moved to no window (e.g. the last window was closed). The callback gets the window that
  lost focus.

**Parameters**

- `event` (`Literal["focus", "blur"]`): which change to react to, see above.
- `callback` (`Callable[[WindowInfo], object]`): called as `callback(info)` with the [dict described
  above](#callbacks).

**Returns**

A subscription object for [`off()`](#off) (opaque; its runtime type is `WindowSubscription`).

**Raises**

- `ValueError`: unknown `event`.
- `TypeError`: `callback` is not callable, or is an `async` function.
- `NodeClosed`: the window watcher was closed.

```python
import map2

window = map2.Window()

def on_blur(info):
    print("no window is focused any more, the last one was", info["class"])

subscription = window.on("blur", on_blur)
```

### `off`

```py
off(subscription: WindowSubscription) -> None
```

Removes a subscription, so its callback isn't called any more.

**Parameters**

- `subscription` (`WindowSubscription`): the object returned by [`on()`](#on). A
  subscription of another Window is ignored.

**Raises**

- `NodeClosed`: the window watcher was closed.

```python
import map2

window = map2.Window()
subscription = window.on("focus", lambda info: print(info["title"]))
window.off(subscription)
```

### `close`

```py
close() -> None
```

Stops watching the active window. Calling it again does nothing.

```python
import map2

window = map2.Window()
window.on("focus", lambda info: print(info["class"]))
window.close()  # no more calls
```
