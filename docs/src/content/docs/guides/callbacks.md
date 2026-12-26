---
title: Callbacks
description: Run Python functions on key events, decide what they emit, and handle errors and slow work.
sidebar:
  order: 4
---

Anywhere a mapping takes a destination, it also takes a Python function. The function decides what
happens to the event: emit nothing, emit other keys, or let the original event through.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

def on_f1(key, state):
    print(key, state)       # f1 down, f1 repeat, ..., f1 up
    if state == "down":
        return "hello"      # type "hello" once

mapper.map("f1", on_f1)
map2.wait()
```

## Called on every state

A key callback runs for **every** event of its key: once with `"down"`, once per auto-repeat with
`"repeat"`, and once with `"up"`. Check `state` when you want to act once per press:

```python
import map2

mapper = map2.Mapper()
count = 0

def counter(key, state):
    global count
    if state == "down":
        count += 1
        print("pressed", count, "times")

mapper.map("f2", counter)
```

A callback that ignores `state` and returns a sequence types it on the press **and** on the
release.

The arguments are `(key, state)`. `key` is the character the key types with the modifiers held right
now (`"a"`, or `"A"` while shift is held), `"space"`, `"tab"` or `"enter"`, and the key name for
everything else (`"f1"`, `"left_ctrl"`, `"btn_left"`). `state` is `"down"`, `"repeat"` or `"up"`.

## Fewer parameters

map2 passes as many positional arguments as your function accepts, so all of these work:

```python
import map2

mapper = map2.Mapper()
mapper.map("f3", lambda: print("f3"))                # no arguments
mapper.map("f4", lambda key: print(key))             # just the key
mapper.map("f5", lambda key, state: print(key, state))
```

## The `ctx` parameter

A keyword-only parameter named `ctx` (or a `**kwargs` parameter) receives a dict with more details:

```python
import map2

mapper = map2.Mapper(name="main")

def show(key, state, *, ctx):
    print(ctx)  # {'node': 'main', 'key': 'f6', 'state': 'down'}

mapper.map("f6", show)
```

`ctx` always has `node` (the node's name), `key` and `state` (`""` for
[axis handlers](/map2/guides/mouse-and-gamepads/), whose `ctx` has the axis `value` instead), plus
node-specific entries, e.g.
`chord` for [ChordMapper](/map2/reference/chord-mapper/) callbacks. Name your nodes with `name=` when one
function serves several mappers.

## Return values

| Return | Effect |
| --- | --- |
| `None` or `False` | nothing is emitted, the event is dropped |
| a `str` | the [key sequence](/map2/guides/keys-and-sequences/) is emitted instead |
| `True` | the original event is forwarded unchanged |

```python
import map2

mapper = map2.Mapper()
caps_on = False

def toggle_caps(key, state):
    global caps_on
    if state == "down":
        caps_on = not caps_on

def letter_a(key, state):
    if caps_on and state == "down":
        return "A"     # emit shift+a
    if not caps_on:
        return True    # behave like a normal "a" key, repeats included
    # otherwise None: drop the repeat/release

mapper.map("capslock", toggle_caps)
mapper.map("a", letter_a)
```

Returning `True` on the press forwards it; its repeats are forwarded when you return `True` for
them too. The release of a forwarded press is always sent when the key goes up, whatever the
callback returns for `"up"`, so a forwarded key can't get stuck.

Any other return value (a number, a list), an unparsable string or an exception is
[reported as an error](#errors-in-callbacks) and the event is dropped.

## Axis, chord and text callbacks

- `mapper.map_relative(handler)` and `mapper.map_absolute(handler)` call `handler(axis, value)`
  for mouse movement, scroll wheels, sticks and touch input, e.g. `("rel_x", 5)`. Same arity rules,
  `ctx` and return values; return `True` to forward the movement. See
  [Mice and gamepads](/map2/guides/mouse-and-gamepads/).
- [ChordMapper](/map2/reference/chord-mapper/) and [TextMapper](/map2/reference/text-mapper/) callbacks run
  **once** per chord or hotstring, with state `"down"`: `callback("j+k", "down")`,
  `callback("btw", "down")`.

## Slow work and `async`

Callbacks run in the background, one at a time per node. While a callback runs, its node
processes no other events: a callback that sleeps for a second freezes your keyboard for a second.
Each call may run on a different one of map2's threads, so data in a `threading.local()` doesn't carry
over from one call to the next; keep state in ordinary variables (a global, a closure, an object).
Keep callbacks short and start anything slow in a thread:

```python
import subprocess
import threading
import map2

