---
title: TextMapper
description: Hotstrings, typed text that is replaced by a key sequence or runs a callback.
sidebar:
  order: 9
---

A `TextMapper` maps hotstrings: when the typed text ends with a mapped string, the text is erased with
backspaces and replaced by the mapping (a key sequence), or a callback `callback(text, "down")` runs. All
input passes through unchanged. Typing with ctrl, left alt or meta held, Delete, Enter, Escape, Tab, navigation
keys and mouse buttons reset the buffer; [virtual keys and modifiers](/map2/guides/virtual-keys/) don't.
See [Text mapping (hotstrings)](/map2/guides/text-mapping/).

```python
import map2

text = map2.TextMapper()

# typing "btw" replaces it with "by the way"
text.map("btw", "by the way")

# capitals and punctuation are fine
text.map("LaSeRs?", "lAsErS!")

# callbacks get the matched text
def greet(matched, state):
    print("typed", matched)

text.map("greet", greet)

reader = map2.Reader(filter={"kind": "keyboard"})
map2.link([reader, text, map2.Writer(clone_from=reader)])
map2.wait()
```

```py
map2.TextMapper(
    *,
    name: str | None = None,
    model: str | None = None,
    layout: str | None = None,
    variant: str | None = None,
    options: str | None = None,
    callback_delay: int = 10,
) -> TextMapper
```

**Raises**

- `ValueError`: invalid keyboard layout or a negative `callback_delay`.

## Options

### `name`

- Type: `str | None`
- Default: `None` (an automatic name)

Node name used in error messages and `ctx["node"]`.

### `model`, `layout`, `variant`, `options`

- Type: `str | None`
- Default: `None`

XKB keyboard layout, used to know which characters keys type. Defaults as for
[Mapper](/map2/reference/mapper/#model-layout-variant-options).

### `callback_delay`

- Type: `int`
- Default: `10`

How long a callback waits after its hotstring was erased, in milliseconds per erased character. This
gives applications time to process the backspaces before the callback types anything. The node keeps
handling input meanwhile. `0` runs the callback right away. Hotstrings mapped to a key sequence
aren't delayed.

```python
import map2

# a remote desktop that lags behind: give it more time
text = map2.TextMapper(callback_delay=30)
```

## Properties

`modifiers`, `pressed_keys`, `output_keys`, `name`, `next`, `prev` and `closed`, as for
[Mapper](/map2/reference/mapper/#properties). Its [`state()`](/map2/reference/node-state/) also reports
the typed-text `buffer`.

## Methods

### `map`

```py
map(text: str, to: str | KeyCallback, /) -> None
```

Maps typed text to a key sequence or a callback. Both parameters are positional-only.

**Parameters**

- `text` (`str`): the text to react to, taken literally. It can have any length, and each character must be
  typeable on the node's layout.
- `to` (`str | KeyCallback`): a key sequence or a [callback](/map2/guides/callbacks/), called as
  `callback(text, "down")`.

**Raises**

- `ValueError`: `text` is empty.
- `ParseError`: `text` contains a character the layout can't type, or `to` is an invalid key
  sequence.
- `TypeError`: `to` is neither a string nor a callable, or is an async generator function
  (`async def` with `yield`).

The replacement must be typeable on the layout too. For characters outside it, call a
[VirtualWriter](/map2/reference/virtual-writer/) from a callback:

```py
writer = map2.VirtualWriter()   # needs a wlroots-based Wayland compositor
text.map("usagi", lambda: writer.send("兎"))
```

### `snapshot`

```py
snapshot(existing: None = None) -> TextMapperSnapshot  # take
snapshot(existing: TextMapperSnapshot) -> None  # restore
```

Takes a snapshot of the mappings, or restores one (see
[`Mapper.snapshot`](/map2/reference/mapper/#snapshot)).

**Parameters**

- `existing` (`TextMapperSnapshot | None`, default `None`): the snapshot to restore, or `None` to take one.

**Returns**

An opaque snapshot when taking one, `None` when restoring.

```python
import map2

node = map2.TextMapper()
node.map("btw", "by the way")
saved = node.snapshot()

node.clear_mappings()
node.snapshot(saved)  # the mapping is back
```

### Shared methods

`send()`, `send_after()`, `state()`, `is_held()`, `reset()`, `release_all()`, `press()`, `release()`,
`tap()`, `sync()`, `clear_mappings()` and the routing methods (`link_to()`, `link_from()`,
`insert_before()`, ...) work as for [Mapper](/map2/reference/mapper/#sending-and-control-methods).
`reset()` also clears the text buffer.
