---
title: Choosing devices
description: Pick which input devices a script reads, grab them, and follow devices as they are plugged in and out.
sidebar:
  order: 1
---

A [Reader](/map2/reference/reader/) reads input devices (`/dev/input/event*`) and passes their
events to the nodes it is linked to. You tell it which devices to use with `filter=`, and it opens
every matching device, including ones plugged in later.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

mapper.map("capslock", "{esc}")
map2.wait()
```

The examples on this page use made-up devices ("My Keyboard" at `/dev/input/by-id/my-keyboard`,
"My Mouse", "My Gamepad"). Replace them with your own; see
[finding your devices](#finding-your-devices).

## Finding your devices

`map2.list_devices()` lists the input devices without opening them. Each entry is a
[DeviceInfo](/map2/reference/device/) with the device's path, name, ids and kinds:

```python
import map2

for info in map2.list_devices():
    print(info.path, info.name, hex(info.vendor), hex(info.product), sorted(info.kind))
```

```text
/dev/input/event3 My Keyboard 0x46d 0xc31c ['key', 'keyboard']
/dev/input/event5 My Mouse 0x46d 0xc077 ['mouse']
```

It takes the same filters as `Reader`, so you can check a filter before using it:
`map2.list_devices({"kind": "keyboard"})`. Listing works without any special permissions. Reading the
devices needs them, see [Running without root](/map2/guides/secure-setup/).

From a terminal, `python -m map2 devices` prints the same list as a table, and
`python -m map2 monitor FILTER` shows the events of the matching devices without grabbing them (see
[Finding key names](/map2/guides/keys-and-sequences/#finding-key-names)):

```bash
python -m map2 devices
python -m map2 monitor /dev/input/by-id/my-keyboard   # or a name regex, or kind=keyboard
```

:::tip
Event numbers (`event3`) can change between boots. Prefer the stable symlinks in
`/dev/input/by-id/` (`ls -l /dev/input/by-id/`) or match on the name or ids.
:::

## Filter

`filter=` accepts several forms. Pick the one that identifies your device most reliably.

| Form | Matches |
| --- | --- |
| `str` | an exact device path. Symlinks such as `/dev/input/by-id/...` are followed, also when the device is plugged in later or gets another number. Not a regex. |
| `re.Pattern` | the device **name**, with `re.search` (unanchored) |
| `dict` | every given key must match |
| callable | `filter(info)` returns true for the devices to use |
| `list` / `tuple` | any of the filters in it |

```python
import re
import map2

# by path
by_path = map2.Reader(filter="/dev/input/by-id/my-keyboard")

# by name (a compiled regex is searched in the device name)
by_name = map2.Reader(filter=re.compile("My Keyboard"), grab=False)

# by properties: every key must match
by_ids = map2.Reader(filter={"vendor": 0x046D, "product": 0xC31C}, grab=False)

# any Python check, given a DeviceInfo
by_check = map2.Reader(filter=lambda info: "keyboard" in info.kind and info.vendor == 0x046D, grab=False)

