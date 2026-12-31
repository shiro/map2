---
title: ChordMapper
description: Maps chords, keys pressed together, to key sequences or callbacks.
sidebar:
  order: 8
---

A `ChordMapper` maps chords (keys pressed together within 50 ms by default) to key sequences or
callbacks. Keys that don't form a chord pass through. Chord callbacks are called once when the chord
fires, as `callback(chord, state)`, e.g. `("j+k", "down")`. See [Chords](/map2/guides/chords/).

```python
import map2

chords = map2.ChordMapper()

# j and k together: escape
chords.map(["j", "k"], "{esc}")

# a longer sequence is typed
chords.map(["z", "x"], "hello")

# callbacks run once per chord
def greet(chord, state):
    print("chord", chord)  # "w+q"

chords.map(["w", "q"], greet)

reader = map2.Reader(filter={"kind": "keyboard"})
map2.link([reader, chords, map2.Writer(clone_from=reader)])
map2.wait()
```

```py
map2.ChordMapper(
    *,
    name: str | None = None,
    model: str | None = None,
    layout: str | None = None,
    variant: str | None = None,
    options: str | None = None,
    timeout: int = 50,
) -> ChordMapper
```

**Raises**

- `ValueError`: invalid keyboard layout or `timeout`.

## Options

### `name`

- Type: `str | None`
- Default: `None` (an automatic name)

Node name used in error messages and `ctx["node"]`.

### `model`, `layout`, `variant`, `options`

- Type: `str | None`
- Default: `None`

XKB keyboard layout, as for [Mapper](/map2/reference/mapper/#model-layout-variant-options).

### `timeout`

- Type: `int`, 1 to 1000
- Default: `50`

How close together (in milliseconds) the keys of a chord must be pressed. A key that could start a
chord is held back this long before it is typed, so keep it short; see
[Timing](/map2/guides/chords/#timing).

```python
import map2

chords = map2.ChordMapper(timeout=30)  # for fast typists who roll keys
chords.map(["j", "k"], "{esc}")
```

## Properties

`modifiers`, `pressed_keys`, `output_keys`, `name`, `next`, `prev` and `closed`, as for
[Mapper](/map2/reference/mapper/#properties). Its [`state()`](/map2/reference/node-state/) also reports
`pending` and `consumed`.

## Methods

### `map`

```py
map(keys: Sequence[str], to: str | KeyCallback, /) -> None
```

Maps a chord to a key sequence or a callback. Both parameters are positional-only.

As everywhere, a multi-character string is typed: `"esc"` types e-s-c, `"{esc}"` taps escape.

**Parameters**

- `keys` (`Sequence[str]`): 2 or more plain keys, e.g. `["j", "k"]`. [Virtual
  keys](/map2/guides/virtual-keys/) such as `"%launch"` work too.
- `to` (`str | KeyCallback`): a key sequence or a [callback](/map2/guides/callbacks/), called as
  `callback(chord, state)`. Return values as for [`Mapper.map`](/map2/reference/mapper/#map).

**Raises**

- `ParseError`: invalid key name or key sequence.
- `ValueError`: fewer than 2 different keys, or a modifier key (also a virtual modifier) in the
  chord.
- `TypeError`: `to` is neither a string nor a callable, or is an async generator function
  (`async def` with `yield`).

### `snapshot`

```py
snapshot(existing: None = None) -> ChordMapperSnapshot  # take
snapshot(existing: ChordMapperSnapshot) -> None  # restore
```

Takes a snapshot of the mappings, or restores one (see
[`Mapper.snapshot`](/map2/reference/mapper/#snapshot)).

**Parameters**

- `existing` (`ChordMapperSnapshot | None`, default `None`): the snapshot to restore, or `None` to take one.

**Returns**

An opaque snapshot when taking one, `None` when restoring.

```python
import map2

node = map2.ChordMapper()
node.map(["j", "k"], "{esc}")
saved = node.snapshot()

node.clear_mappings()
node.snapshot(saved)  # the mapping is back
```

### Shared methods

`send()`, `send_after()`, `state()`, `is_held()`, `reset()`, `release_all()`, `press()`, `release()`,
`tap()`, `sync()`, `clear_mappings()` and the routing methods (`link_to()`, `link_from()`,
`insert_before()`, ...) work as for [Mapper](/map2/reference/mapper/#sending-and-control-methods).
`reset()` also drops the pending chord keys; `release_all()` keeps them, so a key waiting for its chord is
still typed (or completes the chord) when the timeout ends.
