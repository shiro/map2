---
title: Mapping keys
description: Remap keys with a Mapper - to other keys, typed sequences or Python functions.
sidebar:
  order: 3
---

A [Mapper](/map2/reference/mapper/) sits between a Reader and a Writer and changes keys as they pass
through. Keys without a mapping pass through unchanged.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

mapper.map("capslock", "{esc}")   # key -> key
mapper.map("!h", "Hello!")      # key -> typed sequence
mapper.map("f12", lambda key, state: print(key, state))  # key -> function
map2.wait()
```

The strings use the [key syntax](/map2/guides/keys-and-sequences/).

## `map()`

`mapper.map(src, dst)` maps one source key (optionally with modifiers) to:

- **a single key**: the target is **held** as long as the source is. Key repeat repeats the
  target. `map("capslock", "{esc}")` makes capslock a full replacement for escape.
- **a longer sequence**: typed once when the source is pressed. Repeats and the release do
  nothing. `map("!h", "Hello!")` types `Hello!`.
- **a function**: called for every event of the key, see [Callbacks](/map2/guides/callbacks/).

```python
import map2

mapper = map2.Mapper()
mapper.map("a", "b")             # b held while a is held
mapper.map("^!u", "W")           # ctrl+alt+u -> shift+w, held
mapper.map("f1", "{left}")       # the left arrow key, held
mapper.map("f2", "\\left")       # types l, e, f, t (a plain "left" warns)
mapper.map("f3", "{ctrl down}{tab}{ctrl up}")  # ctrl+tab, typed on press
```

Mapping the same source again replaces the old mapping.

:::caution[Destinations are sequences]
The destination of `map()` is a key sequence. Named keys need braces: `map("capslock", "esc")`
types the letters e, s and c; write `"{esc}"`. And `^ ! + #` are ordinary characters there:
`map("z", "^c")` types `^` and `c`, it doesn't press ctrl+c. To map to a key with modifiers, use
[`map_key()`](#map_key), whose destination is a single key with modifier prefixes:
`map_key("z", "^c")`.
:::

## `map_key()`

`mapper.map_key(src, dst)` maps a key to exactly one key action. Both sides use the **key**
syntax, so modifier prefixes work on the destination, and multi-letter names need no braces:

```python
import map2

mapper = map2.Mapper()
mapper.map_key("capslock", "left_ctrl")  # capslock becomes a ctrl key
mapper.map_key("z", "^c")                # z holds ctrl+c
mapper.map_key("a down", "{b down}")     # one event to one event
```

A destination with more than one key raises `map2.ParseError`.

## `nop()`

`mapper.nop(src)` makes a key do nothing: its press, repeats and release are all dropped.

```python
import map2

mapper = map2.Mapper()
mapper.nop("insert")
mapper.nop("^q")   # no more accidental ctrl+q; plain q still works
```

## Exact modifier matching

A mapping matches only when exactly its modifiers are held:

- `map("a", ...)` doesn't fire while shift, ctrl, alt or meta is held. Shift+a passes through
  unchanged and types `A`.
- `map("^c", ...)` fires for ctrl+c, but not for ctrl+shift+c.
- `^ ! + #` match either side; `{left_ctrl}c` matches only the left ctrl.

So map each combination you need separately:

```python
import map2

mapper = map2.Mapper()
mapper.map("^c", "{esc}")
mapper.map("^+c", "{ctrl down}c{ctrl up}")  # ctrl+shift+c gets the plain ctrl+c
```

When a mapping fires, map2 sends exactly the destination's modifiers: for `map("^a", "b")` it lifts
ctrl on the output before pressing `b`, and puts it back afterwards if you are still holding it.

## Extra modifiers with `*`

Put `*` in front of a source to let it fire even when other modifiers are held too:

```python
import map2

mapper = map2.Mapper()
mapper.map("*capslock", "{esc}")  # also shift+capslock, ctrl+capslock, ...
mapper.map("*^h", "{left}")  # ctrl+h, and ctrl+shift+h
```

- A mapping without `*` wins: with `"^+h"` mapped too, ctrl+shift+h uses that one.
- If several `*` mappings match, the one that needs the most modifiers wins.
- To a single key, the extra modifiers are kept: with the mappings above, ctrl+shift+h sends
  shift+left (ctrl is used up by the mapping, shift is extra). A sequence is typed without them.
- A held `*` mapping breaks out when a modifier its source **requires** is released, like a mapping
  without `*`: hold ctrl+h with `"*^h"`, release ctrl, and left is released and the rest of that
  `h` press is ignored. Modifiers the source doesn't require can come and go: they go through
  (press shift while holding ctrl+h and you get shift+left). Virtual modifiers count like real
  ones, and `"*^h"` stays on while either ctrl is held, while `"*{left_ctrl}h"` needs the left one.
- `*` only works at the very start of a mapping source (`"*^h"`, not `"^*h"`). Alone, `"*"` is
  still the `*` key.

This is handy for [virtual modifier](/map2/guides/virtual-keys/) layers: `"*{&nav}h"` keeps working
with shift held.

## Key states as sources

A source can name a state, `"a down"`, `"a up"` or `"a repeat"`, to act on just that event of the
key:

```python
import map2

mapper = map2.Mapper()
mapper.map("f1 down", "{mute}")   # the press taps mute; f1's repeats and release are dropped
mapper.map("f2 up", "{esc}")      # f2 itself still goes through; its release also taps esc
```

The rest of the key's events follow what its press did (see
[below](#press-and-release-stay-together)): a mapped `"down"` consumes the whole press, while with
only `"up"` or `"repeat"` mapped the key passes through and the mapping is emitted in addition.

## Fallback for unmapped keys

`map_fallback(handler)` is called for every key event that has no mapping. Return `True` to
forward the event, `None` to drop it, or a key sequence to emit instead:

```python
import map2

mapper = map2.Mapper()
mapper.map("capslock", "{esc}")

def only_letters(key, state):
    return len(key) == 1  # forward a-z and digits, drop everything else

mapper.map_fallback(only_letters)
```

Mapped keys never reach the fallback. Return values are explained in
[Callbacks](/map2/guides/callbacks/#return-values).

## Press and release stay together

Mappings are looked up when a key goes **down**. Its repeats and its release always follow what
the press did, even if the mappings changed in between. If you swap mappings while `a` is held,
the old target of `a` is released when you let go of `a`, and the new mapping applies from the
next press. Keys can't get stuck because of a remap.

### Releasing a modifier while the key is held

With `map("^a", "b")`: hold ctrl, press `a` (`b` goes down), then let go of ctrl while still
holding `a`. ctrl+a no longer matches, so `b` is released right away, and the rest of that press
of `a` (its repeats and its release) is ignored. Press `a` again to type an `a`.

Mappings without modifiers are not affected by modifier changes: with `map("x", "y")`, pressing or
releasing shift while `x` is held changes nothing about the held `y`.

## Swapping mapping sets

`mapper.snapshot()` returns the current mappings (including callbacks and the fallback);
`mapper.snapshot(saved)` restores them. That gives you layers and per-application mappings
without rebuilding the graph:

```python
import map2

mapper = map2.Mapper()
layer_on = False

def toggle(key, state):
    global layer_on
    if state == "down":
        layer_on = not layer_on
        mapper.snapshot(nav if layer_on else base)

# mappings in both sets
mapper.map("capslock", "{esc}")
mapper.map("f12", toggle)
base = mapper.snapshot()

# the navigation layer adds to them
mapper.map("j", "{down}")
mapper.map("k", "{up}")
nav = mapper.snapshot()

mapper.snapshot(base)  # start in the base set; f12 toggles
```

Combined with a [Window](/map2/guides/windows/) callback, this switches mappings per
application:

```python
import map2

mapper = map2.Mapper()
default = mapper.snapshot()

mapper.map("^w", "{ctrl down}{backspace}{ctrl up}")
terminal = mapper.snapshot()

def on_focus(window):
    mapper.snapshot(terminal if window["class"] == "kitty" else default)

window = map2.Window()
window.on("focus", on_focus)
```

`clear_mappings()` removes everything. Held keys still release correctly either way.

## Modifier scope

By default a mapper keeps one set of modifiers for everything it receives: shift held on one
keyboard plus `a` on another is shift+a, like on the desktop. `modifier_scope=` changes that:

| Value | Modifiers count from |
|---|---|
| `"shared"` (default) | any device |
| `"physical"` | the same physical device (all event nodes of one keyboard or receiver) |
| `"node"` | the same device node only |

```python
import map2

keyboards = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper(modifier_scope="physical")
writer = map2.Writer(capabilities={"keys": True})
map2.link([keyboards, mapper, writer])

mapper.map("+x", "q")  # only shift on the same keyboard as the x counts
map2.wait()
```

Keys sent from Python (`send()`, callback return values) use the shared modifiers.
