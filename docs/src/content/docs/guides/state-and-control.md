---
title: State and control
description: Inspect what nodes hold, and press, release or reset keys from your script.
sidebar:
  order: 13
---

Every node knows which keys it receives and which it holds down on its output. You can read that
state, and act on it: press keys on behalf of the script, release everything, or reset a node
after a mode switch.

```python
import map2

reader = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")

reader.send("{left_ctrl down}{a down}")
mapper.sync()                 # wait until the mapper processed it
print(mapper.pressed_keys)    # frozenset({'left_ctrl', 'a'})
print(mapper.modifiers)       # frozenset({'left_ctrl'})
print(mapper.output_keys)     # frozenset({'left_ctrl', 'a'}): ctrl+a doesn't match "a"
mapper.reset()                # release what the mapper holds
```

## Properties

All key sets are `frozenset`s of map2's own [key names](/map2/reference/keys/), such as `"left_ctrl"`, `"a"`
and `"btn_left"`. Aliases don't appear in them.

| Property | On | Meaning |
| --- | --- | --- |
| `pressed_keys` | mappers | keys held on the node's input |
| `modifiers` | mappers | modifiers used for matching: held, and not consumed by a mapping |
| `output_keys` | mappers | keys the node holds down on its output |
| `pressed_keys` | `Reader`, `Device` | keys physically held on the device(s), forwarded or not |
| `pressed_keys` | `Writer` | keys the virtual device holds down |
| `name` | all nodes | `name=`, or an automatic name like `"mapper 1"` |
| `next`, `prev` | see [Routing](/map2/guides/routing/#inspecting-links) | linked nodes |

`mapper.is_held(key)` checks one key. Kind names match either side (`"ctrl"`), sided names only
that side (`"left_ctrl"`). `side="output"` checks the output instead of the input:

```python
import map2

mapper = map2.Mapper()
if mapper.is_held("shift"):
    print("shift is held")
if mapper.is_held("b", side="output"):
    print("the mapper is holding b down")
```

On the input side, modifiers are checked against `modifiers`, i.e. what matching sees.

## Snapshots with `state()`

Reading several properties one after the other can mix two moments: a key may arrive in between.
`mapper.state()` returns one consistent [NodeState](/map2/reference/node-state/), taken after the
node finished processing a message:

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("capslock", "{esc}")

reader.send("{capslock down}")
mapper.sync()
state = mapper.state()
print(state.pressed_keys, state.output_keys)
for entry in state.active:
    print(entry)
# {'key': 'capslock', 'source': 'upstream', 'trigger': '{capslock}', 'kind': 'hold',
#  'outputs': frozenset({'esc'}), 'held_for': 12.5}
reader.send("{capslock up}")
```

| Field | Meaning |
| --- | --- |
| `pressed_keys`, `modifiers`, `output_keys` | as the properties above |
| `pressed_keys_by_source` | input keys per source: `"upstream"`, `"script"` (sent from Python), `"source <n>"` |
| `active` | one dict per held input key: `key`, `source`, `trigger` (the mapping it fired, or `None`), `kind` (`"passthrough"`, `"hold"`, `"consumed"`, `"callback"`, `"swallowed"`), `outputs`, `held_for` (milliseconds) |
| `seq` | number of messages the node has processed |
| `buffer` | TextMapper: the recently typed text used for matching |
| `pending`, `consumed` | ChordMapper: keys waiting for the chord timeout; keys whose release is swallowed |
| `trigger_down`, `tap_pending`, `holding` | ModifierMapper: the trigger is held; releasing it now would fire the click action; the trigger acts as its `hold=` key |

The node-specific fields are `None` on other node types.

A snapshot isn't synchronized with events still on their way. Call `node.sync()` first when you
need everything sent so far to be included: it blocks until the node has processed every event
queued before the call, and raises [`map2.Timeout`](/map2/reference/errors/#timeout) if that takes too long.

:::note[Inside callbacks]
In a callback, the node's state describes things as they were **before** the current event: in
the `"down"` callback of `f1`, `pressed_keys` doesn't contain `f1` yet. Use the callback's `key`
and `state` arguments for the current event.
:::

## Pressing keys from the script

`press()`, `release()` and `tap()` act on a mapper's output, bypassing its mappings. They take one
key with optional modifier prefixes:

```python
import map2

mapper = map2.Mapper()
writer = map2.Writer()
mapper.link_to(writer)

mapper.press("^c")    # hold ctrl+c
mapper.release("^c")  # let go again
mapper.tap("#d")      # meta+d, pressed and released
```

Keys pressed this way are tracked, so `reset()` and shutdown release them. `release()` only drops
the script's own hold: a key also held by an active mapping stays down. Modifiers added by `press()`
(the `^` in `"^c"`) are dropped together with the key, on every mapper type.

To send whole sequences, use `send()` and `send_after()`:

- `mapper.send(seq)` feeds the sequence into the mapper's **input**, through its mappings, as if it
  came from upstream.
- `mapper.send_after(seq)` emits it on the mapper's **output**, bypassing the mappings. A
  `{x down}` stays held until `{x up}` or `reset()`.
- `reader.send(seq)` and `writer.send(seq)` emit from a Reader or straight to the virtual device.

## Resetting

| Call | Releases held output keys | Ignores keys held on the input until pressed again | Clears buffers, pending chords and taps | Removes mappings |
| --- | --- | --- | --- | --- |
| `node.release_all()` | yes | yes | no | no |
| `node.reset()` | yes | yes | yes | no |
| `node.clear_mappings()` | no | no | no | yes |
| `map2.reset_all()` | `reset()` on every node, mappers first, writers last | | | |

```python
import map2

mapper = map2.Mapper()

def panic(key, state):
    if state == "down":
        map2.reset_all()  # nothing held anywhere any more

mapper.map("^!+esc", panic)
```

"Ignored until pressed again" means a key you are still holding during `reset()` doesn't come back
by itself, and its later release doesn't send anything. That keeps keys from getting stuck when
you switch modes while typing.

`reset()` and `release_all()` wait until the node is done (at most `timeout`, 1000 ms) and
raise [`map2.Timeout`](/map2/reference/errors/#timeout) if it isn't; `wait=False` returns at once.
They return `None`. `sync()` also raises `map2.Timeout`. In a callback `reset()` and `release_all()`
never wait: the work is queued in order (see
[Callbacks](/map2/guides/callbacks/#in-a-callback-map2-calls-never-wait)), and `sync()` raises
`RuntimeError` because it has nothing to do but wait. `map2.reset_all(timeout=1000)` works like
`reset()`.

```python
import map2

mapper = map2.Mapper(name="nav")
try:
    mapper.reset(timeout=500)
except map2.Timeout as e:
    print(e)   # Mapper 'nav' didn't finish reset() within 500 ms
```

`clear_mappings()` deletes the mappings and handlers; keys held at that moment still release
correctly.

## Writers

A [Writer](/map2/reference/writer/) tracks what its virtual device holds:

```python
import map2

writer = map2.Writer()
writer.send("{shift down}")
writer.flush()               # wait until it is written
print(writer.pressed_keys)   # frozenset({'left_shift'})
writer.release_all()         # release everything it holds
```

`send()` only queues the events. `flush(timeout=1000)` blocks until everything queued so far is
written, and `release_all(timeout=1000)` releases every held key after the events already queued.
Both raise `map2.Timeout` if they take longer than `timeout`. In a callback `release_all()` queues
the releases and returns at once, and `flush()` raises `RuntimeError`.

## Threads

All of this is safe from any thread and from callbacks: properties and `state()` are lock-free
reads, and the control methods queue their work to the node in order.

## See also

- [Routing](/map2/guides/routing/)
- [NodeState reference](/map2/reference/node-state/)
- [Sending and control methods](/map2/reference/mapper/#sending-and-control-methods) in the Mapper reference
