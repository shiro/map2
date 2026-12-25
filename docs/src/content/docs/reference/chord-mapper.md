---
title: ChordMapper
description: Maps chords, keys pressed together, to key sequences or callbacks.
sidebar:
  order: 7
---

A `ChordMapper` maps chords (keys pressed together within 50 ms) to key sequences or callbacks. Keys that
don't form a chord pass through. Chord callbacks are called once when the chord fires, as
`callback(chord, state)`, e.g. `("j+k", "down")`. See [Chords](/map2/guides/chords/).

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
) -> ChordMapper
```

Raises:

- `ValueError`: invalid keyboard layout.

## Options

### `name`

- Type: `str | None`
- Default: `None` (an automatic name)

Node name used in error messages and `ctx["node"]`.

### `model`, `layout`, `variant`, `options`

- Type: `str | None`
- Default: `None`

XKB keyboard layout, as for [Mapper](/map2/reference/mapper/#model-layout-variant-options).

## Properties

`modifiers`, `pressed_keys`, `output_keys`, `name`, `next` and `prev`, as for
[Mapper](/map2/reference/mapper/#properties). Its [`state()`](/map2/reference/node-state/) also reports
`pending` and `consumed`.

## Methods

### `map(keys, to, /)`

Maps a chord (2 or more plain keys, e.g. `["j", "k"]`; [virtual keys](/map2/guides/virtual-keys/) such as
`"%launch"` work too) to a key sequence string or a callable. The
callable is called as `callback(chord, state)`; return values as for
[`Mapper.map`](/map2/reference/mapper/#mapsrc-dst). Both parameters are positional-only.

As everywhere, a multi-character string is typed: `"esc"` types e-s-c, `"{esc}"` taps escape.

Raises:

- `ParseError`: invalid key name or key sequence.
- `ValueError`: fewer than 2 different keys, or a modifier key (also a virtual modifier) in the chord.
- `TypeError`: `to` is neither a string nor a callable, or is an async generator function (`async def` with `yield`).

### `snapshot(existing=None)`

Without an argument, returns an opaque snapshot of the mappings; with a snapshot, restores it (see
[`Mapper.snapshot`](/map2/reference/mapper/#snapshotexistingnone)).

### Shared methods

`send()`, `send_after()`, `state()`, `is_held()`, `reset()`, `release_all()`, `press()`, `release()`,
`tap()`, `sync()`, `clear_mappings()` and the routing methods (`link_to()`, `link_from()`,
`insert_before()`, ...) work as for [Mapper](/map2/reference/mapper/#sending-and-control-methods).
`reset()` also drops the pending chord keys; `release_all()` keeps them, so a key waiting for its chord is
still typed (or completes the chord) when the timeout ends.
