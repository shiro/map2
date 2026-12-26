---
title: Your first script
description: Write, run and stop a small script that remaps your keyboard.
sidebar:
  order: 2
---

A map2 script is a normal Python file. It builds a small pipeline (read from the keyboard, change
the events, write them to a virtual keyboard) and then waits while map2 does the work in the
background. This page builds one step by step. Make sure you finished
[Installation](/map2/getting-started/installation/) first.

## 1. Read from your keyboard

A `Reader` opens the input devices that match its `filter` and grabs them, so the rest of the
system no longer sees their events directly:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
```

Replace the path with your keyboard, as found with `map2.list_devices()`. A device name pattern
(`re.compile("Keychron")`) or `{"kind": "keyboard"}` work too, see
[Choosing devices](/map2/guides/devices/#filter).

The grab waits until you've released every key on the device, so the Enter key you pressed to
start the script doesn't get stuck.

## 2. Add a mapper and a writer, and link them

A `Mapper` holds your mappings. A `Writer` creates a virtual keyboard, the device the rest of the
system now reads from. `clone_from=reader` gives it the name and keys of your real keyboard.
`map2.link` connects the three in order:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)

map2.link([reader, mapper, writer])
```

Without the link, events would stop at the reader: the keyboard would be grabbed and do nothing.

## 3. Map some keys

`map(src, dst)` takes the key to change and what it should do instead:

```python
import map2

mapper = map2.Mapper()

mapper.map("capslock", "{esc}")  # capslock acts as esc, also when held
mapper.map("^h", "{backspace}")  # ctrl+h is backspace
mapper.map("!{left}", "{home}")  # alt+left goes to the start of the line
mapper.map("f12", "hello world!")  # f12 types a sentence
```

A single key maps as a key: holding capslock holds esc. A longer string is a key sequence, typed
when you press the key. Special keys go in braces (`"{esc}"`, `"{left}"`): a plain `"esc"` would
type the three letters. In the key you map *from*, `^`, `!`, `+` and `#` stand for ctrl, alt, shift
and meta (`"^h"` is ctrl+h); in a sequence they are typed as characters, so to send a combo use
`map_key("^!u", "#+w")` or `"{ctrl down}c{ctrl up}"`. The full syntax is in
[Keys and key sequences](/map2/guides/keys-and-sequences/).

## 4. Run Python code on a key

Map a key to a function to decide in Python what happens. The function is called for every state
of the key (`"down"`, `"repeat"` and `"up"`), so check the state if you want to act once per press:

```python
import map2

mapper = map2.Mapper()
presses = 0


def count(key, state):
    global presses
    if state != "down":
        return None  # ignore repeat and up
    presses += 1
    print(f"{key} pressed {presses} times")
    if presses % 10 == 0:
        return "{volumeup}"  # every 10th press turns the volume up


mapper.map("f9", count)
```

Return `None` to emit nothing, a key sequence string to type it, or `True` to let the original key
through. See [Callbacks](/map2/guides/callbacks/).

## 5. Wait

`map2.wait()` blocks until you press Ctrl+C (or the script gets SIGTERM/SIGHUP). Your mappings run
in the background the whole time.

## The complete script

```python title="remap.py"
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

mapper.map("capslock", "{esc}")
mapper.map("^h", "{backspace}")
mapper.map("!{left}", "{home}")
mapper.map("f12", "hello world!")

presses = 0


def count(key, state):
    global presses
    if state != "down":
        return None
    presses += 1
    print(f"{key} pressed {presses} times")
    if presses % 10 == 0:
        return "{volumeup}"


mapper.map("f9", count)

print("running, press Ctrl+C to stop")
map2.wait()
print("stopped")
```

## Running and stopping it

```bash
python remap.py
```

If you get a `map2.DevicePermissionError`, revisit the permission step of
[Installation](/map2/getting-started/installation/).

Press Ctrl+C in the terminal to stop. `map2.wait()` returns and the script ends; on the way out map2
releases every key it was holding, ungrabs your keyboard and removes the virtual device, so your
keyboard works normally again right away. The same cleanup runs when the script is killed with
SIGTERM or crashes with an exception.

:::tip
Mapping mistakes can make the keyboard hard to use. Keep the terminal you started the script from
focused while trying out new mappings, so Ctrl+C is always one keystroke away.
:::

## Next steps

- [How it works](/map2/getting-started/how-it-works/): what readers, mappers, writers and links do.
- [Mapping keys](/map2/guides/mapping-keys/): everything `map()` can do.
- [Examples](/map2/examples/hello-world/): complete scripts to copy from.
- [Autostart](/map2/guides/autostart/): start the script when you log in.
