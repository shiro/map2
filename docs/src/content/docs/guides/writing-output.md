---
title: Writing output
description: Create virtual keyboards, mice and gamepads with Writer, send events yourself, and type any text with VirtualWriter.
---

Everything map2 emits ends up in a **Writer**: a virtual input device (created through
`/dev/uinput`) that your desktop sees as one more keyboard, mouse or gamepad. You usually put one at
the end of a chain, but you can also send events into it directly.

For text that your keyboard layout can't type, there is **VirtualWriter**, which asks the Wayland
compositor to type the text instead of simulating key presses.

## Creating a Writer

There are three ways to decide what the virtual device can do:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")

# 1. a copy of a real device: same name, keys, buttons and axes
keyboard = map2.Writer(clone_from=reader)

# 2. the defaults: keys, buttons and relative axes (a keyboard + mouse)
generic = map2.Writer()

# 3. exactly the capabilities you need
mouse = map2.Writer(device_name="my virtual mouse", capabilities={"rel": True, "buttons": True})

map2.link([reader, keyboard])
map2.wait()
```

### `clone_from`

`clone_from=` copies the name and capabilities of an existing device, but not its
[ids](#device-ids). It accepts:

- a **Reader**: its first open device. Raises `map2.DeviceNotFound` if the Reader has no open device,
  for example a `Reader()` without a filter.
- a **Device**: e.g. one from `reader.devices` or an `on_connect` callback.
- a **path**: `"/dev/input/by-id/..."` or `"/dev/input/eventN"`.

A clone can emit everything the real device can. `clone_from=` can't
be combined with `capabilities=` (`TypeError`).

### `capabilities`

A dict with `keys`, `buttons`, `rel` (all `bool`) and `abs` (`bool`, or a dict of axes with their
ranges). The default is `{"keys": True, "buttons": True, "rel": True}`. Gamepads and tablets need
absolute axes, which are explained in [Mice and
gamepads](/map2/guides/mouse-and-gamepads/#virtual-mice-and-gamepads-capabilities).

### Names

- `device_name=`: what the desktop shows (e.g. in `libinput list-devices`). Default:
  `"Virtual map2 output"`, or the cloned device's name.
- `name=`: the node's name in map2 error messages and logs.

The `model=`, `layout=`, `variant=` and `options=` options set the XKB layout the Writer uses to
turn characters in `send()` into keys. Use the same layout as your desktop. The default comes from
[`map2.default()`](/map2/reference/map2/).

### Device ids

Some programs look at a device's ids to decide how to treat it. libinput, for example, turns the
touchpad off while you type, but only for keyboards it knows are built into the laptop. By default the
ids of a virtual device are 0, also with `clone_from=`, so this stops working once map2 grabs the
keyboard. Copy the ids of the real keyboard to get it back:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
keyboard = reader.devices[0]
writer = map2.Writer(
    clone_from=keyboard,
    bustype=keyboard.bustype,
    vendor=keyboard.vendor,
    product=keyboard.product,
)

map2.link([reader, writer])
map2.wait()
```

`version=` and `phys=` (the physical location) can be set the same way. All of them also work without
`clone_from=`: `bustype=0x11` makes a Writer look like a PS/2 keyboard, which libinput treats as built
in. The kernel has no way to set `uniq` on a virtual device.

Programs that pick devices by their ids, including other map2 scripts, can't tell such a Writer from the
real device. In a map2 filter, add the `name` or `phys` to tell them apart.

## Sending events yourself

`writer.send(sequence)` writes a [key sequence](/map2/guides/keys-and-sequences/) straight to the
device, without going through any mapper:

```python
import map2

writer = map2.Writer(capabilities={"keys": True})

writer.send("Hello world!")                 # characters are typed (shift is added for capitals)
writer.send("{ctrl down}a{ctrl up}")        # ctrl+a
writer.send("{left_shift down}")            # hold shift ...
writer.flush()                              # wait until it is written
print(writer.pressed_keys)                  # frozenset({'left_shift'})
writer.release_all()                        # ... and release everything that is still held

map2.wait()
```

`send()` is safe to call from callbacks and from other threads. It raises `map2.ParseError` for an
invalid sequence and `map2.NodeClosed` after `close()`.

