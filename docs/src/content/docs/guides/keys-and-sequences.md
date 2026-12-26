---
title: Keys and key sequences
description: How to write keys, modifiers, key states and typed sequences in map2.
sidebar:
  order: 2
---

Everything in map2 that takes keys takes a string: the key you map (`"^a"`), what it does
(`"Hello{enter}"`), `send()`, `press()` and so on. This page explains how to write those strings. To look
up a single name, go to [Key names](/map2/reference/keys/).

There are two kinds of string, and most mistakes come from mixing them up:

- A **key** is exactly one key, optionally with modifiers and a state.
- A **key sequence** is any number of keys, typed in order.

| Where | Takes |
| --- | --- |
| first argument of `map()`, `map_key()` and `nop()` | a key |
| second argument of `map_key()` | a key |
| `press()`, `release()`, `tap()` | a key |
| second argument of `map()` | a key sequence |
| `send()`, `send_after()` | a key sequence |
| what a callback returns | a key sequence |

The same text can mean different things in the two:

| Text | As a key | In a key sequence |
| --- | --- | --- |
| `a` | the a key | types a |
| `A` | shift+a | types A |
| `esc` | the escape key | types e, s, c |
| `{esc}` | the escape key | taps escape |
| `^c` | ctrl+c | types ^ and c |
| `{ctrl down}c{ctrl up}` | an error, more than one key | ctrl+c |

```python
import map2

mapper = map2.Mapper()
mapper.map("^h", "Hello world{enter}")  # ctrl+h types a line
mapper.map_key("^j", "^{tab}")          # ctrl+j is ctrl+tab
```

## Characters

A single character is typed through the keyboard layout, the way you would type it yourself:

```python
import map2

writer = map2.Writer()
writer.send("Hi!")  # shift+h, i, shift+1 on a US layout
```