# several filters: a device is used if any of them matches
either = map2.Reader(filter=[re.compile("My Keyboard"), {"kind": "mouse"}], grab=False)
```

(The extra readers use `grab=False` because only one program can [grab](#grab) a device.)

A Reader skips the virtual devices of your own Writers, unless the filter gives the exact `path` or `name` of
one. A `name` that `clone_from=` copied doesn't count.

### Dict keys

| Key | Value | Matches |
| --- | --- | --- |
| `path` | `str` or `re.Pattern` | the device node, e.g. `/dev/input/event3` |
| `name` | `str` or `re.Pattern` | the device name, e.g. `"Keychron K2"` |
| `phys` | `str` or `re.Pattern` | the physical location, e.g. `"usb-0000:00:14.0-2/input0"` |
| `uniq` | `str` or `re.Pattern` | a unique id (serial number, Bluetooth address), if any |
| `vendor`, `product`, `bustype` | `int` | USB/Bluetooth ids, e.g. `0x046D` |
| `kind` | `str` | `keyboard`, `key`, `mouse`, `touchpad`, `touchscreen`, `tablet`, `tablet_pad`, `joystick`, `pointingstick`, `trackball`, `switch`, `accelerometer` |
| `properties` | `dict` | udev properties, values `str` or `re.Pattern`, e.g. `{"ID_INPUT_KEYBOARD": "1"}` |

A `str` value matches exactly; an `re.Pattern` is searched. Unknown keys and an empty dict raise
`TypeError` (an empty filter would match every device, including the power button); an unknown
`kind` raises `ValueError`.

A filter callable that raises counts as "no match", and the exception is reported like other
[background errors](/map2/guides/errors/#errors-in-callbacks).

:::caution
Only `filter=` selects devices. `name=` is the node's own name, used in error messages.
:::

## Grab

By default a Reader **grabs** its devices: map2 takes them for itself, and the desktop only sees
what map2 writes through a [Writer](/map2/reference/writer/). That's what lets a mapping
replace a key instead of adding to it.

| Arguments | What happens |
| --- | --- |
| `grab=True` (default) | waits until no key is held on the device (at most `grab_timeout`, 2000 ms), then grabs it |
| `grab_immediately=True` | grabs right away |
| `grab=False` | read-only: map2 sees the events, and so does every other program |

The default waits because you usually start a script by pressing Enter in a terminal: grabbing while
Enter is still down would leave it stuck on the desktop. If a key is still held after `grab_timeout`
milliseconds, map2 logs a warning and grabs anyway. Raise the timeout if you tend to keep a key down
while a script starts. Lower it, or use `grab_immediately`, to take the keyboard sooner:

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"}, grab_timeout=5000)
```

`grab=False` together with `grab_immediately=True` makes no sense and raises `ValueError`.

A read-only Reader suits hotkeys that run code without changing what you type. Don't link it to a
Writer, or every key arrives twice:

```python
import map2

keyboard = map2.Reader(filter={"kind": "keyboard"}, grab=False)
hotkeys = map2.Mapper()
keyboard.link_to(hotkeys)

def on_hotkey(key, state):
    if state == "down":
        print("ctrl+alt+t pressed")

hotkeys.map("^!t", on_hotkey)
map2.wait()
```

You can change it later with `reader.grab()` (or `grab(immediately=True)`) and
`reader.ungrab()`. `ungrab()` first releases keys map2 forwarded as held (`release=False` skips
that); events keep flowing to the linked nodes afterwards. If another program already grabbed the
device, grabbing raises [`map2.DeviceBusy`](/map2/guides/errors/).

