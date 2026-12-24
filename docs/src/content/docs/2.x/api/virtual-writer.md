---
title: Virtual Writer
description: VirtualWriter | map2 API documentation
sidebar:
  order: 7
slug: 2.x/api/virtual-writer
---

```python
import map2

writer = map2.VirtualWriter()

# send any text
writer.send("hello world")
# including really weird characters
writer.send("∇⋅∇ψ = ρ")
```

Creates a virtual output device that is able to type any text. It's different from a regular
[Writer](/map2/2.x/api/writer/) in that it doesn't simulate a physical device, but rather sends text directly to the
desktop environment.

Supported on:

* ✅ Hyprland
* ❌ X11
* ❌ Gnome (wayland)
* ❌ KDE plasma (wayland)

## Options

This object has no options.

## Methods

### send(input)

Sends an arbitrary text input to the desktop environment.

* **input**: string
