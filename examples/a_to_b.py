"""
Maps the 'a' key to 'b', and meta+q to t, on one keyboard.

Find your keyboard with `python -c "import map2; print(map2.list_devices({'kind': 'keyboard'}))"` and put
its path (or `{"name": ...}`) in the filter below.
"""
import map2

# read from the keyboard (grabbed as soon as no key is held, so the desktop doesn't see the raw events)
reader = map2.Reader(filter="/dev/input/by-id/example")
mapper = map2.Mapper()
# a virtual keyboard with the same capabilities as the real one
writer = map2.Writer(clone_from=reader)

map2.link([reader, mapper, writer])

mapper.map("a", "b")
# '#' is meta (either side): meta+q types 't' (meta is lifted while 't' is typed)
mapper.map("#q", "t")

map2.wait()