:::danger[Don't lock yourself out]
If you grab your only keyboard and don't link it to a Writer, you can't type until the script
stops. Keep a way out while testing: run the script with a timeout, or map a key to
[`map2.exit()`](/map2/guides/shutdown/#exiting-from-a-callback).
:::

## Several keyboards

A Reader can read many devices at once; mappers see their events merged. To give each keyboard
its own mappings, use a Reader per keyboard, or [route devices individually](#per-device-routing):

```python
import re
import map2

out = map2.Writer(capabilities={"keys": True})

main = map2.Reader(filter=re.compile("My Keyboard"))
main_mapper = map2.Mapper()
map2.link([main, main_mapper, out])

pad = map2.Reader(filter=re.compile("Macro Pad"))  # nothing matches yet: waits for it
pad_mapper = map2.Mapper()
map2.link([pad, pad_mapper, out])

pad_mapper.map("1", "{ctrl down}c{ctrl up}")
map2.wait()
```

A Reader whose filter matches nothing right now is fine: it opens the device when it shows up.
It logs a warning on the `"map2"` logger, since a typo in the filter looks the same.

Modifiers are shared by default: shift held on one keyboard counts for keys from another, like on
the desktop. A mapper's `modifier_scope=` changes that, see
[Mapping keys](/map2/guides/mapping-keys/#modifier-scope).

## Hotplug

A Reader keeps watching for devices. `reader.devices` lists the ones open right now as
[Device](/map2/reference/device/) objects, and two callbacks tell you about changes:

```python
import map2

reader = map2.Reader(filter={"kind": "keyboard"})

def connected(device):
    print("connected:", device.name, device.path)
    if device.name == "Some Other Keyboard":
        return False  # reject it: closed and ungrabbed again

def disconnected(device):
    print("disconnected:", device.name)

reader.on_connect(connected)
reader.on_disconnect(disconnected)
print([d.name for d in reader.devices])
map2.wait()
```

- `on_connect(callback)` is called right away for the devices already open, then for each new
  one. The device's events are held back until the callback returns, so you can set up
  [per-device links](#per-device-routing) before its first key arrives. A callback that takes
  longer than the Reader's `on_connect_timeout` (2000 ms by default) gets a warning, and the events are
  delivered anyway.
- Returning `False` from `on_connect` rejects the device, whether it connects later or was already
  open when you set the callback: it is ungrabbed and closed, and `on_disconnect` isn't called for
  it. Only `False` itself rejects; `None` or other falsy values keep the device.
- `on_disconnect(callback)` runs after a device was unplugged (or the Reader closed). By then map2
  has already sent a release for every key held on it, so nothing stays stuck, and
  `device.connected` is `False`.

`None` removes a callback. Use `reader.close()` to stop reading altogether: held keys are released,
the devices ungrabbed and closed. It waits up to `timeout` milliseconds (`reader.close(timeout=1000)`) for
that, then lets it finish in the background.

## Per-device routing

A [Device](/map2/reference/device/) is a node too. Linking it routes only that device's events.
Events go to the nodes linked to the Device **and** to the nodes linked to its Reader:

```python
import map2

keyboards = map2.Reader(filter={"kind": "keyboard"})
out = map2.Writer(capabilities={"keys": True})
laptop, external = map2.Mapper(), map2.Mapper()
laptop.link_to(out)
external.link_to(out)

def route(device):
    if device.name and "My Keyboard" in device.name:
        device.link_to(external)
    else:
        device.link_to(laptop)

keyboards.on_connect(route)
external.map("capslock", "{esc}")
map2.wait()
```

A Device also answers questions about the physical state, whether or not the keys were forwarded:

```python
import map2

reader = map2.Reader(filter={"kind": "joystick"}, grab=False)
for device in reader.devices:
    print(device.name, device.pressed_keys, device.is_pressed("btn_south"), device.abs_value("X"))
```

`pressed_keys` is a `frozenset` of [key names](/map2/reference/keys/) such as `{"left_ctrl", "a"}`.
`abs_value(axis)` returns the last value of an absolute axis, or `None` if the device has no such
axis.

### Opening one device directly

`map2.Device.open(filter)` opens exactly one device without a Reader. It raises
`map2.DeviceNotFound` if nothing matches and `ValueError` if several devices match. It takes
`grab=`, `grab_immediately=` and `grab_timeout=` like a Reader. It is not hotplug-aware: when the
device is unplugged, the Device ends for good.

```python
import re
import map2

pad = map2.Device.open(re.compile("My Gamepad"))
pad.on_disconnect(lambda device: print(device.name, "unplugged"))
map2.link([pad, map2.Mapper(), map2.Writer(clone_from=pad)])
map2.wait()
```

## Watching without reading

A [Watcher](/map2/reference/watcher/) only reports devices coming and going. It never opens or
grabs them, so it works next to other programs and needs no access to the events. Its callbacks
get a [DeviceInfo](/map2/reference/device/), and `on_connect` is also called for devices already
present:

```python
import map2

watcher = map2.Watcher(filter={"kind": "joystick"})
watcher.on_connect(lambda info: print("gamepad connected:", info.name))
watcher.on_disconnect(lambda info: print("gamepad gone:", info.name))
print(watcher.devices)
map2.wait()
```

## A Reader without devices

`map2.Reader()` with no filter opens nothing. It is still a valid source: `reader.send()` emits a
[key sequence](/map2/guides/keys-and-sequences/) as if a device had typed it, through everything
linked after it.

```python
import map2

source = map2.Reader()
mapper = map2.Mapper()
writer = map2.Writer()
map2.link([source, mapper, writer])

mapper.map("a", "b")
source.send("a")  # the writer types "b"
```

## See also

- [Routing](/map2/guides/routing/)
- [Running without root](/map2/guides/secure-setup/)
- [Reader reference](/map2/reference/reader/), [Device reference](/map2/reference/device/),
  [Watcher reference](/map2/reference/watcher/)
