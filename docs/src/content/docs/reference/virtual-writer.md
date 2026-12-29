---
title: VirtualWriter
description: Types arbitrary text through the Wayland virtual-keyboard protocol.
sidebar:
  order: 12
---

A `VirtualWriter` types text through the Wayland compositor's virtual-keyboard protocol
(`zwp_virtual_keyboard_v1`). Unlike a [Writer](/map2/reference/writer/) it doesn't simulate a physical
device, so it can type any character, not just the keys of a layout, and it needs no uinput access. It
works on wlroots-based compositors (Sway, Hyprland, ...). It is not a node: it can't be linked. See
[Writing output](/map2/guides/writing-output/).

The examples need such a compositor, so they aren't run as part of the docs tests.

```py
import map2

writer = map2.VirtualWriter()

writer.send("hello world")
# any character works
writer.send("∇⋅∇ψ = ρ")
```

```py
map2.VirtualWriter() -> VirtualWriter
```

Raises:

- `BackendUnavailable`: no Wayland compositor, or it lacks `zwp_virtual_keyboard_v1`.
- `TypeError`: any keyword argument (there are none).

## Options

None.

## Methods

### `send(val)`

Types `val` through the compositor's virtual-keyboard protocol. `val` is literal text (each character is
typed), not a key sequence: `"{enter}"` types the braces and the word. It connects again if the compositor
was restarted.

Raises:

- `BackendUnavailable`: the compositor is gone.
- `Error`: typing failed, also because the connection broke meanwhile. The first part of `val` may have been
  typed.

```py
import map2

writer = map2.VirtualWriter()
text = map2.TextMapper()
text.map(":shrug", lambda: writer.send("¯\\_(ツ)_/¯"))
```
