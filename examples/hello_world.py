"""
Creates a virtual keyboard and types "Hello world!" on it.
"""
import time

import map2

map2.default(layout="us")

# leaving the session flushes the writer, releases all keys and removes the virtual keyboard
with map2.session():
    reader = map2.Reader()
    writer = map2.Writer(capabilities={"keys": True})

    map2.link([reader, writer])

    # the desktop misses what a new device sends before it has opened it
    time.sleep(1)
    reader.send("Hello world!")
