---
title: Mice and gamepads
description: Remap mouse motion and gamepad axes, emit motion from keys, and build virtual mice and controllers.
sidebar:
  order: 12
---

map2 handles more than keys. Mouse buttons and gamepad buttons are keys too (`btn_left`,
`btn_south`), so `map()` works for them. Mouse motion, scroll wheels and gamepad sticks are *axes*.
You handle them with `map_relative()` and `map_absolute()`, and emit them with `{relative ...}` and
`{absolute ...}` in key sequences.

## Buttons

Buttons work like keys in every mapper. For example, to make the mouse's side button a left click:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-mouse")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

mapper.map("btn_side", "{btn_left}")  # braces: "btn_left" would type the letters
# the extra button types a shortcut
mapper.map("btn_extra", "{ctrl down}c{ctrl up}")

map2.wait()
```

Replace the filter with your own device (see [devices](/map2/guides/devices/)). Common button names:
`btn_left`, `btn_right`, `btn_middle`, `btn_side`, `btn_extra` (mouse) and `btn_south`, `btn_east`,
`btn_north`, `btn_west`, `btn_tl`, `btn_tr`, `btn_tl2`, `btn_tr2`, `btn_select`, `btn_start`,
`btn_thumbl`, `btn_thumbr` (gamepad). See the [key list](/map2/reference/keys/).

## Handling motion: `map_relative` and `map_absolute`

Mice report *relative* motion: "moved 5 units right". Gamepad sticks, touchpads and tablets report
*absolute* positions: "the stick is at 200". A [Mapper](/map2/guides/mapping-keys/) forwards both
unchanged until you set a handler:

- `map_relative(handler)` calls `handler(axis, value)` for every relative event, e.g. `("rel_x", 5)`.
- `map_absolute(handler)` calls `handler(axis, value)` for every absolute event, e.g. `("abs_x", 200)`.

Axis names are the lowercase evdev names: `rel_x`, `rel_y`, `rel_wheel`, `rel_hwheel` for mice and
`abs_x`, `abs_y`, `abs_rx`, `abs_ry`, `abs_z`, `abs_hat0x`, ... for gamepads. The handler's return
value decides what happens. This works the same way as for [key callbacks](/map2/guides/callbacks/):

| Return | Effect |
| --- | --- |
| `True` | forward the event unchanged |
| a `str` | emit that key sequence instead |
| `None` / `False` | drop the event |

This example inverts the scroll wheel and slows the mouse down:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-mouse")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

def on_motion(axis, value):
    if axis == "rel_wheel":
        return "{relative WHEEL %d}" % -value
    if axis in ("rel_x", "rel_y"):
        # halve the speed (keep at least 1 unit so slow movements still register)
        slow = value // 2 or (1 if value > 0 else -1)
        return "{relative %s %d}" % (axis[4:].upper(), slow)
    return True  # everything else unchanged

mapper.map_relative(on_motion)

map2.wait()
```

Handlers run for every event. A mouse sends hundreds per second, so keep them fast. Like key
callbacks, a handler can also take fewer parameters or a `ctx` keyword.

:::note
Modern mice also send high-resolution wheel events (`rel_wheel_hi_res`). If scrolling behaves oddly
after you change `rel_wheel`, handle or drop `rel_wheel_hi_res` too.
:::

## Emitting motion

In a [key sequence](/map2/guides/keys-and-sequences/), `{relative AXIS VALUE}` emits relative motion
and `{absolute AXIS VALUE}` sets an absolute axis. Axis names are the evdev names without the prefix:
`X`, `Y`, `WHEEL`, `HWHEEL` for relative axes, and `X`, `Y`, `RX`, `RY`, `Z`, `RZ`, `HAT0X`, `HAT0Y`,
... for absolute ones. Values are integers and may be negative.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
keyboard = map2.Writer(clone_from=reader)
mouse = map2.Writer(capabilities={"rel": True, "buttons": True})
map2.link([reader, mapper, keyboard])

# move the mouse with the arrow keys while holding meta
mapper.map("#{up}", lambda: mouse.send("{relative Y -20}"))
mapper.map("#{down}", lambda: mouse.send("{relative Y 20}"))
mapper.map("#{left}", lambda: mouse.send("{relative X -20}"))
mapper.map("#{right}", lambda: mouse.send("{relative X 20}"))
# meta+enter clicks
mapper.map("#{enter}", lambda key, state: mouse.send("{btn_left}") if state == "down" else None)

