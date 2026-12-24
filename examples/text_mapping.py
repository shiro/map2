"""
Hotstrings: typing a word replaces it with something else (or calls a function).
"""
import map2

reader = map2.Reader(filter="/dev/input/by-id/example")
mapper = map2.TextMapper()
writer = map2.Writer(clone_from=reader)

map2.link([reader, mapper, writer])

# typing "hello" erases it and types "bye"
mapper.map("hello", "bye")
# case-sensitive
mapper.map("LaSeRs", "lAsErS")

counter = 0


# text callbacks are called as callback(text, state) after the typed text was erased
def increment(text, state):
    global counter
    counter += 1
    print(f"typed {text!r} {counter} time(s)")


mapper.map("Something", increment)

map2.wait()
