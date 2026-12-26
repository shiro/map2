---
title: Testing your scripts
description: Test map2 scripts without real devices using map2.testing, fake devices, a virtual clock and pytest.
sidebar:
  order: 18
---

`map2.testing` runs your mappings without touching real hardware. Inside a testing session, every
Reader, Writer and Window uses an in-memory backend. No device is opened or grabbed, and no uinput
device is created, so tests run anywhere, without root, in CI. Time is virtual, so tests of taps and
chords give the same result every time. An exception raised in a callback fails the test instead of
being logged.

```py title="test_remap.py"
import map2
from map2 import testing as t

def test_capslock_is_escape():
    with t.session():
        reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
        map2.link([reader, mapper, writer])
        mapper.map("capslock", "{esc}")

        t.push(reader, "capslock")   # press and release capslock
        t.settle()                   # wait until map2 has processed it
        assert t.drain(writer) == "+esc -esc"
```

Run it with `pytest` like any other test.

:::note[About the examples on this page]
Only one testing session can be active at a time. Entering a second one raises `RuntimeError`.
The rest of this page shows **test bodies**: code that runs inside an active session. The
[pytest fixture](#a-pytest-fixture) below provides that session (and the docs test suite runs
every example inside one). In a standalone script, wrap the code in `with t.session():`.
:::

## The loop: push, settle, drain

1. **Feed events in.** `t.push(node, events)` injects events into a node. For a Reader they come out
   as if a device sent them. For a mapper or Writer they go into its input.
2. **Wait.** `t.settle()` blocks until every event pushed so far has been processed, including
   callbacks and everything they send.
3. **Check the output.** `t.drain(writer)` returns and removes what the Writer has written.
   `t.peek(writer)` returns it without removing it.

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])
mapper.map("a", "b")
mapper.map("^h", "{backspace}")

t.push(reader, "a")
t.push(reader, "+left_ctrl h -left_ctrl")
t.settle()

assert t.drain(writer) == "+b -b +left_ctrl -left_ctrl +backspace -backspace +left_ctrl -left_ctrl"
assert t.drain(writer) == ""  # drained
```

The output shows exactly what the virtual device would emit. In the example, ctrl is lifted while
backspace is sent, as the mapping asks for a plain backspace.

## Event notation

Events are written as short strings. `drain()` returns an `Events` list that compares equal to such
a string.

| Notation | Meaning |
| --- | --- |
| `+a` | a down |
| `-a` | a up |
| `=a` | a auto-repeat |
| `a` | a tap (down + up) |
| `rel:x:-15` | any event as `TYPE:CODE:VALUE`, e.g. mouse motion |
| `abs:hat0x:1` | an absolute axis |
| `+&nav`, `%launch` | a [virtual modifier or key](/map2/guides/virtual-keys/) |
| `\|` | end of a frame (`SYN_REPORT`) |

Key names are map2's own key names, the same ones `pressed_keys` reports (`left_ctrl`, `left_shift`,
`capslock`, `btn_left`), case-insensitive, with `_` and `-` interchangeable and the usual aliases. Events
print with the canonical names (`ctrl` is the left key, so it prints as `left_ctrl`).

Helpers build the same lists in code: `t.ev(spec)` parses a string, `t.tap("a", "b")` taps keys in
order, and `t.hold(key, inner)` wraps events in a press and release:

```python
from map2 import testing as t

assert t.tap("a", "b") == "+a -a +b -b"
assert t.hold("left_ctrl", t.tap("c")) == "+left_ctrl +c -c -left_ctrl"
assert t.ev("rel:x:5") + "btn_left" == "rel:x:5 +btn_left -btn_left"

event = t.ev("+a")[0]
print(event.name, event.value)  # KEY_A 1
```

`drain()` leaves out frame ends. Pass `frames=True` to see them as `|`.

## Fake devices

To test a script that opens real devices with a `filter=`, plug in fake devices first.
`t.add_device()` takes a name and the same fields that filters match on: `path`, `kind`,
`vendor`, `product`, `bustype`, `phys`, `uniq`, `properties`. The returned `FakeDevice` can
`write()` events and `unplug()`:

```python
import map2
from map2 import testing as t

kbd = t.add_device("Test Keyboard", path="/dev/input/by-id/test-keyboard", kind="keyboard")

