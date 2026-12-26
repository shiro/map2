---
title: Routing
description: Link readers, mappers and writers into a graph that defines where events flow.
sidebar:
  order: 10
---

A map2 script is a graph of **nodes**. Events flow along **links**, from sources (a
[Reader](/map2/reference/reader/) or a [Device](/map2/reference/device/)) through mappers to
[Writers](/map2/reference/writer/), which hand them to the desktop.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)

map2.link([reader, mapper, writer])  # reader -> mapper -> writer
map2.wait()
```

| Node | Can link to it | Can link from it |
| --- | --- | --- |
| `Reader`, `Device` | no | yes |
| `Mapper`, `ModifierMapper`, `ChordMapper`, `TextMapper` | yes | yes |
| `Writer` | yes | no |

An event that isn't linked anywhere is gone. A Reader without links (and grabbed devices) swallows
the keyboard; a mapper without outgoing links swallows what reaches it.

## Linking

`map2.link([a, b, c])` links each node to the next: `a.link_to(b)`, then `b.link_to(c)`.
`map2.unlink([a, b, c])` removes those links again. The methods on the nodes do the same one link
at a time:

| Method | Available on | Effect |
| --- | --- | --- |
| `a.link_to(b)` | sources and mappers | events from `a` go to `b` |
| `b.link_from(a)` | mappers and writers | the same, seen from `b` |
| `a.unlink_to(b)`, `b.unlink_from(a)` | | removes that link; returns whether it existed |
| `a.unlink_to_all()`, `b.unlink_from_all()` | | removes all outgoing / incoming links |
| `n.unlink_all()` | every node | removes all links of `n` |
| `m.insert_after(x)` | sources and mappers | puts mapper `x` between `m` and everything `m` links to |
| `m.insert_before(x)` | mappers | puts mapper `x` between `m` and everything linked to `m` |

`map2.link()` and `map2.unlink()` raise `TypeError` for a node in the wrong position (a Writer as a
source, a Reader as a destination); a Writer simply has no `link_to()` method and a Reader no
`link_from()`. Linking twice is harmless.

`insert_after()` and `insert_before()` add a layer to a running graph without knowing its
neighbours:

```python
import map2

reader = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([reader, mapper, writer])

debug = map2.Mapper(name="debug")
debug.map_fallback(lambda key, state: print(key, state) or True)
mapper.insert_after(debug)  # reader -> mapper -> debug -> writer
```

## Inspecting links

`next` and `prev` are properties listing a node's neighbours (a new list each time; change links
with the methods above):

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

print(reader.next)  # [<Mapper 'mapper 1'>]
print(mapper.prev, mapper.next)
print(writer.prev)
```

Readers and Devices have only `next`, Writers only `prev`.

## Fan-in and fan-out

A node can have several inputs and several outputs. Every linked node gets every event.

Two keyboards into one mapper (fan-in):

```python
import re
import map2

laptop = map2.Reader(filter=re.compile("My Keyboard"))
external = map2.Reader(filter=re.compile("Ergo Keyboard"))
mapper = map2.Mapper()
writer = map2.Writer(capabilities={"keys": True})

map2.link([laptop, mapper, writer])
external.link_to(mapper)

mapper.map("capslock", "{esc}")  # applies to both keyboards
map2.wait()
```