`send()` holds keys on its own, next to the nodes linked into the Writer (see
[several sources](#several-sources-into-one-writer) below). If you hold ctrl on the keyboard while a
callback sends `"{ctrl down}c{ctrl up}"`, ctrl stays held: the Writer only releases it when you let go.
A `{key up}` for a key that `send()` didn't press is ignored; `release_all()` releases keys no matter
who holds them.

Sending to the Writer bypasses the mappers. To feed events *through* the mappings, send to a source
node instead: `reader.send(...)` acts as if a device had produced them, and `mapper.send(...)` feeds
that mapper's input. See [Routing](/map2/guides/routing/).

## Flushing, releasing and closing

| Member | What it does |
| --- | --- |
| `pressed_keys` | the keys the virtual device currently holds (canonical names such as `"left_ctrl"`) |
| `flush(timeout=1000)` | waits until everything queued so far is written (`map2.Timeout` past `timeout`) |
| `release_all(timeout=1000)` | releases every held key, whoever holds it (after what is already queued), and waits for it |
| `close(timeout=1000)` | writes what is queued, releases every held key and removes the device; calling it again does nothing |
| `closed` | whether `close()` was called |

You rarely need these, since map2 releases every key it holds and removes all virtual devices at
shutdown (the end of the script, Ctrl+C, `SIGTERM`, `map2.exit()`). See [Running and
stopping](/map2/guides/shutdown/).

A short script that only types something and exits should end inside
[`with map2.session():`](/map2/guides/shutdown/), which flushes everything and removes the device
when the block ends. It should also wait a moment before typing: the desktop misses what a new
device sends before it has opened it.

```python
import map2
import time

with map2.session():
    reader = map2.Reader()
    writer = map2.Writer(capabilities={"keys": True})
    map2.link([reader, writer])

    time.sleep(1)
    reader.send("Hello world!")
```

`close()` on its own is useful when a script swaps devices while it runs:

```python
import map2

writer = map2.Writer(capabilities={"keys": True})
writer.send("bye")
writer.close()        # the virtual keyboard disappears

try:
    writer.send("x")
except map2.NodeClosed:
    print("closed:", writer.closed)  # closed: True
```

Before the device disappears, `close()` (and shutdown) keep it around for 20 ms after its last event,
so the desktop and other programs that read it see everything. `Writer(close_delay=...)` changes
that pause; `0` removes the device right away.

## Several writers

Each Writer is its own device. Use several when the outputs are different kinds of devices, e.g. a
keyboard and a gamepad, or to keep a device's events apart:

```python
import map2

kbd = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mouse_in = map2.Reader(filter="/dev/input/by-id/my-mouse")

kbd_mapper = map2.Mapper()
kbd_out = map2.Writer(clone_from=kbd)
mouse_out = map2.Writer(clone_from=mouse_in)

map2.link([kbd, kbd_mapper, kbd_out])
map2.link([mouse_in, mouse_out])

# keys can still act on the mouse
kbd_mapper.map("f12", lambda key, state: mouse_out.send("{btn_middle}") if state == "down" else None)

map2.wait()
```

### Several sources into one Writer

Several sources may also link into one Writer, which writes their events in the order they arrive.
Like a desktop with two keyboards, the Writer counts who holds each key: the key goes down when the
first source presses it and up when the last one releases it. Hold shift on both keyboards, release it
on one, and shift stays held.

- Each device of a Reader counts on its own, and so does a Device linked directly.
- A mapper counts as one source: it already merges the keys of everything linked into it.
- The Writer's own `send()` counts as one more source.

When a device is unplugged, or a link into the Writer is removed (`unlink_from()`, `unlink_to()`,
`insert_before()` and the like), the keys that only that source held are released. After
`release_all()` the Writer forgets every hold: the sources' own releases of those keys aren't written
again.

## VirtualWriter: typing any text

`map2.VirtualWriter()` types text through the compositor's virtual-keyboard protocol
(`zwp_virtual_keyboard_v1`). It is not a uinput device and doesn't depend on your keyboard layout,
so it can type any Unicode character. It needs no access to `/dev/uinput`.

```py
import map2

virtual = map2.VirtualWriter()

virtual.send("hello world")   # literal text, not a key sequence: "{enter}" types the braces
virtual.send("∇⋅∇ψ = ρ  兎  🙂")
```

Limitations:

- It only works on Wayland compositors with that protocol: Sway, Hyprland, river, labwc and other
  wlroots-based compositors. Elsewhere (X11, GNOME, KDE Plasma) the constructor raises
  [`map2.BackendUnavailable`](/map2/guides/errors/).
- It is **not a node**: you can't link it. Call `send()` from a callback instead.
- `send()` takes literal text. It raises `map2.Error` if typing fails.

To keep a script working everywhere, make `VirtualWriter` optional:

```py
import map2

try:
    virtual = map2.VirtualWriter()
except map2.BackendUnavailable:
    virtual = None

def type_text(text):
    if virtual is not None:
        virtual.send(text)
    else:
        print("can't type", text, "on this desktop")
```

A common use is a [hotstring](/map2/guides/text-mapping/#keyboard-layouts-and-non-ascii-text) that
types characters your layout doesn't have.

## See also

- [Writer reference](/map2/reference/writer/), [VirtualWriter reference](/map2/reference/virtual-writer/)
- [Running without root](/map2/guides/secure-setup/): access to `/dev/uinput` without root
- [Hello world example](/map2/examples/hello-world/)