mapper = map2.Mapper()

def open_terminal(key, state):
    if state == "down":
        threading.Thread(target=subprocess.run, args=(["kitty"],), daemon=True).start()

mapper.map("#enter", open_terminal)
```

`subprocess.Popen(["kitty"])` also works: it returns without waiting for the program.

A callback that never returns (for example one that waits for something only its own node would
do) freezes its node for good. If a callback runs longer than 2000 ms, map2 reports it as an
[error](#errors-in-callbacks) once, naming the node and the callback, and lets it keep running. A
script whose callbacks are slow on purpose can move that threshold with
[`map2.default(slow_callback=...)`](/map2/reference/map2/#defaultoptions):

```python
import map2

map2.default(slow_callback=10_000)  # only report callbacks that take more than 10 seconds
```

### `async def` callbacks

An `async def` function can be mapped like any other callback: it is called with the same
arguments, and its return value works the same way (`None` drops the event, a string is typed,
`True` forwards the event). The coroutine runs on an asyncio event loop that map2 starts in a
daemon thread the first time it's needed, so you can `await` asyncio APIs:

```python
import asyncio
import map2

reader = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([reader, mapper, writer])

async def lookup(key, state):
    if state == "down":
        await asyncio.sleep(0.1)  # e.g. ask a local service what to type
        return "hello"

mapper.map("f5", lookup)
```

- **The node waits for the coroutine.** It handles its next event only after the coroutine
  finished, so the order of keys through it is kept, but a coroutine that takes 100 ms delays
  every key behind it by 100 ms, like a slow regular callback. Other nodes keep running. For
  long work, start a task with `asyncio.create_task(...)` and return right away (the task isn't
  awaited by the node; keep a reference to it).
- **At most 5000 ms.** A coroutine still running after 5000 ms is cancelled, its event is
  dropped and an [error is reported](#errors-in-callbacks); the node goes on with its next event.
  So a coroutine can't freeze a node for good, even one that waits for something only the same
  node could deliver (its next key). Change the limit with
  [`map2.default(async_timeout=...)`](/map2/reference/map2/#defaultoptions), e.g.
  `async_timeout=15_000` for a coroutine that asks a slow web service.
- All coroutines share one event loop: a blocking call (`time.sleep`, slow I/O without `await`)
  holds up every coroutine. Use `await asyncio.to_thread(...)` for those. While the loop is
  blocked, async callbacks of other keys are dropped with an error instead of waiting; nodes
  without async callbacks aren't affected.
- Exceptions raised by the coroutine are [reported](#errors-in-callbacks) and the event is
  dropped, as for regular callbacks.
- A coroutine is a callback too: map2 calls made from it
  [never wait](#in-a-callback-map2-calls-never-wait), including from `asyncio.to_thread(...)`
  (calls that only wait, such as `sync()` and `writer.flush()`, raise `RuntimeError` there).
- The report for slow callbacks (`slow_callback`) doesn't apply to coroutines: the
  `async_timeout` limit above covers them. The code before the coroutine is handed over (a regular function that returns a
  coroutine) is reported like any callback.
- `asyncio.to_thread(...)` and `run_in_executor(None, ...)` run on map2's own daemon threads:
  work still running there doesn't delay the end of your script or map2's cleanup.
- If the event loop is stopped or broken by your code (`loop.stop()`, an exception escaping a
  loop callback), the coroutines it was running are dropped with an error, and the next one
  starts a new loop.
- At shutdown, coroutines that are still running get a short grace period, then they are
  cancelled (`asyncio.CancelledError`; their events are dropped) and the loop is stopped.
- In tests, [`settle()`](/map2/reference/testing/) waits until running coroutines have finished.
  `asyncio.sleep` uses real time (the virtual clock doesn't apply to it), so keep the sleeps in
  tested coroutines short.

Async generator functions (`async def` with `yield`) are rejected with `TypeError`. Other
callbacks (`on_connect`, `on_disconnect`, window and `on_shutdown` callbacks, `on_error`
handlers and device filters) must be regular functions.

## Calling map2 from a callback

Callbacks may call any map2 method: change mappings, send keys, switch
[snapshots](/map2/guides/mapping-keys/#swapping-mapping-sets), reset nodes or
[exit](/map2/guides/shutdown/#exiting-from-a-callback).

```python
import map2

