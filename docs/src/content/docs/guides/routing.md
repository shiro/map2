---
title: Routing
description: Link readers, mappers and writers into a graph that defines where events flow.
sidebar:
  order: 5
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
|---|---|---|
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
|---|---|---|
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

Events must not loop. A link that would close a cycle raises `ValueError`, and the graph is left
unchanged:

```python
import map2

a, b = map2.Mapper(name="a"), map2.Mapper(name="b")
a.link_to(b)
try:
    b.link_to(a)
except ValueError as e:
    print(e)  # linking 'b' to 'a' would create a cycle ('a' already leads to 'b')
```

Linking a node to itself is rejected the same way.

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
