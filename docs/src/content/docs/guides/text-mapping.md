---
title: Text mapping (hotstrings)
description: Replace typed words with other text, or run a function when you type them, with TextMapper.
---

A `TextMapper` watches what you type. When the typed text ends with a string you mapped, map2 erases
that string with backspaces and types the replacement, or calls your function. Tools like AutoHotkey
call these *hotstrings*.

```python title="hotstrings.py"
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
text = map2.TextMapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, text, writer])

# typing "btw" turns it into "by the way"
text.map("btw", "by the way")
# case-sensitive, and characters typed with shift count
text.map("@@", "me@example.com")
# key sequences work too: {enter} presses enter
text.map(";sig", "Best regards,{enter}Me")

map2.wait()
```

Replace the filter with your own keyboard (see [Choosing devices](/map2/guides/devices/)).

## What triggers a hotstring

Every key you type passes through unchanged. The TextMapper also remembers the characters you typed
(the last 32, or as many as the longest hotstring has). A hotstring fires on the key press that
completes it: as soon as you type the w of "btw", map2 releases that w, sends three backspaces and
then "by the way". The rest of that key press (its repeats and release) is ignored, so holding the w
a bit longer types nothing extra.

- **Matching is on the end of the typed text**, even in the middle of a word: typing "subtwo" fires
  "btw". Start hotstrings with a character you don't otherwise type in that position, such as `;`
  or a doubled letter (`;sig`, `@@`).
- **Case-sensitive**: "btw" doesn't match "BTW", whether you type it with shift or with Caps Lock. Map
  both if you want both. A Caps Lock press on a keyboard that map2 doesn't read goes unnoticed. If your
  desktop uses an XKB option such as `ctrl:nocaps`, set it in `map2.default(options=...)` too.
- **The longest match wins** if several hotstrings end the same way (`"btw"` beats `"tw"`).
- **The text is matched as characters**, so `"@@"` matches shift+2 twice on a US layout. Held shift
  is lifted while map2 sends the backspaces, and restored afterwards.
- **After a match, the buffer is cleared**, so the replacement can't trigger another hotstring.

The arguments of `map(text, to)` are positional. `text` is plain text, taken literally (`{` is a
brace here, not a key name), of any length, and can't be empty (`ValueError`). `to` is a
[key sequence](/map2/guides/keys-and-sequences/) or a callable.

## What resets the buffer

The TextMapper forgets what you typed, so a hotstring can't span these keys:

- typing a key while **ctrl, meta or left alt** is held (shortcuts aren't text; AltGr, the right alt,
  is fine since it types characters),
- **Delete, Enter, Escape, Tab**, the **arrow keys**, Home, End, Page Up, Page Down, Insert,
- **mouse buttons** (when the mouse goes through the same TextMapper),
- keys that don't type a character, such as F1 or the numpad digits without Num Lock (Caps Lock and Num Lock are
  fine).

**Backspace** removes the last character from the buffer, so correcting a typo works: b, t, x,
Backspace, w still fires "btw".

Holding a key down counts too: each auto-repeat the application sees is one more character (or, for
Backspace, one more deletion), so the buffer stays equal to the text on screen.

## Calling a function

A callable runs once per match as `callback(text, state)`, with the matched text and `"down"`. It
runs after the backspaces, with a delay of 10 ms per erased character so applications can keep up.
Change the delay with `TextMapper(callback_delay=...)`: raise it for an application that lags
behind, or use `0` to run the callback right away. Return a key sequence to type it, or `None` to
type nothing:

```python
import datetime
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
text = map2.TextMapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, text, writer])

# ";date" is replaced by today's date
text.map(";date", lambda: datetime.date.today().isoformat())

# or just do something, and type nothing
def hello(text, state):
    print(f"you typed {text!r}")  # "you typed ';hi'"

text.map(";hi", hello)

map2.wait()
```

See [Callbacks](/map2/guides/callbacks/) for the general rules.

## Keyboard layouts and non-ASCII text

The TextMapper needs to know which character each key types, so it uses an XKB keyboard layout:
`us` unless you set another one with [`map2.default()`](/map2/reference/map2/) or the `layout=`
option. Both the hotstring and the replacement may only contain characters that layout can type.
Anything else raises `map2.ParseError` when you call `map()`:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
text = map2.TextMapper(layout="de")
writer = map2.Writer(clone_from=reader, layout="de")
map2.link([reader, text, writer])

text.map("gruss", "Grüße")  # ü and ß exist on the German layout

map2.wait()
```

Use the same layout as your desktop. Set it on the Writer too: the Writer turns characters in
`send()` into keys with its own layout.

To type characters your layout doesn't have (emoji, kanji, math symbols), you need a
[VirtualWriter](/map2/guides/writing-output/#virtualwriter-typing-any-text). It types text through
the Wayland compositor instead of pressing keys, which only works on compositors that support the
virtual-keyboard protocol:

```py
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
text = map2.TextMapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, text, writer])

virtual = map2.VirtualWriter()  # BackendUnavailable on X11, GNOME, KDE
text.map("usagi", lambda: virtual.send("兎"))

map2.wait()
```

## State

`state().buffer` is the text the TextMapper remembers right now. `reset()` clears it. See
[State and control](/map2/guides/state-and-control/).

## See also

- [TextMapper reference](/map2/reference/text-mapper/)
- [Text mapping example](/map2/examples/text-mapping/)
