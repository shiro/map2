"""
Chords: pressing several keys at (almost) the same time triggers a mapping.
"""
import map2

reader = map2.Reader(filter="/dev/input/by-id/example")
mapper = map2.ChordMapper()
writer = map2.Writer(clone_from=reader)

map2.link([reader, mapper, writer])

# a+b together types 'c', a+d types 'e', i+j types 'o'
mapper.map(["a", "b"], "c")
mapper.map(["a", "d"], "e")
mapper.map(["i", "j"], "o")

counter = 0


# chord callbacks are called once per chord as callback(chord, state), e.g. ("c+d", "down")
def increment(chord, state):
    global counter
    counter += 1
    print(f"chord {chord} pressed {counter} time(s)")


mapper.map(["c", "d"], increment)

map2.wait()
