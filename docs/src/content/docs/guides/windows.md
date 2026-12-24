---
title: Per-application mappings
description: React to the focused window with map2.Window and switch mappings per application.
sidebar:
  order: 14
---

`map2.Window` watches which window has the focus and calls your functions when that changes. The
usual use is per-application mappings: one set of mappings in the browser, another in the terminal.

```python title="window.py"
import map2

window = map2.Window()

def on_focus(info):
    print(f"focused: {info['class']} - {info['title']}")

def on_blur(info):
    print(f"no window focused any more (last one: {info['class']})")

window.on("focus", on_focus)
window.on("blur", on_blur)

map2.wait()
```

## Supported desktops

`Window` picks a backend from the environment when you create it:

| Desktop | Detected by |
| --- | --- |
| Hyprland | `HYPRLAND_INSTANCE_SIGNATURE` is set |
| X11 (any window manager) | `DISPLAY` is set and either `WAYLAND_DISPLAY` isn't set or `XDG_SESSION_TYPE=x11` |

Elsewhere (GNOME and KDE Plasma on Wayland, Sway, a plain TTY) the constructor raises
[`map2.BackendUnavailable`](/map2/guides/errors/). The message shows the session variables it saw.
Under a Wayland session `DISPLAY` usually points at XWayland, which only sees X11 applications, so
it isn't used.

If you run the script as a systemd service or as another user, these environment variables must
still be set (see [autostart](/map2/guides/autostart/)).

To keep a script usable everywhere, make window support optional:

```python
import map2

try:
    window = map2.Window()
except map2.BackendUnavailable as e:
    print("per-application mappings disabled:", e)
    window = None

map2.wait()
```

## Events

`on(event, callback)` registers `callback(info)` and returns a subscription:

- `"focus"`: a window got the focus. A new focus callback is also called **right away** with the
  current window, so you don't need special code for the window that is focused when the script
  starts.
- `"blur"`: the focus moved to no window, e.g. you closed the last window on a workspace. The
  callback gets the window that lost the focus.

`info` is a dict:

| Key | Value |
| --- | --- |
| `class` | the application id, e.g. `"firefox"`, `"kitty"` (on X11 the `WM_CLASS` class) |
| `instance` | the `WM_CLASS` instance on X11; empty on Hyprland |
| `title` | the window title |

Other event names raise `ValueError`, and a callback that isn't callable raises `TypeError`.

Callbacks run one at a time, in order, on a map2 thread. They may call any map2 method, e.g.
change mappings. An exception in a callback is reported like other background errors (see
[errors](/map2/guides/errors/)) and the watcher keeps running.

### Unsubscribing and closing

```python
import map2

window = map2.Window()
subscription = window.on("focus", lambda info: print(info["class"]))

window.off(subscription)  # this callback stops
window.close()            # stop watching entirely; idempotent

try:
    window.on("focus", print)
except map2.NodeClosed:
    print("the window watcher is closed")
```

You don't need to unsubscribe or close before exiting. map2 does that at shutdown.

## Switching mappings per application

Mappers can save their mappings with `snapshot()` and restore them with `snapshot(saved)`. Build one
snapshot per application, then swap them on focus:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

# mappings everywhere
mapper.map("capslock", "{esc}")
default = mapper.snapshot()

# extra mappings in Firefox: alt+h/l go back/forward
mapper.map("!h", "{alt down}{left}{alt up}")
mapper.map("!l", "{alt down}{right}{alt up}")
firefox = mapper.snapshot()

# in the terminal: ctrl+q does nothing (no accidental quits)
mapper.snapshot(default)
mapper.nop("^q")
terminal = mapper.snapshot()

per_app = {"firefox": firefox, "kitty": terminal}

def on_focus(info):
    mapper.snapshot(per_app.get(info["class"], default))

def on_blur(info):
    mapper.snapshot(default)

window = map2.Window()
window.on("focus", on_focus)
window.on("blur", on_blur)

map2.wait()
```

Restoring a snapshot replaces the mappings in one step, so no event sees half of the old and half of
the new mappings. Keys held at the moment of the switch still release correctly: the release follows
whatever the press did. Every mapper type has `snapshot()`; you can swap a ModifierMapper,
ChordMapper or TextMapper in the same way.

To find the class of an application, run the first script on this page and focus the window.

:::tip
To switch whole mapper chains instead of mappings, re-link nodes in the focus callback with
`link_to()`/`unlink_to()` (see [routing](/map2/guides/routing/)). Snapshots are simpler when only
the mappings differ.
:::

## Deprecated: `on_window_change`

map2 2.x had `window.on_window_change(callback)`. It still works but emits a `DeprecationWarning`.
As in 2.x, its callback gets the window **class as a string**, not the dict. Replace it with
`on("focus", ...)`:

```py
# 2.x
window.on_window_change(lambda cls: print(cls))
# 3.x
window.on("focus", lambda info: print(info["class"]))
```

`remove_on_window_change(subscription)` is likewise replaced by `off(subscription)`.

## See also

- [Window reference](/map2/reference/window/)
- Examples: [active window](/map2/examples/active-window/),
  [window focus/blur](/map2/examples/window-focus-blur/)