The mapper keeps one set of held keys and modifiers for all its inputs, so shift on one keyboard
counts for keys on the other. Use `modifier_scope=` or one mapper per keyboard to keep them apart,
see [Mapping keys](/map2/guides/mapping-keys/#modifier-scope).

One reader into two chains (fan-out), e.g. remapping plus a read-only logger:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

logger = map2.Mapper(name="logger")  # no writer: just watches
logger.map_fallback(lambda key, state: print(key, state))
reader.link_to(logger)
map2.wait()
```

Don't link one source to two Writers unless you mean it: the desktop then receives every key
twice.

## Chaining mappers

Mappers in a row form layers: each one sees the output of the one before it. This lets a later
mapper match keys that an earlier one produced:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
base = map2.Mapper(name="base")
shortcuts = map2.Mapper(name="shortcuts")
writer = map2.Writer(clone_from=reader)
map2.link([reader, base, shortcuts, writer])

base.map_key("capslock", "left_ctrl")  # capslock is now a ctrl key...
shortcuts.map("^c", "{esc}")           # ...so capslock+c gives esc here
map2.wait()
```

A single mapper can't do this: its mappings match the keys you press, not the keys it emits.
Order matters too. With the two mappers swapped, `shortcuts` would see capslock+c and not match.

## Cycles

Links may form loops: a node can be linked back to an earlier node, or to itself. A callback may
also send keys into its own node, or into a node that leads back to it. This is useful for feedback
setups, but an event can then go around forever. map2 stops that with a **hop limit**.

Every event counts the nodes it has passed through:

- Events from a device (or from `send()` in your main code) start at 0.
- Each node that handles an event adds 1 to whatever it emits because of it: the key passed through,
  a remapped key, a typed sequence, what a callback returns, keys released for it later.
- Keys a callback sends (`send()`, `press()`, `tap()`, `send_after()`, `Reader.send()`,
  `Device.send()`) continue the count of the key that called the callback, also from an
  `async def` callback and from tasks or `asyncio.to_thread()` calls it starts. Each call starts at
  the same value, so sending three keys in one callback doesn't count three times.

When an event reaches the limit (64 nodes by default), the node that would handle it drops it and
reports a [`map2.LoopError`](/map2/reference/errors/#looperror) through the normal error handling
([`map2.on_error`](/map2/reference/map2/#on_errorhandler) or the log). It is reported once per burst,
not for every dropped event, and the message names the key and the last nodes it went through.
Key releases are never dropped, and neither are `reset()`, `release_all()` or the releases sent when
a device goes away, so a loop that was cut leaves no key stuck. The nodes keep working.

A loop that ends on its own is fine. Here `a` and `b` hand a key back and forth until `a` drops it:

```python
import map2

a, b = map2.Mapper(name="a"), map2.Mapper(name="b")
writer = map2.Writer(name="out")
map2.link([a, b, a])
b.link_to(writer)
a.map("1", "2")
b.map("2", "3")
a.map("3", "4")
b.map("4", "5")
a.nop("5")   # the end of the loop
# pressing 1 sends 3 and 5 to the writer: 4 hops, far below the limit
```

A plain forwarding loop doesn't end: every key that comes in goes around until the limit cuts it.
Mouse movement and other events go around such a loop too, and each pass reaches the nodes linked
after it again. Map keys that enter a loop so they leave it, like `a.nop("5")` above.

Change the limit with [`map2.default(max_hops=...)`](/map2/reference/map2/#defaultoptions); it applies
right away:

```python
import map2

map2.default(max_hops=16)    # long chains or deep loops: raise it; tight setups: lower it
map2.default(max_hops=None)  # back to 64
```

The hop limit bounds how deep a loop goes, not how wide: a loop whose nodes send out more events than
come in multiplies them at every pass. So a node also accepts only `max_loop_events` (1000) events
that went around a loop per burst, and drops the rest of it with a `map2.LoopError`:

```python
import map2

map2.default(max_loop_events=200)   # tighter budget
map2.default(max_loop_events=None)  # no breadth check
```

What the hop count can't follow: keys sent from threads you start yourself (`threading.Thread`)
start at 0 again, like keys sent from your main code. A loop that goes through your own thread
(a callback starts a thread that sends a key that calls the callback again) is never cut, so
avoid it, or pass the work back through map2 instead (`asyncio.to_thread()` from an `async def`
callback keeps the count).

## Nodes stay alive while linked

You don't need a variable for every node. A Reader with a `filter=` is kept alive by map2 until it
is closed or the script ends, and a node is kept alive by the nodes linked to it, so the whole
chain behind a Reader stays in place:

```python
import map2

writer = map2.Writer(capabilities={"keys": True})
for name in ["My Keyboard", "Ergo Keyboard"]:
    mapper = map2.Mapper(name=name)
    mapper.map("capslock", "{esc}")
    map2.link([map2.Reader(filter={"name": name}), mapper, writer])
map2.wait()
```

Links don't keep the node they come *from* alive: keep a variable for a filterless
`map2.Reader()` you `send()` into. Once you unlink a node and drop your last reference, it is
freed. To change a node later, keep a reference, or find it again through `next`/`prev`.

## See also

- [How it works](/map2/getting-started/how-it-works/)
- [State and control](/map2/guides/state-and-control/)
- [Routing methods](/map2/reference/mapper/#routing-methods) in the Mapper reference
