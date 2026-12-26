---
title: How it works
description: Nodes, links, grabbing and the virtual output device, the model behind every map2 script.
sidebar:
  order: 3
---

Every map2 script builds a small graph of **nodes** connected by **links**. Input events enter the
graph at a source, flow along the links through mappers, and leave it at a writer. Once you know
the three kinds of nodes, every script reads the same way.

```text
 keyboard ──► Reader ──► Mapper ──► Writer ──► virtual keyboard ──► your desktop
 (grabbed)                                      (uinput)
```

## Nodes

**Sources** produce events.

- A `Reader` reads from every input device that matches its `filter` and picks up matching devices
  that are plugged in later. Without a filter it reads nothing and only emits what you `send()`
  into it.
- A `Device` is one open device. You get them from `reader.devices` or `reader.on_connect`, and can
  link a single device on its own, e.g. to treat two identical keyboards differently.

**Mappers** receive events, change them and pass them on.

- `Mapper` remaps keys and combos and runs callbacks.
- `ModifierMapper` turns a key such as capslock into a modifier with its own mappings.
- `ChordMapper` reacts to keys pressed together.
- `TextMapper` replaces typed words (hotstrings).

**Writers** are where events leave the graph.

- A `Writer` creates a virtual input device through `/dev/uinput` and writes events to it. To the
  rest of the system it is an ordinary keyboard, mouse or gamepad.

## Links

`map2.link([a, b, c])` links `a` to `b` and `b` to `c`. Events flow only along links, in that
direction. A node can have several outgoing links (every target receives every event) and several
incoming ones (events are merged), so you can build more than one chain:

```python
import map2

keyboard = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mouse = map2.Reader(filter="/dev/input/by-id/my-mouse")
mapper = map2.Mapper()
writer = map2.Writer(capabilities={"keys": True, "buttons": True, "rel": True})

map2.link([keyboard, mapper, writer])
map2.link([mouse, writer])  # mouse events go straight to the writer

map2.wait()
```

Links can be changed while the script runs (`unlink`, `insert_after`, ...), and may form loops
(a hop limit stops events that would go around forever). Linked nodes stay alive even without a variable. See
[Routing](/map2/guides/routing/).

## Grabbing

When a `Reader` opens a device it **grabs** it: the kernel then delivers that device's events only
to map2, and your desktop sees only what the writer emits. That's what lets a mapping *replace* a
key rather than add to it.

By default the grab waits until no key is held on the device, so keys you're holding when the
script starts (like Enter) are released normally first. `grab_immediately=True` grabs right away,
and `grab=False` reads without grabbing: other programs still get the original events, which is
what you want for scripts that only watch input. See [Choosing devices](/map2/guides/devices/).

## Events

Events are what the kernel reports: a key or button going down, repeating or up, relative motion
(mouse movement, scroll wheels) and absolute axes (gamepad sticks, touchpads). Mappers look at key
events and pass everything they don't handle on unchanged. A mapping that emits text is turned
into key presses using the keyboard layout (US by default, see
[Writing output](/map2/guides/writing-output/)).

## Why keys don't get stuck

map2 decides what a key does when it goes **down**, and remembers it. The key's repeats and its
release then follow that decision, even if the mappings, the active window or the held modifiers
change in the meantime. If `capslock` was pressed as `esc`, releasing it releases `esc`.

The same bookkeeping makes cleanup reliable:

- When a modifier is released so that a mapping no longer matches (`^a` mapped to `b`, release ctrl
  while still holding `a`), `b` is released right away.
- When a device is unplugged or a reader closed, the keys it was holding are released downstream.
- When the script ends, by Ctrl+C, SIGTERM, an exception or `map2.exit()`, map2 releases every key it
  pressed, ungrabs the devices and removes the virtual devices.
- `reset()` on a node, or `map2.reset_all()`, releases what is held on demand.

See [State and control](/map2/guides/state-and-control/) and [Running and stopping](/map2/guides/shutdown/).

## Threads and callbacks

map2 processes events on its own background threads; your main thread only builds the graph and
then sits in `map2.wait()`. Each node handles its events one at a time, in order, and your Python
callbacks run in that flow. Keep callbacks short: a callback that sleeps holds up the events behind
it. Callbacks may call any map2 method, including changing mappings and links. If you need to do
something slow, start a thread from the callback.

Errors raised in a callback don't stop the script: they're logged (logger `"map2"`) and the event
is dropped. See [Handling errors](/map2/guides/errors/).

## Defaults and tuning

Every timing and limit map2 uses has a default that suits most setups, and none of them is fixed.
Settings that belong to one node are arguments of its constructor: how close together chord keys must
be (`ChordMapper(timeout=...)`), how long a grab waits for held keys (`Reader(grab_timeout=...)`),
how long a tap of a custom modifier lasts (`ModifierMapper(tap_duration=...)`), and so on; the
guides introduce each one where it matters. Settings for the whole script, such as the keyboard
layout, the loop limits and the callback and shutdown timeouts, go through
[`map2.default()`](/map2/reference/map2/#defaultoptions).

Every duration in map2 is a number of milliseconds: the chord window (`timeout=50`), the timeout of
a call that waits (`sync(timeout=500)`), the time a key has been held (`held_for`) and the virtual clock
in tests (`advance(50)`).

## Next steps

- [Mapping keys](/map2/guides/mapping-keys/) and [Callbacks](/map2/guides/callbacks/)
- [Choosing devices](/map2/guides/devices/): filters, hotplug and grabbing in detail
- [Testing your scripts](/map2/guides/testing/): check your mappings without real devices
