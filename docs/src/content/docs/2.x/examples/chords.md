---
title: Chords
description: Chords example | map2 documentation
sidebar:
  order: 2
slug: 2.x/examples/chords
---

```python title="chords.py"
import map2

reader = map2.Reader(patterns=[ "/dev/input/by-id/example"])
mapper = map2.ChordMapper()
writer = map2.Writer(clone_from = "/dev/input/by-id/example")

map2.link([reader, mapper, writer])

mapper.map(["a", "b"], "c")

counter = 0

def increment():
  global counter
  counter += 1
mapper.map(["c", "d"], increment)
```