reader = map2.Reader(filter="/dev/input/by-id/test-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])
mapper.map("capslock", "{left_ctrl}")

assert kbd.grabbed  # the Reader grabbed it

kbd.write("+capslock")       # the device reports capslock down
t.settle()
assert t.drain(writer) == "+left_ctrl"

kbd.unplug()                 # map2 releases what the device held
t.settle()
assert t.drain(writer) == "-left_ctrl"
assert reader.devices == []
```

Devices added later show up through hotplug, just like real ones. `open_errno=` makes opening fail
(e.g. `errno.EACCES` to test your `map2.DevicePermissionError` handling). `t.devices()` lists the fake
devices that are plugged in.

## The virtual clock: taps, chords and timers

In a session, time stands still until you move it. Anything scheduled for later, such as the end of
a tap, a pending chord or a delayed hotstring callback, happens only when you call:

- `t.advance(ms)`: move the clock forward by `ms` milliseconds and fire the timers that become due,
  in order.
- `t.run_timers()`: move the clock forward until no timers are pending.

`t.now_ms()` is the current virtual time, and `t.pending_timers()` lists when pending timers fire.

```python
import map2
from map2 import testing as t

reader, chords, writer = map2.Reader(), map2.ChordMapper(), map2.Writer()
map2.link([reader, chords, writer])
chords.map(["j", "k"], "{esc}")

# j alone is held back while the mapper waits for a chord ...
t.push(reader, "+j")
t.settle()
assert t.drain(writer) == ""

# ... and pressed once the 50 ms window has passed
t.advance(50)
assert t.drain(writer) == "+j"
t.push(reader, "-j")
t.settle()
assert t.drain(writer) == "-j"

# j and k within the window: the chord fires
t.push(reader, "+j")
t.settle()
t.advance(30)
t.push(reader, "+k -j -k")
t.settle()
assert t.drain(writer) == "+esc -esc"
```

Threads that your own code starts (like the timer threads in the
[mouse guide](/map2/guides/mouse-and-gamepads/#continuous-movement-with-a-timer)) are not covered by
`settle()` or the virtual clock. Test what they do directly, or only check the part that happens
right away. Coroutines of [`async def` callbacks](/map2/guides/callbacks/#async-def-callbacks) are
covered: `settle()` waits until they finish, but `asyncio.sleep` in them takes real time.

## Errors from callbacks

In a session, an exception raised in a callback (or in a window or hotplug callback) is collected
and re-raised by the next `settle()`, `advance()` or `run_timers()`. It is re-raised as itself, with
a note saying where it happened. All collected errors are in its `errors` attribute:

```python
import map2
from map2 import testing as t

reader, mapper, writer = map2.Reader(), map2.Mapper(), map2.Writer()
map2.link([reader, mapper, writer])

def broken(key, state):
    return {"a": "b"}[key]  # KeyError for any other key

mapper.map("x", broken)

t.push(reader, "+x")
try:
    t.settle()
except KeyError as e:
    print(e.__notes__[0])  # map2: raised in the background (callback of 'mapper 1' for 'x' (down))
```

A callback that returns an invalid value (say an `int`) raises `TypeError` in the same way.
Background errors that aren't Python exceptions raise `t.CallbackError`, and `t.SettleTimeout`
means map2 didn't finish within the timeout (e.g. a callback blocks).

`settle()` must not be called from inside a map2 callback (`RuntimeError`).

## Windows

`map2.Window()` works in a session too. `t.focus(cls, title="", instance="")` makes a fake window
the active one, and `t.blur()` removes the focus:

```python
import map2
from map2 import testing as t

seen = []
window = map2.Window()
window.on("focus", lambda info: seen.append(("focus", info["class"])))
window.on("blur", lambda info: seen.append(("blur", info["class"])))

t.focus("firefox", title="GitHub - Mozilla Firefox")
t.blur()
t.settle()
assert seen == [("focus", "firefox"), ("blur", "firefox")]
```

## A pytest fixture

Wrap every test in a session with an autouse fixture in `conftest.py`:

```py title="conftest.py"
import pytest
from map2 import testing as t

@pytest.fixture(autouse=True)
def map2_session():
    with t.session() as session:
        yield session
```

When the session ends, it settles one last time and fails if a background error is still pending,
or (with the default `strict=True`) if events were dropped or a node crashed. `session()` takes
these options:

| Option | Default | Meaning |
| --- | --- | --- |
| `clock` | `"virtual"` | `"real"` uses real time (timers fire on their own) |
| `errors` | `"collect"` | `"default"` logs background errors and continues, as in production |
| `strict` | `True` | fail on exit if events were dropped or a node panicked |

## Testing a script file

You don't have to restructure a script to test it. Plug in fake devices at the paths the script
uses, run it with `runpy`, and inspect the nodes it created. `map2.wait()` returns at once in a
session, so the script runs to the end and returns its globals:

```py title="test_my_script.py"
import runpy
from map2 import testing as t

def test_capslock_types_escape():
    kbd = t.add_device("My Keyboard", path="/dev/input/by-id/my-keyboard")
    script = runpy.run_path("my_script.py", run_name="__main__")
    t.settle()

    kbd.write("capslock")
    t.settle()
    assert t.drain(script["writer"]) == "+esc -esc"
```

The same thing, runnable here, with the script inlined as a string:

```python
import pathlib
import runpy
import tempfile
from map2 import testing as t

SCRIPT = '''
import map2
reader = map2.Reader(filter="/dev/input/by-id/test-kbd")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])
mapper.map("capslock", "{esc}")
map2.wait()
'''

kbd = t.add_device("Test Keyboard", path="/dev/input/by-id/test-kbd")
with tempfile.TemporaryDirectory() as tmp:
    path = pathlib.Path(tmp) / "my_script.py"
    path.write_text(SCRIPT)
    script = runpy.run_path(str(path), run_name="__main__")
t.settle()

kbd.write("capslock")
t.settle()
assert t.drain(script["writer"]) == "+esc -esc"
```

`map2.exit(code)` doesn't exit during a session. The codes are recorded and available as
`session.exit_codes` once the session has ended. map2's own example scripts are tested this way;
see `tests/python/test_examples.py` in the repository.

## See also

- [map2.testing reference](/map2/reference/testing/)
- [Handling errors](/map2/guides/errors/)
