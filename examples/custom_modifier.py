"""
Turns capslock into a custom modifier: capslock+a types 'b'. A tap of capslock alone still types capslock.
"""
import map2

reader = map2.Reader(filter="/dev/input/by-id/example")
writer = map2.Writer(clone_from=reader)

# a modifier mapper transforms any key into a modifier key, we'll use it on capslock here
mapper = map2.ModifierMapper("capslock")

map2.link([reader, mapper, writer])

# capslock+a -> b
mapper.map("a", "b")
# capslock+meta+q -> w
mapper.map("#q", "w")

map2.wait()
