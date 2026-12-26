---
title: NodeState
description: The immutable state snapshot returned by state() of every mapper, and its ActiveKey entries.
sidebar:
  order: 10
---

A `NodeState` is an immutable, internally consistent snapshot of a mapper, taken after it finished
processing a message. It is returned by [`state()`](/map2/reference/mapper/#state) of every mapper type
and is not constructible from Python. It is not synchronised with events still in flight; call
[`node.sync()`](/map2/reference/mapper/#synctimeout1000) first when that matters. See
[State and control](/map2/guides/state-and-control/).

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")

reader.send("{a down}")
mapper.sync()

state = mapper.state()
print(state.pressed_keys)  # frozenset({'a'})
print(state.output_keys)   # frozenset({'b'})
print(state.active[0]["kind"], state.active[0]["outputs"])  # hold frozenset({'b'})

reader.send("{a up}")
```

```py
class NodeState: ...  # not constructible from Python
```

## Properties

Key names are canonical, e.g. `"left_ctrl"`.

### `seq`

- Type: `int`

Number of messages the node has processed.

### `pressed_keys`

- Type: `frozenset[str]`

Keys held on the input side, merged over all sources (including ones ignored after `reset()`).

### `pressed_keys_by_source`

- Type: `dict[str, frozenset[str]]`

Keys held on the input side per source (`"upstream"`, `"script"`, `"source <n>"`).

### `modifiers`

- Type: `frozenset[str]`

Modifiers used for matching: held, not consumed by a mapping, not ignored after `reset()`.

### `output_keys`

- Type: `frozenset[str]`

Keys this node currently holds down on its output.

### `active`

- Type: `tuple[ActiveKey, ...]`

The held input keys and what they are doing, one [`ActiveKey`](#activekey) dict per key.

### `buffer`

- Type: `str | None`

[TextMapper](/map2/reference/text-mapper/): recently typed text used for matching. `None` for other
nodes.

### `pending`

- Type: `tuple[str, ...] | None`

[ChordMapper](/map2/reference/chord-mapper/): keys buffered while waiting for the chord timeout (not yet
emitted). `None` for other nodes.

### `consumed`

- Type: `frozenset[str] | None`

ChordMapper: keys that fired a chord; their release is swallowed. `None` for other nodes.

### `trigger_down`

- Type: `bool | None`

[ModifierMapper](/map2/reference/modifier-mapper/): the node's trigger key is held. `None` for other
nodes.

### `tap_pending`

- Type: `bool | None`

ModifierMapper: releasing the trigger now would fire the click action. `None` for other nodes.

### `holding`

- Type: `bool | None`

ModifierMapper with [`hold=`](/map2/reference/modifier-mapper/#hold): the trigger currently acts as its
`hold` key, which is pressed downstream. `None` for other nodes.

Each mapper type fills in its own fields:

```python
import map2

chords = map2.ChordMapper()
caps = map2.ModifierMapper("capslock", hold="left_ctrl")
text = map2.TextMapper()

print(chords.state().pending)      # keys waiting for the rest of a chord
print(caps.state().trigger_down)   # True while capslock is held
print(text.state().buffer)         # what was typed last
```

## `ActiveKey`

```py
class ActiveKey(TypedDict):
    key: str
    source: str
    trigger: str | None
    kind: Literal["passthrough", "hold", "consumed", "callback", "swallowed"]
    outputs: frozenset[str]
    held_for: float
```

One entry of [`NodeState.active`](#active), a plain dict at runtime (the type is stub-only, import it
under `if TYPE_CHECKING:`).

| Key | Description |
| --- | --- |
| `key` | The held input key. |
| `source` | Where it came from (`"upstream"`, `"script"`, `"source <n>"`). |
| `trigger` | The mapping source in key syntax (e.g. `"a"`, `"^a"`), or `None`. |
| `kind` | What the key does: `"passthrough"`, `"hold"`, `"consumed"`, `"callback"` or `"swallowed"`. |
| `outputs` | Keys it holds downstream. |
| `held_for` | Milliseconds it has been held. |
