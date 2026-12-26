---
title: Custom modifiers
description: Turn any key, such as capslock or tab, into an extra modifier with ModifierMapper.
sidebar:
  order: 5
---

A `ModifierMapper` turns one key, the *trigger*, into a modifier of your own. While you hold the
trigger, other keys use the mapper's mappings. If you tap the trigger by itself, it still does
something useful: by default it types the trigger key.

A common setup is capslock as a navigation layer: capslock+h/j/k/l are the arrow keys and a tap of
capslock is escape.

```python title="capslock-nav.py"
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
nav = map2.ModifierMapper("capslock")
writer = map2.Writer(clone_from=reader)
map2.link([reader, nav, writer])

nav.map("h", "{left}")
nav.map("j", "{down}")
nav.map("k", "{up}")
nav.map("l", "{right}")

# tapping capslock alone types escape
nav.map_click("{esc}")

map2.wait()
```

Replace the filter with your own keyboard (see [Choosing devices](/map2/guides/devices/)).

## How it behaves

- **Trigger held:** keys use this node's mappings. A key with no mapping passes through unchanged,
  unless you set a [fallback](#handling-every-key-with-map_fallback).
- **Trigger up:** every key passes through unchanged.
- **The trigger itself** never reaches the output while you use it as a modifier. Its press is
  swallowed. Its release runs the click action if no other key was pressed in between.
- **Regular modifiers** (ctrl, alt, shift, meta) always pass through and don't cancel the tap. So
  capslock+ctrl, released without another key, still counts as a tap.

There is no time limit on a tap. If you hold the trigger for a few seconds and release it without
pressing another key, the click action still runs (a dual-role key can turn long holds into a
hold instead, see [`hold_after`](#holding-without-another-key-hold_after)). The default click
presses the trigger key and releases it 50 ms later (or as soon as the next key event arrives), so
applications register the press. If an application still misses it, or you want quicker taps, set
the length with `tap_duration`:

```python
import map2

space = map2.ModifierMapper("space", tap_duration=80)
```

Mappings follow the [usual matching rules](/map2/guides/mapping-keys/): `map("h", ...)` matches h
with no other modifier held, so capslock+shift+h passes through as shift+h. To catch shift too,
map it separately, e.g. `nav.map("+h", "{shift down}{left}{shift up}")`.

## Mapping keys while the trigger is held

`map(src, dst)` and `map_key(src, dst)` work exactly like their [Mapper](/map2/reference/mapper/)
counterparts. The only difference is that they apply while the trigger is held:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mod = map2.ModifierMapper("tab")
writer = map2.Writer(clone_from=reader)
map2.link([reader, mod, writer])

# tab+a holds b for as long as you hold a
mod.map("a", "b")
# tab+s types a whole string
mod.map("s", "see you soon")
# tab+meta+q is alt+f4
mod.map("#q", "{alt down}{f4}{alt up}")
# map_key always maps one key to one key, here with a modifier flag
mod.map_key("w", "^w")
# tab+x does nothing at all
mod.nop("x")

# callbacks work too, and run on every key state
def on_d(key, state):
    if state == "down":
        print("tab+d pressed")

mod.map("d", on_d)

map2.wait()
```

See [Callbacks](/map2/guides/callbacks/) for the callback arguments and return values.

## What a tap does: `map_click`

`map_click(dst)` replaces the default tap action. `dst` is a key sequence or a callable. A callable
runs once, on release, as `callback(key, state)` with the trigger key and `"up"`:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mod = map2.ModifierMapper("space")
writer = map2.Writer(clone_from=reader)
map2.link([reader, mod, writer])

mod.map("j", "{down}")

# a tap of space still types a space (this is the default, shown for clarity)
mod.map_click("{space}")

# or run a function and emit what it returns
def clicked(key, state):
    print(f"{key} tapped")  # "space tapped"
    return "{space}"

mod.map_click(clicked)

map2.wait()
```

:::caution[Typing with a letter or space as the trigger]
The trigger's own character is typed on *release*, not on press. If you type fast and press the next
key before releasing the trigger, map2 treats that as trigger+key. Capslock, tab and other keys you
rarely hold while typing make better triggers.
:::

## Dual-role keys: tap for one key, hold for another

With `hold=`, the trigger also works as a regular key while you hold it. The best-known setup is
capslock as escape when tapped and ctrl when held:

```python title="caps-esc-ctrl.py"
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
caps = map2.ModifierMapper("capslock", hold="left_ctrl")
writer = map2.Writer(clone_from=reader)
map2.link([reader, caps, writer])

# tapping capslock alone types escape
caps.map_click("{esc}")

map2.wait()
```

Capslock+c is now ctrl+c, capslock+shift+t is ctrl+shift+t, and a tap of capslock is escape.

How it works:

- **Trigger pressed:** nothing is sent yet. The tap is pending.
- **Another key pressed while the trigger is held:** if this node has no mapping for that key, the
  trigger starts acting as the `hold` key: map2 presses ctrl, then forwards the key. Ctrl stays down
  for further keys and for key repeat until you release the trigger, so capslock+a+s is ctrl+a,
  ctrl+s.
- **Trigger released:** if it acted as ctrl, ctrl is released (keys you still hold are released
  later, as usual). Otherwise the click action runs, as for any `ModifierMapper`.
- **Regular modifiers** pressed while the trigger is held pass through and don't engage `hold`.
  Capslock+shift, released without another key, is shift and then escape.

`hold` is any single key in [key syntax](/map2/guides/keys-and-sequences/): usually a modifier such as
`"left_ctrl"`, `"ctrl"` (left ctrl) or `"left_meta"`, but `"{f13}"` works too. Anything else raises
`map2.ParseError` when you create the mapper.

### Combining `hold` with a layer

Explicit mappings still win, so you can keep a navigation layer on the same key. Mapped keys run
without ctrl, even after ctrl was already pressed for another key:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
caps = map2.ModifierMapper("capslock", hold="left_ctrl")
writer = map2.Writer(clone_from=reader)
map2.link([reader, caps, writer])

caps.map_click("{esc}")
caps.map("h", "{left}")   # capslock+h: left arrow (no ctrl)
caps.map("l", "{right}")  # capslock+l: right arrow
# every other key: ctrl+key

map2.wait()
```

A [fallback](#handling-every-key-with-map_fallback) handles all unmapped keys itself, so with
`map_fallback()` set, other keys don't engage `hold`.

If a mapped key is still held (`capslock+h` held as left arrow) when an unmapped key engages `hold`, the
mapped key is released first (no `left` repeats with ctrl) and its repeats are ignored until you release it.

### Holding without another key: `hold_after`

Some ctrl combinations don't involve a key of the same keyboard: ctrl+click, ctrl+scroll. With
`hold_after=` (milliseconds), a trigger held that long without another key becomes `hold` on its own (and
releasing it no longer runs the click action):

```python
import map2

reader = map2.Reader(filter=["/dev/input/by-id/my-keyboard", "/dev/input/by-id/my-mouse"])
caps = map2.ModifierMapper("capslock", hold="left_ctrl", hold_after=300)
writer = map2.Writer()  # a keyboard and mouse; clone_from would copy only the first device
map2.link([reader, caps, writer])

caps.map_click("{esc}")

map2.wait()
```

Mouse buttons count as keys: if the mouse is read by the same chain (as here), capslock+click is
ctrl+click right away, without waiting. `hold_after` needs `hold` and must be positive.

Other nodes later in the chain see `hold` like a physically held key. `reset()`, `release_all()` and
unplugging the keyboard release it.

## Handling every key with `map_fallback`

`map_fallback(handler)` calls `handler(key, state)` for every key pressed while the trigger is held
that has no mapping. Return a key sequence to emit, `True` to forward the key, or `None` to drop it.
This example turns tab into a "hyper" key: tab+any key sends alt+meta+shift+that key:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
hyper = map2.ModifierMapper("tab")
writer = map2.Writer(clone_from=reader)
map2.link([reader, hyper, writer])

def fallback(key, state):
    if state != "down":
        return None  # drop repeats and releases
    # key is "a", "[" or a name such as "f1"; names need braces in a sequence
    k = key if len(key) == 1 else "{" + key + "}"
    return "{alt down}{meta down}{shift down}" + k + "{alt up}{meta up}{shift up}"

hyper.map_fallback(fallback)

map2.wait()
```

The handler gets the key's name: the character for keys that type one (`"a"`, `"["`), otherwise the
key name (`"f1"`, `"space"`). In a key sequence, a name like `space` would be typed letter by letter,
so wrap it in braces before you emit it.

Explicit mappings take priority over the fallback. If you only want the trigger to act as one
modifier (ctrl+key), use [`hold=`](#dual-role-keys-tap-for-one-key-hold-for-another) instead: it also
works for named keys, mouse buttons and key repeat.

## Several custom modifiers

To get several custom modifiers, chain several `ModifierMapper`s. Each one passes through what it
doesn't handle, so the next one in the chain sees it:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
caps = map2.ModifierMapper("capslock")
tab = map2.ModifierMapper("tab")
writer = map2.Writer(clone_from=reader)
map2.link([reader, caps, tab, writer])

caps.map("h", "{left}")  # capslock+h: left arrow
tab.map("h", "{home}")   # tab+h: home

map2.wait()
```

Order matters. The first mapper sees the raw keys, and the second one only sees what the first lets
through. If you hold both triggers, the first mapper in the chain handles the key: with capslock and
tab held, h is the left arrow.

A trigger that is tapped reaches the next mapper as a tap. The
[multiple custom modifiers example](/map2/examples/multiple-custom-modifiers/) uses this. With b
held, a press and release of a is a tap for the first mapper (trigger a). That mapper emits a, and
the second mapper (trigger b) maps it to y.

You can also put a regular [Mapper](/map2/reference/mapper/) before or after the modifier mappers
in the same chain.

## State

`state()` has three ModifierMapper-specific fields: `trigger_down` (the trigger is held),
`tap_pending` (releasing the trigger now would run the click action) and `holding` (the trigger acts
as its [`hold`](#dual-role-keys-tap-for-one-key-hold-for-another) key). `reset()` also cancels a
pending tap and releases `hold`, and a trigger held during a reset stops acting as a modifier until
you press it again. After `release_all()` the trigger still acts as a modifier, so the next unmapped
key presses `hold` again.
See [State and control](/map2/guides/state-and-control/).

## See also

- [ModifierMapper reference](/map2/reference/modifier-mapper/)
- Examples: [custom modifier](/map2/examples/custom-modifier/),
  [multiple custom modifiers](/map2/examples/multiple-custom-modifiers/),
  [tab as hyper key](/map2/examples/shift-tab/)