reader = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([reader, mapper, writer])

def gaming_mode(key, state):
    if state == "down":
        mapper.map("w", "{up}")
        mapper.map("s", "{down}")
        writer.send("{volumeup}")
    return None

mapper.map("f9", gaming_mode)
```

### In a callback, map2 calls never wait

Calls that normally wait for map2 to finish something (`sync()`, `reset()`, `release_all()`,
`writer.flush()`, `device.grab()`, `reader.close()`, `map2.reset_all()`, `map2.shutdown()`, ...)
don't wait when you make them in a callback. They are applied in order and return `None` right away.
Waiting there could freeze map2: the thing you would wait for may be busy running your callback.

Calls that only wait and do nothing else (`sync()` and `writer.flush()`) can't do that, so they raise
`RuntimeError` in a callback. Don't call them there; the calls you make are applied in order anyway.
`map2.wait()` and `map2.testing.settle()` raise it too.

```python
import map2

reader = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([reader, mapper, writer])

def on_connect(device):
    device.grab()          # returns at once; the device is grabbed before its first event
    mapper.reset()         # queued, runs before the next event that reaches the mapper
    writer.send("{f13}")
    # writer.flush() would raise RuntimeError here; f13 is written in order anyway

reader.on_connect(on_connect)
```

This holds for every function map2 calls: key, axis, chord and text callbacks (including the
coroutines of `async def` callbacks), `on_connect` and
`on_disconnect`, window callbacks, device filters, `on_shutdown` hooks and the `on_error` handler.
It also holds for any other code that runs on one of map2's threads, such as a `__del__` method.

Inside a callback, the node's state describes things as they were before the current event, see
[State and control](/map2/guides/state-and-control/#snapshots-with-state).

## Errors in callbacks

An exception in a callback can't be raised at your call site: the callback runs later, in the
background. By default map2:

1. logs the traceback through the `logging` logger `"map2"`,
2. drops the event that caused it,
3. keeps running.

```text
ERROR:map2:error in callback of 'mapper 1' for 'a' (down)
Traceback (most recent call last):
  ...
ZeroDivisionError: division by zero
```

To handle such errors yourself, install a handler with `map2.on_error()`; to stop the script on
the first one, use `map2.wait(raise_errors=True)`:

```python
import map2

mapper = map2.Mapper()
mapper.map("f10", lambda key, state: 1 / 0)

def report(exc, ctx):
    print("callback failed:", ctx["context"], repr(exc))

map2.on_error(report)
map2.wait()
```

Both are described in [Handling errors](/map2/guides/errors/#errors-in-callbacks).

## See also

- [Handling errors](/map2/guides/errors/)
- [State and control](/map2/guides/state-and-control/)
- [Mapper reference](/map2/reference/mapper/)
