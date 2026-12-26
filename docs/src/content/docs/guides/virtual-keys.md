---
title: Virtual keys and modifiers
description: Keys and modifiers that only exist inside map2, such as &nav and %launch, for layers and per-application mappings.
sidebar:
  order: 11
---

Virtual keys and modifiers only exist inside map2. You give them a name and use them like real
keys: one mapper sends them, later mappers react to them, and the output device never sees them.

- `&name` is a **virtual modifier**, for example `&nav`. It works like ctrl or shift:
  `"{&nav}h"` means "h while `&nav` is held".
- `%name` is a **virtual key**, for example `%launch`. It works like any other key: you can map
  it, send it and hold it.

Compared with a [ModifierMapper](/map2/reference/modifier-mapper/), a virtual modifier isn't tied to
one node or one physical key: a mapping, a callback, `send()` or `press()` can hold it, and every
node after it can use it.

## A navigation layer

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
base = map2.Mapper()  # turns capslock into the &nav layer key
nav = map2.Mapper()  # the layer itself
writer = map2.Writer(clone_from=reader)
map2.link([reader, base, nav, writer])

base.map("*capslock", "{&nav}")  # holding capslock holds &nav

nav.map("*{&nav}h", "{left}")  # shift+capslock+h is shift+left
nav.map("*{&nav}j", "{down}")
nav.map("*{&nav}k", "{up}")
nav.map("*{&nav}l", "{right}")
nav.map("{&nav}t", "hello")  # sequences too

map2.wait()
```

- The node that holds `&nav` sends it on to later nodes, like a key press. Writers drop it, so
  applications never see it.
- The `*` in front means "also when other modifiers are held", and those modifiers are kept: with
  shift held, `*{&nav}h` sends shift+left. Releasing `capslock` (so `&nav`) while `h` is held
  releases `left`, but pressing or releasing shift doesn't. See
  [`*` mappings](/map2/guides/mapping-keys/#extra-modifiers-with-).
- While `&nav` is held, keys without a `{&nav}…` mapping in the layer node pass through unchanged.
- Mappers that never mention `&nav` ignore it: their mappings keep working while the layer is on.

:::note[Two mappers]
A mapper doesn't see what it sends itself (its output isn't its input). Put the layer key and the
layer in two mappers, as above.
:::

## Holding a virtual modifier

Anything that can press a key can hold a virtual modifier:

```python
import map2

base = map2.Mapper()

base.map("f13", "{&nav down}")  # toggle on ...
base.map("f14", "{&nav up}")  # ... and off

base.press("&nav")  # hold it from a script (reset() releases it)
base.release("&nav")


def sym_layer(key, state):
    if state == "repeat":
        return None
    return "{&sym down}" if state == "down" else "{&sym up}"


base.map("right_alt", sym_layer)
```

## Per-application modifiers

A window callback can hold a modifier that says which application has the focus. Every mapper after
it can then have mappings for that application:

```python
import map2

app = map2.Mapper()  # holds &firefox or &kitty
keys = map2.Mapper()
map2.link([map2.Reader(filter="/dev/input/by-id/my-keyboard"), app, keys, map2.Writer()])

keys.nop("{&firefox}^q")  # no accidental quits in Firefox
keys.map("{&kitty}^t", "{ctrl down}{shift down}t{shift up}{ctrl up}")

app_modifiers = {"firefox": "&firefox", "kitty": "&kitty"}
held = []


def on_focus(info):
    while held:
        app.release(held.pop())
    name = app_modifiers.get(info["class"])
    if name:
        app.press(name)
        held.append(name)


window = map2.Window()
window.on("focus", on_focus)
window.on("blur", lambda info: on_focus({"class": ""}))

map2.wait()
```

## Virtual keys

A virtual key is a key with a name you choose. It is useful to connect mappers: one mapper decides
*when* something happens, another one decides *what* happens.

```python
import map2

triggers, actions = map2.Mapper(), map2.Mapper()
map2.link([triggers, actions])

triggers.map("f13", "{%launch}")  # f13 taps %launch
triggers.map_key("^+l", "%launch")  # so does ctrl+shift+l

actions.map("%launch", lambda key, state: print(key, state))  # %launch down, %launch up
```

Virtual keys can be used everywhere a key can: as a `ModifierMapper` trigger
(`map2.ModifierMapper("%layer")`), in chords (`chord.map(["%launch", "j"], ...)`), with modifiers
(`"^%launch"`, `"{&nav}%launch"`).

## Checking what is held

Virtual keys and modifiers show up in state sets and in callbacks as `"&nav"` and `"%launch"`:

```python
import map2

base, nav = map2.Mapper(), map2.Mapper()
map2.link([base, nav])
base.map("capslock", "{&nav}")
nav.map("{&nav}h", "{left}")

print(nav.is_held("&nav"))  # True while capslock is held
print("&nav" in nav.modifiers)  # the same, as a set
print(base.output_keys)  # frozenset({'&nav'}) while capslock is held
```

Names are plain strings, so you can build them, store them or send them somewhere else.

## How other nodes treat them

| Node | Virtual modifiers | Virtual keys |
| --- | --- | --- |
| Mapper | like ctrl/shift; ignored by mappers that never mention them | like any key |
| ModifierMapper | pass through, don't cancel the tap | like any key; can be the trigger |
| ChordMapper | pass through, can't be part of a chord | chord like any key |
| TextMapper | pass through, aren't text | pass through, don't reset the typed text |
| Writer | dropped | dropped |

`reset()`, `release_all()`, `map2.reset_all()` and unplugging a device release them like keys.
Fallback handlers (`map_fallback`) get virtual keys, but never virtual modifiers: those always flow
on to later nodes.

## Rules

- Names use lowercase letters, digits and `_`, start with a letter, and are at most 32 characters.
  Anything else raises `map2.ParseError`.
- A name is either a modifier or a key: after using `&nav`, `%nav` is an error.
- A name is created the first time it is used. A script can use up to 504 different names (keys and
  modifiers together).
- In a key sequence, write them in braces: `"{&nav}"`, `"{%launch down}"`. Unbraced, `&` and `%`
  are just characters (`"50%"` types 50%), and so are `"{&}"` and `"{%}"`.
- In a mapping source or `press()`, braces are optional: `"%launch"` and `"{%launch}"` are the same.
  As a prefix they need braces: `"{&nav}h"`.

In tests, the [map2.testing](/map2/guides/testing/) notation accepts them too:
`t.push(nav, "+&nav h -&nav %launch")`.

## See also

- [Custom modifiers](/map2/guides/modifier-mapper/)
- [Per-application mappings](/map2/guides/windows/)
- [Mapper reference](/map2/reference/mapper/)
