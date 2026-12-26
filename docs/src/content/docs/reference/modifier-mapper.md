---
title: ModifierMapper
description: Turns a key into a custom modifier with its own mappings and a tap action.
sidebar:
  order: 7
---

A `ModifierMapper` turns a key into a modifier of its own. While the trigger key is held, other keys use
this node's mappings; keys pressed while it is up pass through. Tapping the trigger alone runs the click
action (by default it types the trigger key itself). Regular and virtual modifiers always pass through and
don't cancel the tap. With several keyboards the trigger counts as held while any of them holds it; the
tap runs when the last one releases it, and unplugging a keyboard that holds it is never a tap. With
[`hold`](#hold) the trigger is a dual-role key: held together with another key, it acts as the `hold` key
(for example ctrl). See [Custom modifiers](/map2/guides/modifier-mapper/).

```python
import map2

# capslock as an extra modifier: capslock + h/j/k/l = arrow keys
nav = map2.ModifierMapper("capslock")
nav.map("h", "{left}")
nav.map("j", "{down}")
nav.map("k", "{up}")
nav.map("l", "{right}")

# tapping capslock alone sends escape
nav.map_click("{esc}")

reader = map2.Reader(filter={"kind": "keyboard"})
map2.link([reader, nav, map2.Writer(clone_from=reader)])
map2.wait()
```

```py
map2.ModifierMapper(
    key: str,
    *,
    hold: str | None = None,
    hold_after: int | None = None,
    tap_duration: int = 50,
    name: str | None = None,
    model: str | None = None,
    layout: str | None = None,
    variant: str | None = None,
    options: str | None = None,
    modifier_scope: Literal["shared", "physical", "node"] = "shared",
) -> ModifierMapper
```

Raises:

- `ParseError`: invalid trigger `key` or `hold` key.
- `ValueError`: invalid `modifier_scope`, `hold_after`, `tap_duration` or keyboard layout.

## Options

### `key`

- Type: `str`

The trigger key (positional): a plain key such as `"tab"`, `"capslock"` or a
[virtual key](/map2/guides/virtual-keys/) (`"%layer"`), without modifier flags or state.

### `hold`

- Type: `str | None`
- Default: `None`

Makes the trigger a dual-role key. `hold` is a single key (`"left_ctrl"`, `"ctrl"`, `"left_meta"`,
`"{f13}"`, a [virtual modifier](/map2/guides/virtual-keys/) such as `"&nav"`, ...). When a key that has no mapping in this node (and no [fallback](#map_fallbackhandler) is
set) is pressed while the trigger is held, `hold` is pressed downstream and the key is forwarded; `hold`
stays down for further keys and key repeat until the trigger is released. A tap without another key
still runs the click action. Explicit mappings win and run with `hold` lifted; a mapping that is still held when `hold` engages is
released first. Regular modifiers don't
engage `hold`. `reset()`, `release_all()` and unplugging release it. See
[dual-role keys](/map2/guides/modifier-mapper/#dual-role-keys-tap-for-one-key-hold-for-another).

```python
import map2

# capslock: escape when tapped, ctrl when held with another key
caps = map2.ModifierMapper("capslock", hold="left_ctrl")
caps.map_click("{esc}")
```

### `hold_after`

- Type: `int | None`
- Default: `None` (only another key engages `hold`)

If the trigger is held this many milliseconds without another key, it becomes `hold` as well (and its
release no longer runs the click action), e.g. for ctrl+scroll. Requires `hold`; must be positive.

### `tap_duration`

- Type: `int`
- Default: `50`

How long the default click action holds the trigger key down, in milliseconds. A tap is released
early when the next key event arrives. Raise it for applications that miss short taps. Only the
default click uses it; a [`map_click()`](#map_clickdst) sequence is typed as written. Must be positive.

```python
import map2

space = map2.ModifierMapper("space", tap_duration=80)
```

### `name`

- Type: `str | None`
- Default: `None` (an automatic name)

Node name used in error messages and `ctx["node"]`.

### `model`, `layout`, `variant`, `options`

- Type: `str | None`
- Default: `None`

XKB keyboard layout, as for [Mapper](/map2/reference/mapper/#model-layout-variant-options).

### `modifier_scope`

- Type: `"shared" | "physical" | "node"`
- Default: `"shared"`

See [Mapper](/map2/reference/mapper/#modifier_scope).

## Properties

`modifiers`, `pressed_keys`, `output_keys`, `name`, `next`, `prev` and `closed`, as for
[Mapper](/map2/reference/mapper/#properties). Its [`state()`](/map2/reference/node-state/) also reports
`trigger_down`, `tap_pending` and `holding`.

## Methods

### `map(src, dst)`

Maps `src` to `dst` while the trigger key is held (same syntax and semantics as
[`Mapper.map`](/map2/reference/mapper/#mapsrc-dst)).

Raises:

- `ParseError`: invalid `src` or `dst` key sequence.
- `TypeError`: `dst` is neither a string nor a callable, or is an async generator function (`async def` with `yield`).

### `map_key(src, dst)`

Maps a key to a single key action while the trigger key is held (see
[`Mapper.map_key`](/map2/reference/mapper/#map_keysrc-dst)).

Raises:

- `ParseError`: invalid `src` or `dst`.

### `map_click(dst)`

What tapping the trigger alone does: a key sequence string or a callable. The callable is called as
`callback(key, state)` with state `"up"`. Default: tap the trigger key.

Raises:

- `ParseError`: invalid key sequence.
- `TypeError`: `dst` is neither a string nor a callable, or is an async generator function (`async def` with `yield`).

```python
import map2

space = map2.ModifierMapper("space")
space.map("j", "{down}")
space.map_click(lambda: print("space tapped") or "{space}")
```

### `map_fallback(handler)`

Calls `handler(key, state)` for keys pressed while the trigger is held that have no mapping.

Raises:

- `TypeError`: `handler` is not callable, or is an async generator function (`async def` with `yield`).

```python
import map2

tab = map2.ModifierMapper("tab")
tab.map("1", "{f1}")
tab.map_fallback(lambda key, state: None)  # other keys do nothing while tab is held
```

### `nop(src)`

Makes `src` do nothing while the trigger key is held.

Raises:

- `ParseError`: invalid `src`.

```python
import map2

caps = map2.ModifierMapper("capslock")
caps.map_key("t", "^+t")  # capslock+t is ctrl+shift+t
caps.nop("q")             # capslock+q does nothing
```

### `interrupt()`

Acts as if another key was pressed while the trigger is held. Only the click is cancelled: the trigger
keeps acting as a modifier until it is released, it just won't run the click action then. With
[`hold`](#hold), the trigger starts acting as its hold key right away (pressed now, released with the
trigger). Does nothing while the trigger is up, including while the default click is still holding the
trigger key.

Use it to let input that doesn't pass through this node count, e.g. a mouse click on another device.
It is queued in order with the node's input and never waits, so it is safe in callbacks.

Raises:

- `NodeClosed`: map2 shut down.

```python
import map2

caps = map2.ModifierMapper("capslock")
caps.map("h", "{left}")
caps.map_click("{esc}")

mouse = map2.Mapper()

def on_mouse(key, state):
    if state == "down":
        caps.interrupt()  # capslock + click: no escape on release
    return True  # forward the click

mouse.map_fallback(on_mouse)
```

### `snapshot(existing=None)`

Without an argument, returns an opaque snapshot of the mappings and handlers; with a snapshot, restores
it (see [`Mapper.snapshot`](/map2/reference/mapper/#snapshotexistingnone)).

```python
import map2

node = map2.ModifierMapper("capslock")
node.map("h", "{left}")
saved = node.snapshot()

node.clear_mappings()
node.snapshot(saved)  # the mapping is back
```

### Shared methods

`send()`, `send_after()`, `state()`, `is_held()`, `reset()`, `release_all()`, `press()`, `release()`,
`tap()`, `sync()`, `clear_mappings()` and the routing methods (`link_to()`, `link_from()`,
`insert_before()`, ...) work as for [Mapper](/map2/reference/mapper/#sending-and-control-methods).
