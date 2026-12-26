---
title: Chords
description: Trigger mappings by pressing several keys at the same time with ChordMapper.
sidebar:
  order: 6
---

A chord is a set of keys you press at (almost) the same time, like j and k together. A
`ChordMapper` turns chords into key sequences or function calls. Keys that aren't part of a chord
pass through unchanged.

```python title="chords.py"
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
chords = map2.ChordMapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, chords, writer])

# j+k together: escape
chords.map(["j", "k"], "{esc}")
# s+d+f together: type a whole string
chords.map(["s", "d", "f"], "see you soon")

map2.wait()
```

Replace the filter with your own keyboard (see [Choosing devices](/map2/guides/devices/)).

## Mapping a chord

`map(keys, to)` takes a list of two or more plain keys and a key sequence or a callable. Pass both
arguments positionally. The order of the keys doesn't matter: `["j", "k"]` also fires when you
press k first.

Some keys can't be used in a chord:

- **modifiers** (ctrl, alt, shift, meta): `ValueError`. Modifiers always pass through. A chord
  still fires while you hold one, but map2 lifts the held modifiers while it types the chord's
  output, so ctrl+j+k types a plain escape.
- **lists with fewer than two different keys**: `ValueError`.

As with any key sequence, `"esc"` would type the letters e, s and c. Use `"{esc}"` for the key (see
[Keys and key sequences](/map2/guides/keys-and-sequences/)).

## Timing

The chord window is **50 ms** by default. Change it with `timeout` (1 to 1000 ms):

```python
import map2

chords = map2.ChordMapper(timeout=80)  # more time to press the keys together
chords.map(["j", "k"], "{esc}")
```

- When you press a key that is part of some chord, map2 holds it back and waits up to the window
  (50 ms by default) for the rest of the chord.
- As soon as all keys of a chord are down, the chord fires. If a bigger chord contains these keys
  (say you mapped both `["a", "s"]` and `["a", "s", "d"]`), map2 waits for the rest of the window to
  see whether you press d too.
- If the window ends without a chord, the held-back key is pressed normally and stays held as long
  as you hold it. If you release it before the window ends, it is typed as a normal tap.
- Pressing or releasing a modifier such as shift ends the wait too, so a held-back key is typed with
  the modifiers you held when you pressed it. Press the modifier before the chord, not in the middle.
- Keys that aren't part of any chord pass through without a delay.

So keys used in chords reach applications up to one window late. You'll rarely notice 50 ms. But if
you type fast, keep frequent letters out of chords: pressing k before you've let go of j can fire
j+k. A shorter `timeout` helps with that. A longer one makes chords easier to hit and delays those
keys more.

After a chord fires, its keys are "used up": their auto-repeat and release are swallowed. You must
release a key and press it again to start a new chord.

## Calling a function

A callable runs **once** when the chord fires, as `callback(chord, state)`. `chord` is the chord's
name: its keys joined with `+` in the order you mapped them (`"j+k"`). `state` is always `"down"`.
Return a key sequence to type it, or `None` to type nothing:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
chords = map2.ChordMapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, chords, writer])

counter = 0

def count(chord, state):
    global counter
    counter += 1
    print(f"{chord} pressed {counter} time(s)")  # "c+d pressed 1 time(s)"

chords.map(["c", "d"], count)

# the return value is typed
chords.map(["d", "f"], lambda: "{ctrl down}s{ctrl up}")

map2.wait()
```

Callbacks follow the general [callback rules](/map2/guides/callbacks/); unlike key callbacks, they
don't run again on repeat or release.

## Combining with other mappers

Put the `ChordMapper` in a chain like any other mapper. Usually it goes first, so later mappers see
the chord's output:

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
chords = map2.ChordMapper()
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, chords, mapper, writer])

chords.map(["j", "k"], "{esc}")
mapper.map("capslock", "{left_ctrl}")  # capslock is a ctrl key

map2.wait()
```

## State

`state().pending` lists the keys held back while the mapper waits for a chord. `state().consumed`
lists the keys that fired a chord and whose release will be swallowed. `reset()` drops pending keys
without typing them. See [State and control](/map2/guides/state-and-control/).

## See also

- [ChordMapper reference](/map2/reference/chord-mapper/)
- [Chords example](/map2/examples/chords/)
