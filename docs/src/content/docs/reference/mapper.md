---
title: Mapper
description: Remaps keys, buttons and axes; also documents the methods all mappers share.
sidebar:
  order: 6
---

A `Mapper` is a mapping layer: it receives events from the nodes linked to it, changes them according to
its mappings and passes the result on. Keys without a mapping pass through unchanged (unless a
[fallback handler](#map_fallbackhandler) decides otherwise). Mappings are looked up when a key goes
down; its repeat and release always follow what the press did. See
[Mapping keys](/map2/guides/mapping-keys/) and [Callbacks](/map2/guides/callbacks/).

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

# key to key: b is held exactly as long as a is held
mapper.map("a", "b")

# modifiers in the source: ^ ctrl, ! alt, + shift, # meta (either side)
mapper.map("^!u", "{meta down}{shift down}w{shift up}{meta up}")

# a single key with modifier flags as the target: map_key
mapper.map_key("^j", "^tab")

# key to key sequence: typed when h is pressed
mapper.map("h", "hello world")

# key to function: called on every state ("down", "repeat", "up")
def on_c(key, state):
    if state == "down":
        return "{ctrl down}c{ctrl up}"   # emit a key sequence

mapper.map("c", on_c)

map2.wait()
```

```py
map2.Mapper(
    *,
    name: str | None = None,
    model: str | None = None,
    layout: str | None = None,
    variant: str | None = None,
    options: str | None = None,
    modifier_scope: Literal["shared", "physical", "node"] = "shared",
) -> Mapper
```

Raises:

- `ValueError`: invalid `modifier_scope` or keyboard layout.

## Options

### `name`

- Type: `str | None`
- Default: `None` (an automatic name, `"mapper 1"`, ...)

Node name used in error messages and `ctx["node"]`.

### `model`, `layout`, `variant`, `options`

- Type: `str | None`
- Default: `None`

XKB keyboard layout used to interpret characters in mappings. Unset options default to
[`map2.default(...)`](/map2/reference/map2/#defaultoptions), then the
`XKB_DEFAULT_*` environment variables, then `us`.

### `modifier_scope`

- Type: `"shared" | "physical" | "node"`
- Default: `"shared"`

Which held modifiers a key is matched against:

- `"shared"`: modifiers from any device. Shift on one keyboard plus `a` on another is shift+a, like on the
  desktop.
- `"physical"`: modifiers from the same physical device, e.g. all event nodes of one receiver.
- `"node"`: modifiers from the same device node only.

```python
import map2

mapper = map2.Mapper(name="per-keyboard", modifier_scope="physical")
```

## Properties

These properties exist on every mapper type ([ModifierMapper](/map2/reference/modifier-mapper/),
[ChordMapper](/map2/reference/chord-mapper/), [TextMapper](/map2/reference/text-mapper/)). Key names are
canonical, e.g. `"left_ctrl"`; virtual keys and modifiers are `"%launch"` and `"&nav"`. See [State and control](/map2/guides/state-and-control/).

### `modifiers`

- Type: `frozenset[str]`

Modifiers used for matching (held, not consumed by a mapping), e.g. `frozenset({'left_ctrl', '&nav'})`.

### `pressed_keys`

- Type: `frozenset[str]`

Keys held on this node's input.

### `output_keys`

- Type: `frozenset[str]`

Keys this node currently holds down on its output.

### `name`

- Type: `str`

The node name (`name=`, or an automatic one).

### `next`

- Type: `list[DestinationNode]`

The nodes this node is linked to (a new list; change links with [`link_to`](#link_totarget)/
[`unlink_to`](#unlink_totarget)).

### `prev`

- Type: `list[SourceNode]`

The nodes linked to this node (a new list; change links with [`link_from`](#link_fromtarget)/
[`unlink_from`](#unlink_fromtarget)).

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

print(mapper.prev, mapper.next)  # [<Reader ...>] [<Writer ...>]
```

### `closed`

- Type: `bool`

Whether map2 shut down. The [sending and control methods](#sending-and-control-methods) raise `NodeClosed`
once it is `True`.

## Mapping methods

### `map(src, dst)`

Maps `src` to a key sequence string or a callable.

- `src`: a key with optional modifiers and state, e.g. `"a"`, `"^a"`, `"{left_ctrl}a"`, `"a down"`,
  `"{&nav}h"`, `"%launch"`. A leading `*` (`"*^h"`) also matches while extra modifiers are held. See
  [Keys and key sequences](/map2/guides/keys-and-sequences/), [`*` mappings](/map2/guides/mapping-keys/#extra-modifiers-with-)
  and [virtual keys and modifiers](/map2/guides/virtual-keys/).
- `dst`: a key sequence (`str`) or a [callback](/map2/guides/callbacks/).

A key without state mapped to a single key holds that key while the source is held; mapped to a longer
sequence, the sequence is typed on press. In a `dst` string, plain characters are typed literally:
`"esc"` types e-s-c and `"^c"` types `^` and `c`. Write keys in braces (`"{esc}"`, `"{left}"`), hold
modifiers with `"{ctrl down}c{ctrl up}"`, or use [`map_key("z", "^c")`](#map_keysrc-dst) for a single key
with modifier prefixes. Modifiers in `src` must match exactly: `map("a", ...)` doesn't fire while shift is
held (unless `src` starts with `*`).

Callables are called on every state as `callback(key, state)`; the return value is `None`/`False` (drop),
a key sequence string (emit) or `True` (forward the event).

Raises:

- `ParseError`: invalid `src` or `dst` key sequence.
- `TypeError`: `dst` is neither a string nor a callable, or is an async generator function (`async def` with `yield`).

```python
import map2

mapper = map2.Mapper()
mapper.map("capslock", "{esc}")         # held like a key
mapper.map("{left_ctrl}j", "{down}")     # left ctrl only
mapper.map("f1 down", "{f13 down}")      # one state only

def toggle(key, state):
    if state == "down":
        print("pressed", key)
    return None                          # swallow every state

mapper.map("scrolllock", toggle)
```

### `map_key(src, dst)`

Maps a key to a single key action: `map_key("a", "b")`, `map_key("a down", "{b down}")`. Unlike `map()`,
modifier prefixes in `dst` are applied: `map_key("z", "^c")` sends ctrl+c.

Raises:

- `ParseError`: invalid `src` or `dst`.

### `map_fallback(handler)`

Calls `handler(key, state)` for every key event that has no mapping. Return values as for
[`map()`](#mapsrc-dst) (`True` forwards the event, `None` drops it).

Raises:

- `TypeError`: `handler` is not callable, or is an async generator function (`async def` with `yield`).

```python
import map2

mapper = map2.Mapper()

def fallback(key, state):
    if key == "z":
        return None   # swallow z
    return True       # forward everything else unchanged

mapper.map_fallback(fallback)
```

### `map_relative(handler)`

Calls `handler(axis, value)` for relative events (`"rel_x"`, `5`). Return `True` to forward the event, a
key sequence string to emit it, `None` to drop the event. See
[Mice and gamepads](/map2/guides/mouse-and-gamepads/).

Raises:

- `TypeError`: `handler` is not callable, or is an async generator function (`async def` with `yield`).

```python
import map2

mouse = map2.Reader(filter={"kind": "mouse"})
mapper = map2.Mapper()
map2.link([mouse, mapper, map2.Writer(clone_from=mouse)])

# turn the scroll wheel into volume keys
def on_rel(axis, value):
    if axis == "rel_wheel":
        return "{volumeup}" if value > 0 else "{volumedown}"
    return True

mapper.map_relative(on_rel)
```

### `map_absolute(handler)`

Calls `handler(axis, value)` for absolute events (gamepad sticks, tablets). Return `True` to forward the
event, a key sequence string to emit it, `None` to drop the event.

Raises:

- `TypeError`: `handler` is not callable, or is an async generator function (`async def` with `yield`).

```python
import map2

pad = map2.Reader(filter={"kind": "joystick"})
mapper = map2.Mapper()
map2.link([pad, mapper, map2.Writer(clone_from=pad)])

# d-pad left and right become the shoulder buttons
def on_abs(axis, value):
    if axis != "abs_hat0x":
        return True  # sticks and triggers unchanged
    return {-1: "{btn_tl}", 1: "{btn_tr}"}.get(value)

mapper.map_absolute(on_abs)
```

### `nop(src)`

Makes `src` do nothing.

Raises:

- `ParseError`: invalid `src`.

```python
import map2

mapper = map2.Mapper()
mapper.nop("insert")
```

### `snapshot(existing=None)`

```py
def snapshot(self, existing: None = None) -> MapperSnapshot   # take
def snapshot(self, existing: MapperSnapshot) -> None          # restore
```

Without an argument, returns an opaque snapshot of the mappings and handlers; with a snapshot, restores
it. Useful for switching mapping sets, e.g. per [window](/map2/guides/windows/).

```python
import map2

mapper = map2.Mapper()
mapper.map("a", "b")
base = mapper.snapshot()

mapper.map("a", "c")    # temporary change
mapper.snapshot(base)   # a maps to b again
```

### `clear_mappings()`

Removes all mappings and handlers. Keys held right now still release correctly.

```python
import map2

mapper = map2.Mapper()
mapper.map("a", "b")
mapper.clear_mappings()  # a is a again
```

## Sending and control methods

These methods exist on every mapper type and are safe to call from any thread and from callbacks. See
[State and control](/map2/guides/state-and-control/).

After [`map2.shutdown()`](/map2/reference/map2/#shutdowntimeoutnone) (or the end of the script's
cleanup) the mapper is closed: `closed` is `True` and all methods below raise `NodeClosed`. Configuring
the mapper and reading its state still work.

### `send(val)`

Feeds a key sequence into this node's input, as if it came from upstream (it goes through the mappings).
Keys pressed this way are tracked separately and released by `reset()`.

Raises:

- `ParseError`: invalid key sequence.
- `NodeClosed`: map2 shut down (see [`closed`](#closed)).

### `send_after(val)`

Emits a key sequence on this node's output, bypassing the mappings. `{x down}` stays held until
`{x up}` or `reset()`.

Raises:

- `ParseError`: invalid key sequence.
- `NodeClosed`: map2 shut down (see [`closed`](#closed)).

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")

mapper.send("a")         # goes through the mappings: types b
mapper.send_after("a")   # bypasses them: types a
```

### `state()`

Returns one consistent [NodeState](/map2/reference/node-state/) snapshot of the node's state. Lock-free;
safe from any thread and from callbacks.

```python
import map2

mapper = map2.Mapper()
state = mapper.state()
print(state.pressed_keys, state.modifiers, state.output_keys)
```

### `is_held(key, *, side="input")`

`True` if `key` is held. Kind names (`"ctrl"`) match either side, sided names (`"left_ctrl"`) that side.
Virtual modifiers and keys are written `"&nav"` / `"%launch"`; a name that was never used is not held.
On the input side, modifiers are checked against [`modifiers`](#modifiers) (what matching sees).

- `side`: `"input"` (keys arriving at the node) or `"output"` (keys the node holds downstream).

Raises:

- `ParseError`: unknown key name.
- `ValueError`: `side` is not `"input"` or `"output"`, an invalid virtual name, or a name of the other
  kind (`"%nav"` after `&nav` was used).

```python
import map2

mapper = map2.Mapper()

# j moves down while space is held, types j otherwise
def on_j(key, state):
    if mapper.is_held("space"):
        return "{down}" if state != "up" else None
    return True

mapper.map("j", on_j)
```

### `reset(*, wait=True, timeout=1000)`

Releases every key this node holds downstream and clears transient state. Keys currently held on the
input are ignored until they are pressed again, and the text buffer, pending chord and pending tap are
cleared. Mappings are kept (see [`clear_mappings()`](#clear_mappings)). Doesn't wait when called from
this node's own callback. [`map2.reset_all()`](/map2/reference/map2/#reset_alltimeout1000) resets every
node.

Returns `None`. In a callback the reset is queued in order and the call returns at once.

Raises:

- `NodeClosed`: map2 shut down (see [`closed`](#closed)).
- `Timeout`: `wait` is true and the node didn't finish within `timeout` milliseconds.

### `release_all(*, wait=True, timeout=1000)`

Releases every key this node holds downstream and ignores keys currently held on the input until they
are pressed again. Mappings and buffers are kept.

Returns `None`. In a callback it is queued in order and returns at once.

Raises:

- `NodeClosed`: map2 shut down (see [`closed`](#closed)).
- `Timeout`: `wait` is true and the node didn't finish within `timeout` milliseconds.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

mapper.press("left_shift")
mapper.release_all()   # shift is up again, mappings stay
mapper.reset()         # the same, and also clears buffers and pending taps
```

### `press(key)`

Holds `key` on the output side (single-key syntax, modifier prefixes allowed: `"^c"`). Tracked, so `reset()`
releases it.

Raises:

- `ParseError`: `key` is not a single key (with optional modifier prefixes).
- `NodeClosed`: map2 shut down (see [`closed`](#closed)).

### `release(key)`

Drops a hold taken with `press()`. Keys also held by an active mapping stay down.

Raises:

- `ParseError`: `key` is not a single key.
- `NodeClosed`: map2 shut down (see [`closed`](#closed)).

### `tap(key)`

Taps `key` (with modifier prefixes) on the output side.

Raises:

- `ParseError`: `key` is not a single key (with optional modifier prefixes).
- `NodeClosed`: map2 shut down (see [`closed`](#closed)).

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

mapper.press("left_shift")   # hold shift
mapper.tap("a")              # A
mapper.release("left_shift")
mapper.tap("^c")             # ctrl+c
```

### `sync(timeout=1000)`

Blocks until every event queued to this node before the call has been processed. Returns `None`.

Raises:

- `NodeClosed`: map2 shut down (see [`closed`](#closed)).
- `Timeout`: the node didn't finish within `timeout` milliseconds.
- `RuntimeError`: called in a callback or on a map2 thread, where it can't wait.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

reader.send("{a down}")
mapper.sync()                 # wait until the mapper has seen it
print(mapper.pressed_keys)    # frozenset({'a'})
reader.send("{a up}")
```

## Routing methods

Shared by every mapper type. See [Routing](/map2/guides/routing/).

### `link_to(target)`

Links this node's output to `target`. Loops (also linking a node to itself) are allowed; see
[Cycles](/map2/guides/routing/#cycles).

Raises:

- `TypeError`: `target` is not a destination node.

### `unlink_to(target)`

Removes the link to `target`; returns whether it existed.

Raises:

- `TypeError`: `target` is not a destination node.

### `unlink_to_all()`

Removes all outgoing links.

```python
import map2

mapper, keyboard, gamepad = map2.Mapper(), map2.Writer(), map2.Writer(capabilities={"buttons": True})

mapper.link_to(keyboard)
print(mapper.unlink_to(keyboard))  # True, the link existed
mapper.link_to(gamepad)            # the output goes to the gamepad now
mapper.unlink_to_all()
```

### `link_from(target)`

Links `target`'s output to this node.

Raises:

- `TypeError`: `target` is not a source node.

### `unlink_from(target)`

Removes the link from `target`; returns whether it existed.

Raises:

- `TypeError`: `target` is not a source node.

### `unlink_from_all()`

Removes all incoming links.

```python
import map2

keyboard, mouse, mapper = map2.Reader(), map2.Reader(), map2.Mapper()

mapper.link_from(keyboard)
mapper.link_from(mouse)
mapper.unlink_from(mouse)   # only the keyboard is left
mapper.unlink_from_all()
```

### `unlink_all()`

Removes all incoming and outgoing links.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

mapper.unlink_all()
reader.link_to(writer)  # events bypass the mapper now
```

### `insert_before(target)`

Inserts the mapper `target` between this node and the nodes linked to it (`prev -> target -> self`).

Raises:

- `TypeError`: `target` is not a mapper.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

# reader -> chords -> mapper -> writer
chords = map2.ChordMapper()
mapper.insert_before(chords)
```

### `insert_after(target)`

Inserts the mapper `target` between this node and the nodes it is linked to (`self -> target -> next`).

Raises:

- `TypeError`: `target` is not a mapper.

```python
import map2

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

# reader -> mapper -> text -> writer
text = map2.TextMapper()
mapper.insert_after(text)
```