map2.wait()
```

The motion lambdas run on every key state, including auto-repeat, so holding meta+right keeps
moving the pointer at your keyboard's repeat rate. For smooth movement at a fixed rate, use a
[timer](#continuous-movement-with-a-timer).

## Virtual mice and gamepads: `capabilities`

A [Writer](/map2/guides/writing-output/) creates a virtual device. By default it can emit keys,
buttons and relative axes, so it already works as a keyboard and mouse. For anything else, say what
the device can emit with `capabilities=`:

| Key | Value | Enables |
| --- | --- | --- |
| `keys` | `bool` | keyboard keys |
| `buttons` | `bool` | mouse and gamepad buttons |
| `rel` | `bool` | relative axes (`X`, `Y`, `WHEEL`, `HWHEEL`, ...) |
| `abs` | `bool` or `dict` | absolute axes |

`"abs": True` enables every non-multitouch axis with the range 0-255, starting at 128. A dict enables
specific axes. Each value is `True` (the same range and start) or an `AbsSpec` dict with any of `value`
(initial value), `min`,
`max`, `fuzz`, `flat` and `resolution`, all integers that default to 0:

```python
import map2

gamepad = map2.Writer(
    device_name="My virtual gamepad",
    capabilities={
        "buttons": True,
        "abs": {
            # sticks: -32768..32767, centered, with a small dead zone
            "X": {"value": 0, "min": -32768, "max": 32767, "flat": 128},
            "Y": {"value": 0, "min": -32768, "max": 32767, "flat": 128},
            # d-pad: -1, 0 or 1
            "HAT0X": {"min": -1, "max": 1},
            "HAT0Y": {"min": -1, "max": 1},
            # a trigger with the default range 0-255
            "Z": True,
        },
    },
)

gamepad.send("{absolute X 32767}{btn_south}")  # stick right, tap A

map2.wait()
```

Invalid capabilities raise right away: `TypeError` for wrong types and `ValueError` for unknown axis
names. Multitouch axes (`MT_*`) need an explicit range. To copy a real device instead, use
`clone_from=` (it can't be combined with `capabilities`).

## Keyboard to controller

This maps WASD to the left stick of a virtual gamepad and a few keys to buttons. It is a shortened
version of the [keyboard to controller example](/map2/examples/keyboard-to-controller/):

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
controller = map2.Writer(
    device_name="virtual controller",
    capabilities={
        "buttons": True,
        "abs": {
            "X": {"value": 128, "min": 0, "max": 255},
            "Y": {"value": 128, "min": 0, "max": 255},
        },
    },
)
map2.link([reader, mapper, controller])

def stick(axis, offset):
    def fn(key, state):
        if state == "down":
            controller.send("{absolute %s %d}" % (axis, 128 + offset))
        elif state == "up":
            controller.send("{absolute %s 128}" % axis)  # back to the center
    return fn

mapper.map("w", stick("Y", -80))
mapper.map("s", stick("Y", 80))
mapper.map("a", stick("X", -80))
mapper.map("d", stick("X", 80))

# keys to buttons
mapper.map("space", "{btn_south}")
mapper.map("left_shift", "{btn_select}")
mapper.map("enter", "{btn_start}")

map2.wait()
```

A key name longer than one character needs braces in the target: `"{btn_south}"` holds the button,
while `"btn_south"` would type those letters.

There is no keyboard Writer here. Unmapped keys go to the controller, and the virtual device drops
events it has no capability for, so the keyboard can't type while the script runs. To keep typing,
route the keys you don't map to a second Writer (see [routing](/map2/guides/routing/)).

## Continuous movement with a timer

Holding a key should move the mouse smoothly, not at the keyboard's repeat rate. map2 has no timer
API. Use a Python thread that sends motion while the key is held:

```python
import threading
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
keyboard = map2.Writer(clone_from=reader)
mouse = map2.Writer(capabilities={"rel": True, "buttons": True})
map2.link([reader, mapper, keyboard])

moving = {}  # key -> threading.Event that stops its thread

def move(axis, step):
    def fn(key, state):
        if state == "down":
            stop = moving[key] = threading.Event()
            mouse.send("{relative %s %d}" % (axis, step))  # move once right away

            def loop():
                while not stop.wait(0.02):  # then every 20 ms
                    mouse.send("{relative %s %d}" % (axis, step))

            threading.Thread(target=loop, daemon=True).start()
        elif state == "up" and key in moving:
            moving.pop(key).set()
        # None: the key itself is not typed (repeats are dropped too)
    return fn

mapper.map("#w", move("Y", -15))
mapper.map("#s", move("Y", 15))
mapper.map("#a", move("X", -15))
mapper.map("#d", move("X", 15))

map2.wait()
```

`Writer.send()` is safe to call from any thread. Mark the threads `daemon=True` so they don't keep
the script alive after `map2.wait()` returns. The [WASD mouse control
example](/map2/examples/wasd-mouse-control/) does the same with a small `setInterval` helper class.

## See also

- [Writing output](/map2/guides/writing-output/)
- [Mapper reference](/map2/reference/mapper/), [Writer reference](/map2/reference/writer/)
- Examples: [WASD mouse control](/map2/examples/wasd-mouse-control/),
  [keyboard to controller](/map2/examples/keyboard-to-controller/)
