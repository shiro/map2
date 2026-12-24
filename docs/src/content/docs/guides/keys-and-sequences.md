---
title: Keys and key sequences
description: The small string language map2 uses for keys, modifiers, key states and typed sequences.
sidebar:
  order: 2
---

Everything in map2 that takes keys takes a string: the source of a mapping (`"^a"`), what it maps
to (`"Hello{enter}"`), `send()`, `press()` and so on. This page describes that syntax.

There are two flavours:

- a **key**: exactly one key, optionally with modifiers and a state. Mapping sources
  (`mapper.map(src, ...)`), `map_key()`, `press()`/`release()`/`tap()` take a key.
- a **key sequence**: any number of keys, typed in order. Mapping destinations, `send()` and
  callback return values take a sequence.

```python
import map2

mapper = map2.Mapper()
mapper.map("^h", "Hello world{enter}")  # key -> key sequence
```

## Characters

A single character is typed through the keyboard layout, the way you would type it yourself:

```python
import map2

writer = map2.Writer()
writer.send("Hi!")  # shift+h, i, shift+1 on a US layout
```

So `"A"` means shift+a, and as a mapping source `"A"` matches shift+a. Characters the layout can't
type raise [`map2.ParseError`](#errors). Inside a sequence, `"\n"` types Enter and `"\t"` Tab.

## Finding key names

`python -m map2 monitor` prints every key you press as map2 names it, without grabbing the keyboard
(so typing keeps working). Each key is printed as a `map()` source, with the modifiers you held
(`^c` for ctrl+c, `+{f1}` for shift+f1, `\!` for the `!` character), so you can copy it:

```bash
python -m map2 monitor                 # all keyboards
python -m map2 monitor "My Keyboard"   # a device name regex, a path, or kind=mouse
```

```text
# reading /dev/input/event3 (My Keyboard), press Ctrl+C to stop
down left_shift
down A
up   A
up   left_shift
down left_ctrl
down ^c
up   ^c
up   left_ctrl
down f13
up   f13
```

The full list is on the [keys page](/map2/reference/keys/).

## Named keys

Wrap a key name in braces to use it in a sequence: `{enter}`, `{tab}`, `{left}`, `{f13}`,
`{btn_left}`. Without braces, a name is just letters: `"left"` types l-e-f-t. Because that's
usually a mistake, `map()` warns (`UserWarning`) when a destination is exactly a key name, or a
modifier prefix plus a key (`"^c"`, see [Modifiers](#modifiers)). To type such a word on purpose,
escape a letter (`"\\left"`) or silence the warning with `warnings.filterwarnings`.

```python
import map2

mapper = map2.Mapper()
mapper.map("f1", "{home}{shift down}{end}{shift up}")  # select the current line
mapper.map("f2", "\\left")  # types the word "left" (escaped: no warning)
mapper.map("f3", "{left}")  # presses the left arrow key
```

In a **key** (a mapping source, `map_key()`), braces are optional: `"capslock"` and
`"{capslock}"` are the same, because a key is always exactly one key.

Names are case-insensitive, and `_` and `-` are interchangeable or can be left out:
`{Page-Down}`, `{page_down}` and `{pagedown}` are the same key. Every evdev name works with or
without its `KEY_` prefix (`{key_a}`, `{BTN_LEFT}`), and common aliases are accepted:

| Alias | Key |
|---|---|
| `ctrl`, `control`, `shift`, `alt`, `meta`, `super`, `win` | the left one of that modifier |
| `left_ctrl`, `lctrl`, `right_ctrl`, `rctrl`, ... | that side |
| `altgr` | `right_alt` |
| `escape`, `return`, `del`, `ins`, `bksp`, `caps` | `esc`, `enter`, `delete`, `insert`, `backspace`, `capslock` |
| `pgup`, `page_up`, `pgdn`, `page_down` | `pageup`, `pagedown` |
| `print_screen`, `prtsc` | `sysrq` |
| `kp_0` ... `kp_9`, `keypad_0` ... | `kp0` ... `kp9` |

The full list is in the [key table](/map2/reference/keys/).

Single characters go through the layout, names don't. On a German layout `"z"` presses the key
labelled Z (the evdev `KEY_Y`), while `{key_z}` presses the key at the US "z" position.

## Key states

A key in braces is **tapped** (pressed and released). Add a state to send only one event:

| Syntax | Sends |
|---|---|
| `{a}` | `a` down, then up |
| `{a down}` | `a` down (it stays held) |
| `{a up}` | `a` up |
| `{a repeat}` | an autorepeat event for `a`; from a mapper only while `a` is held downstream (otherwise nothing) |

```python
import map2

mapper = map2.Mapper()
# ctrl+shift+t: hold ctrl and shift around the t
mapper.map("f5", "{ctrl down}{shift down}t{shift up}{ctrl up}")
```

As a mapping source, a state restricts the mapping to that event: `"a down"` (or `"{a down}"`)
fires only on the press. See [Mapping keys](/map2/guides/mapping-keys/#key-states-as-sources).

Every `{x down}` you send should have a matching `{x up}`. Nodes remember what they hold, so
[`reset()` and shutdown](/map2/guides/state-and-control/) release forgotten keys, but until then
the key stays down on the desktop.

## Modifiers

In a **key**, prefix characters add modifiers:

| Prefix | Modifier |
|---|---|
| `^` | ctrl |
| `!` | alt |
| `+` | shift |
| `#` | meta (the "Windows" key) |

They match either side: `"^c"` fires with left or right ctrl. To require one side, put the sided
name in braces in front of the key: `"{left_ctrl}c"`, `"{right_alt}{h down}"`. Prefixes combine in
any order (`"^+t"`, `"{left_ctrl}+a"`).

```python
import map2

mapper = map2.Mapper()
mapper.map_key("!u", "#+w")         # alt+u -> meta+shift+w
mapper.map("{right_ctrl}c", "{esc}") # only right ctrl + c
```

`map_key()` is used for the first mapping because its destination is a key too. The destination of
`map()` is a sequence, where the prefixes are plain characters (see below).

Matching is exact: `"^c"` doesn't fire while shift is held too, and `"c"` doesn't fire with ctrl
held. See [Mapping keys](/map2/guides/mapping-keys/#exact-modifier-matching).

In a **sequence**, `^ ! + #` are ordinary characters (`"1+1"` types `1+1`). Hold modifiers with
states instead: `"{ctrl down}c{ctrl up}"`.

A `*` in front of a mapping source also matches while extra modifiers are held: `"*^c"` fires for
ctrl+c and ctrl+shift+c. See [Mapping keys](/map2/guides/mapping-keys/#extra-modifiers-with-).

## Virtual keys and modifiers

[Virtual keys and modifiers](/map2/guides/virtual-keys/) only exist inside map2. Write a modifier
as `&name` and a key as `%name`:

```python
import map2

base, layer = map2.Mapper(), map2.Mapper()
map2.link([base, layer])
base.map("capslock", "{&nav}")  # hold the virtual modifier &nav
layer.map("{&nav}h", "{left}")  # h while &nav is held
base.map("f13", "{%launch}")  # tap the virtual key %launch
layer.map("%launch", "hello")
```

In a sequence they need braces; `"&nav"` types the text &nav.

## Escaping

A backslash makes the next character literal, exactly one character: `\{` types `{`, `\}` types
`}`, `\^` is the `^` character rather than the ctrl prefix, and `\\` types a backslash. Since
Python strings use `\` too, write raw strings:

```python
import map2

mapper = map2.Mapper()
mapper.map(r"\^", "^")            # the ^ key (shift+6) types ^ unchanged
mapper.map("f6", r"\{braces\}")   # types {braces}
mapper.map("f7", r"C:\\Users")    # types C:\Users
```

A lone `\` at the end of a string is an error.

## Mouse and axis movement

Sequences can contain motion events as `{relative AXIS VALUE}` and `{absolute AXIS VALUE}`:

```python
import map2

mapper = map2.Mapper()
mapper.map("f8", "{relative X 25}")         # move the pointer 25 units right
mapper.map("f9", "{relative WHEEL -1}")     # scroll down one notch
mapper.map("f10", "{absolute HAT0X 1}")     # push the d-pad right
```

Axis names are the evdev names with or without the `REL_`/`ABS_` prefix, case-insensitive (`X`,
`rel_x`, `wheel`, `hwheel`, `HAT0X`, `ABS_RX`). The value is a whole number. Motion can't take
modifier prefixes, and can't be a mapping source; use
[`map_relative()`/`map_absolute()`](/map2/guides/mouse-and-gamepads/) to react to movement. The
Writer must be able to emit the axis, see [Writing output](/map2/guides/writing-output/).

## Errors

An invalid string raises [`map2.ParseError`](/map2/guides/errors/) (a `ValueError`) at the call
that received it, with the position and, for misspelled names, suggestions:

```python
import map2

mapper = map2.Mapper()
try:
    mapper.map("a", "{pagedwn}")
except map2.ParseError as e:
    print(e.input, e.position, e.hint)
    # {pagedwn} 1 did you mean: pagedown, pageup?
```

`str(e)` shows the input with a marker under the problem. Common mistakes: `"shift+a"` (write
`"+a"`), a lone `"^"` (escape it: `"\\^"`), `"{a sideways}"` (states are `down`, `up`, `repeat`).

## Keyboard layouts

Characters are turned into keys with an XKB layout, `us` by default. Set it for the whole script
with `map2.default()`, before creating nodes:

```python
import map2

map2.default(layout="de")

writer = map2.Writer()
writer.send("z")  # presses the German Z key (KEY_Y)
```

`map2.default()` takes `model`, `layout`, `variant` and `options` (e.g.
`map2.default(layout="us", variant="dvorak")`) and raises `ValueError` for a layout that doesn't
exist. Without it, map2 uses the `XKB_DEFAULT_MODEL`, `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_VARIANT`
and `XKB_DEFAULT_OPTIONS` environment variables, then `us`.

Every node that parses strings also takes the same four keyword arguments, for scripts that mix
layouts. Each node parses its own strings with its own layout:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard", layout="de")
mapper = map2.Mapper(layout="de")
writer = map2.Writer(clone_from=reader, layout="de")
map2.link([reader, mapper, writer])

mapper.map("y", "z")  # the keys labelled Y and Z on a German keyboard
map2.wait()
```

Match the layout your desktop uses, otherwise the key map2 presses for a character types a
different character. For arbitrary Unicode text that no key produces, see
[VirtualWriter](/map2/guides/writing-output/).