So `"A"` means shift+a, and mapping `"A"` matches shift+a. A character the layout can't type raises
[`map2.ParseError`](#errors). In a sequence, `"\n"` types Enter and `"\t"` types Tab.

## Named keys

Keys that don't type a character have a name: `enter`, `left`, `f13`, `btn_left`. In a sequence, put the
name in braces: `{enter}`. In a key, the braces are optional: `"capslock"` and `"{capslock}"` are the same.

```python
import map2

mapper = map2.Mapper()
mapper.map("f1", "{home}{shift down}{end}{shift up}")  # select the current line
mapper.map("f2", "{left}")   # presses the left arrow key
mapper.map("f3", "\\left")  # types the word "left"
```

Forgetting the braces is easy, so `map()` gives a `UserWarning` when its destination is exactly a key name
(`"left"`) or a modifier prefix and a key (`"^c"`). If you do want to type that word, escape its first
letter as above, or silence the warning with `warnings.filterwarnings`.

### How names are built

- **Case doesn't matter:** `{Enter}` and `{enter}` are the same.
- **`_` and `-` don't matter:** `{page_down}`, `{Page-Down}` and `{pagedown}` are the same.
- **Keyboard keys** use the kernel's evdev name without `KEY_`: `KEY_PAGEDOWN` is `pagedown`. The full name
  works too.
- **Mouse and gamepad buttons** keep their `btn_` prefix: `btn_left`, `btn_south`. Without it, `left` is the
  arrow key.
- **Numpad keys** start with `kp`: `kp1`, `kpenter`, `kpplus`.
- **Modifiers** have a side: `left_ctrl`, `right_alt`.
- **Your own names** start with `&` or `%`, see [Virtual keys and modifiers](#virtual-keys-and-modifiers).

Some keys have a shorter or more familiar name as well:

| Alias | Key |
| --- | --- |
| `escape`, `return`, `del`, `ins`, `bksp`, `caps` | `esc`, `enter`, `delete`, `insert`, `backspace`, `capslock` |
| `pgup`, `pgdn` | `pageup`, `pagedown` |
| `print_screen`, `prtsc` | `sysrq` |
| `lctrl`, `rctrl`, `lshift`, `ralt`, ... | `left_ctrl`, `right_ctrl`, `left_shift`, `right_alt`, ... |
| `altgr` | `right_alt` |
| `control`, `super`, `win` | `ctrl`, `meta`, `meta` |
| `keypad_0` ... `keypad_9` | `kp0` ... `kp9` |

A few names aren't what you'd guess: the menu key is `compose`, `.` is `dot` and `` ` `` is `grave`. See
[Easily confused names](/map2/reference/keys/#easily-confused-names).

### Characters and positions

One character goes through the layout, with or without braces. A longer name is a position on the keyboard.
On a German keyboard, where Y and Z are swapped:

| Text | Key |
| --- | --- |
| `z`, `{z}` | the key labelled Z |
| `{key_z}` | the key where a US keyboard has Z, labelled Y |

Use `key_` names when you care about where the key is, for example for WASD. Write `"{key_1}"` for the first
key of the digit row on a French keyboard, where `"1"` means shift and that key.

## Modifiers

In a **key**, put these characters in front to add modifiers:

| Prefix | Modifier |
| --- | --- |
| `^` | ctrl |
| `!` | alt |
| `+` | shift |
| `#` | meta (the "Windows" key) |

They match the left and the right key. To ask for one side, put its name in braces instead. You can mix
and combine them in any order:

```python
import map2

mapper = map2.Mapper()
mapper.map("^+t", "{f5}")             # ctrl+shift+t
mapper.map("{right_ctrl}c", "{esc}")  # c with the right ctrl only
mapper.map("{left_alt}+{f1}", "hi")   # left alt+shift+f1
mapper.map_key("!u", "#+w")           # alt+u is meta+shift+w
```

A name without a side depends on where you write it. In front of another key, `{ctrl}` means either side,
like `^`. On its own it is the left key: `{ctrl down}` presses left ctrl, and `map("ctrl", ...)` maps only
left ctrl.

Other modifiers must be up. `"^c"` doesn't fire while shift is held too, and `"c"` doesn't fire while ctrl
is held. Put `*` in front to allow more modifiers: `"*^c"` fires for ctrl+c and ctrl+shift+c. See
[Exact modifier matching](/map2/guides/mapping-keys/#exact-modifier-matching) and
[Extra modifiers with `*`](/map2/guides/mapping-keys/#extra-modifiers-with-).

In a **sequence**, `^ ! + #` are plain characters: `"1+1"` types 1+1. Hold the modifier instead, as the
next section shows.

## Key states

In a sequence, a key in braces is pressed and released. Add a state to send only one event:

| Syntax | Sends |
| --- | --- |
| `{a}` | a down, then a up |
| `{a down}` | a down; it stays held |
| `{a up}` | a up |
| `{a repeat}` | an auto-repeat of a; from a mapper, only while it holds a |

This is how you type a combo in a sequence:

```python
import map2

mapper = map2.Mapper()
mapper.map("f5", "{ctrl down}{shift down}t{shift up}{ctrl up}")  # ctrl+shift+t
mapper.map("f6", "{ctrl down}ac{ctrl up}")                      # ctrl+a, then ctrl+c
```

Give every `{x down}` a matching `{x up}`. If you forget one, the key stays down until
[`reset()` or the end of the script](/map2/guides/state-and-control/) releases it.

In the key you map, a state limits the mapping to that event: `"a down"` or `"{a down}"` fires only on the
press. See [Key states as sources](/map2/guides/mapping-keys/#key-states-as-sources).

## Virtual keys and modifiers

[Virtual keys and modifiers](/map2/guides/virtual-keys/) exist only inside map2. A modifier is `&name`, a key
is `%name`:

```python
import map2

base, layer = map2.Mapper(), map2.Mapper()
map2.link([base, layer])
base.map("capslock", "{&nav}")    # hold the virtual modifier &nav
layer.map("{&nav}h", "{left}")    # h while &nav is held
base.map("f13", "{%launch}")      # tap the virtual key %launch
layer.map("%launch", "hello")
```

In a sequence they need braces: `"&nav"` types the text &nav.

## Escaping

A backslash turns the next character into plain text: `\{` types `{`, `\}` types `}`, `\\` types a
backslash. In a key, `\^` is the ^ character and not the ctrl prefix. Python uses `\` too, so write raw
strings:

```python
import map2

mapper = map2.Mapper()
mapper.map(r"\^", "^")            # the ^ key (shift+6) types ^ unchanged
mapper.map("f6", r"\{braces\}")   # types {braces}
mapper.map("f7", r"C:\\Users")    # types C:\Users
```

A single `\` at the end of a string is an error.

## Mouse and axis movement

A sequence can move the mouse, scroll, or set a gamepad axis with `{relative AXIS VALUE}` and
`{absolute AXIS VALUE}`:

```python
import map2

mapper = map2.Mapper()
mapper.map("f8", "{relative X 25}")      # move the pointer 25 units right
mapper.map("f9", "{relative WHEEL -1}")  # scroll down one notch
mapper.map("f10", "{absolute HAT0X 1}")  # push the d-pad right
```

Axis names are the evdev names. Case doesn't matter and the `REL_` or `ABS_` prefix is optional: `X`, `rel_x`,
`wheel`, `HAT0X`. The value is a whole number. The Writer must have the axis, see
[Writing output](/map2/guides/writing-output/).

Movement can't have modifiers and can't be the key you map. To react to it, use
[`map_relative()` and `map_absolute()`](/map2/guides/mouse-and-gamepads/).

## Finding key names

`python -m map2 monitor` prints every key you press. It doesn't grab the keyboard, so typing keeps working.
Stop it with Ctrl+C.

```bash
python -m map2 monitor                 # all keyboards
python -m map2 monitor kind=mouse      # all mice
python -m map2 monitor "My Keyboard"   # part of a device name (a regex), or a path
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

The second column is ready to use as the first argument of `map()`, held modifiers included. The exception
is numpad keys such as + and *: they show up as the character they type, but that character means the key in
the main block. Map those by name, for example `kpplus`, see [Numpad](/map2/reference/keys/#numpad).

If a key prints nothing:

1. **Try the other devices.** Many keyboards have a second device for media keys, and mice are not
   keyboards. `python -m map2 devices` lists everything; pass one of its paths to `monitor`.
2. **Check whether Linux sees the key.** Run `sudo evtest`, pick the device and press the key. A line with
   `code 164 (KEY_PLAYPAUSE)` gives you the evdev name, so the map2 name is `playpause`. If you only get a
   code, look it up under [All keys by code](/map2/reference/keys/#all-keys-by-code).
3. **If evtest shows nothing either,** the keyboard handles the key itself. That's common for fn. Some
   keyboards let you change such keys in their own software.

map2 has no name for some codes that were added to the kernel recently, such as `KEY_EMOJI_PICKER`. You
can't map those keys, and a Writer can't send them, so they do nothing while map2 grabs the keyboard.

## Common mistakes

| You wrote | What happens | Write |
| --- | --- | --- |
| `map("capslock", "esc")` | types e, s, c | `map("capslock", "{esc}")` |
| `map("z", "^c")` | types ^ and c | `map_key("z", "^c")` |
| `map("ctrl+a", ...)`, `map("shift+a", ...)` | `map2.ParseError` | `map("^a", ...)`, `map("+a", ...)` |
| `map("^", ...)` | `map2.ParseError`, a prefix without a key | `map(r"\^", ...)` |
| `map("left_up", ...)` for "left, on release" | maps a different key | `map("left up", ...)` |
| `map("btn_a", ...)` | `map2.ParseError` | `map("btn_south", ...)` |
| `map("<", ...)` on a US keyboard | matches only the extra key of ISO keyboards | `map("+,", ...)` |
| `map("a", ...)` and expecting shift+a | shift+a isn't mapped | `map("*a", ...)`, or map `"A"` too |

The last one surprises people most: a mapping without `*` fires only when no other modifier is held.

## Errors

An invalid string raises [`map2.ParseError`](/map2/guides/errors/) (a `ValueError`) at the call that got it.
The error has the position and, for a misspelled name, suggestions:

```python
import map2

mapper = map2.Mapper()
try:
    mapper.map("a", "{pagedwn}")
except map2.ParseError as e:
    print(e.input, e.position, e.hint)
    # {pagedwn} 1 did you mean: pagedown, pageup?
```

`str(e)` shows the string with a marker under the problem.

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
[VirtualWriter](/map2/reference/virtual-writer/).

## See also

- [Mapping keys](/map2/guides/mapping-keys/)
- [Virtual keys and modifiers](/map2/guides/virtual-keys/)
- [Key names](/map2/reference/keys/)
