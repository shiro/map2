---
title: Hello world
description: Creating new virtual input events
sidebar:
  order: 1
slug: 2.x/examples/hello-world
---

```python title="hello_world.py"
'''
Creates a virtual output keyboard device and types "Hello world!" on it.
'''
import map2
import time

map2.default(layout = "us")

reader = map2.Reader()
writer = map2.Writer(capabilities = {"keys": True})

map2.link([reader, writer])

reader.send("Hello world!")

# keep running for 1sec so the event can be processed
time.sleep(1)
```

To emit custom events, we need an output device, so we create a virtual one using [Writer](/map2/2.x/api/writer/).
The device needs the `keys` capability in order to emit keyboard key events.

Since we don't want to intercept a physical input device, but instead send events
programmatically, we create a [Reader](/map2/2.x/api/reader/).

Finally we need to link the input and output devices, so events can flow.
