---
title: Mapping keys
description: Map keys to other keys, typed text or Python functions with a Mapper.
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

The strings use the [key syntax](/map2/guides/keys-and-sequences/), and every key name is in the
[Key names](/map2/reference/keys/).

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

## Common mappings

Short examples to copy from. Each one assumes the reader, mapper and writer from the top of this page,
unless it creates its own.

**Key to key.** The new key is held as long as the old one. Write `*` in front if it should also work with
shift, ctrl and other modifiers held:

```python
import map2

mapper = map2.Mapper()
mapper.map("*capslock", "{esc}")  # swap capslock and escape
mapper.map("*esc", "{capslock}")
```

**Key to combo.** Use `map_key()` and prefixes:

```python
import map2

mapper = map2.Mapper()
mapper.map_key("f1", "^c")      # ctrl+c
mapper.map_key("f2", "!{tab}")  # alt+tab
```

**Combo to key, combo to combo.** The modifiers you hold are lifted, so the application sees only the
result:

```python
import map2

mapper = map2.Mapper()
mapper.map("^h", "{backspace}")            # ctrl+h is backspace
mapper.map("^+{left}", "{home}")           # ctrl+shift+left is home
mapper.map("{right_alt}j", "{down}")       # right alt only
mapper.map_key("!c", "^c")                 # alt+c is ctrl+c
```

**Modifier keys.** A key can become a modifier. If it should also do something when tapped, use a
[ModifierMapper](/map2/guides/modifier-mapper/#dual-role-keys-tap-for-one-key-hold-for-another):

```python
import map2

mapper = map2.Mapper()
mapper.map_key("*capslock", "left_ctrl")
```

**Key to sequence.** Text, special keys and combos can be mixed:

```python
import map2

mapper = map2.Mapper()
mapper.map("f3", "Kind regards,{enter}Alex")
mapper.map("f4", "{ctrl down}ac{ctrl up}")  # select all, then copy
mapper.map("f5", "{home}{shift down}{end}{shift up}{delete}")  # clear the line
```

**Mouse buttons.** They are keys, so everything above works for them. The mouse needs a Reader, and the
Writer needs mouse buttons, which a default `Writer()` has and a copy of a keyboard doesn't:

```python
import map2

reader = map2.Reader(filter=["/dev/input/by-id/my-keyboard", "/dev/input/by-id/my-mouse"])
mapper = map2.Mapper()
writer = map2.Writer()  # a keyboard and mouse in one
map2.link([reader, mapper, writer])

mapper.map("btn_extra", "{enter}")           # button to key
mapper.map_key("btn_side", "^w")             # button to combo
mapper.map("^{btn_left}", "{btn_middle}")    # ctrl+click is a middle click
mapper.map("f7", "{btn_right}")              # key to button

map2.wait()
```

**Only when something is true.** Map to a function and return what the key should do. `True` keeps the
original key:

```python
import map2

mapper = map2.Mapper()
mapper.nop("capslock")  # only used as a switch here

def on_j(key, state):
    if not mapper.is_held("capslock"):
        return True
    return "{down}" if state != "up" else None

mapper.map("j", on_j)  # down while capslock is held, j otherwise
```

**On one keyboard only.** Give each device its own Reader and Mapper:

```python
import map2

laptop = map2.Reader(filter="/dev/input/by-id/my-keyboard")
numpad = map2.Reader(filter={"name": "My Numpad"})
laptop_keys, numpad_keys = map2.Mapper(), map2.Mapper()
writer = map2.Writer()
map2.link([laptop, laptop_keys, writer])
map2.link([numpad, numpad_keys, writer])

laptop_keys.map("*capslock", "{esc}")
numpad_keys.map_key("kp1", "^c")  # only on the numpad

map2.wait()
```

See also [Choosing devices](/map2/guides/devices/#several-keyboards).

**In one application only.** See
[Per-application mappings](/map2/guides/windows/#switching-mappings-per-application).

**While another key is held, or two keys at once.** See [Custom modifiers](/map2/guides/modifier-mapper/)
and [Chords](/map2/guides/chords/).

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
ctrl on the output before pressing `b`, and puts it back afterwards if you are still holding it. The next
key you press ends a mapping that lifts or adds modifiers, so with `map("1", "!")`, typing 1 and a in one
roll gives `!a`.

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
- A held `*` mapping ends when you release a modifier its source **requires**, like a mapping
  without `*`. Hold ctrl+h with `"*^h"`, then release ctrl: left is released, and the rest of that
  `h` press is ignored. Other modifiers can come and go. Press shift while holding ctrl+h and you
  get shift+left. Virtual modifiers count like real ones, and `"*^h"` stays on while either ctrl is
  held, while `"*{left_ctrl}h"` needs the left one.
- `*` only works at the very start of a mapping source (`"*^h"`, not `"^*h"`). Alone, `"*"` is still
  the `*` key.

Use it for [virtual modifier](/map2/guides/virtual-keys/) layers: `"*{&nav}h"` keeps working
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

The rest of the key's events follow what its press did, see
[below](#press-and-release-stay-together). If you map `"down"`, the key itself no longer goes
through. If you map only `"up"` or `"repeat"`, the key goes through (or holds the key it is mapped to) as
usual and the mapping is sent as well.

## Fallback for unmapped keys

`map_fallback(handler)` is called for every key event that has no mapping. Return `True` to
forward the event, `None` to drop it, or a key sequence to emit instead:

```python
import map2

mapper = map2.Mapper()
mapper.map("capslock", "{esc}")

def only_text(key, state):
    return len(key) == 1  # forward keys that type a character, drop the rest

mapper.map_fallback(only_text)
```

Mapped keys never reach the fallback. Return values are explained in
[Callbacks](/map2/guides/callbacks/#return-values).

## Press and release stay together

Mappings are looked up when a key goes **down**. Its repeats and its release always follow what
the press did, even if the mappings changed in between. If you swap mappings while `a` is held,
the old target of `a` is released when you let go of `a`, and the new mapping applies from the
next press.

### Releasing a modifier while the key is held

Say you have `map("^a", "b")`. You hold ctrl and press `a`, and `b` goes down. Then you let go of
ctrl while still holding `a`. Ctrl+a no longer matches, so `b` is released right away. The repeats
and the release of that `a` are ignored. Press `a` again to type an `a`.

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

Combined with a window callback, snapshots switch mappings per application, see
[Per-application mappings](/map2/guides/windows/#switching-mappings-per-application).

`clear_mappings()` removes everything. Held keys still release correctly either way.

## Modifier scope

By default a mapper keeps one set of modifiers for everything it receives: shift held on one
keyboard plus `a` on another is shift+a, like on the desktop. `modifier_scope=` changes that:

| Value | Modifiers count from |
| --- | --- |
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

## See also

- [Callbacks](/map2/guides/callbacks/)
- [Custom modifiers](/map2/guides/modifier-mapper/)
- [Mapper reference](/map2/reference/mapper/)
- [A to B example](/map2/examples/a-to-b/)
