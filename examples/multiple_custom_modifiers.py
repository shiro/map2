"""
Two custom modifiers chained: 'a' and 'b' become modifiers (a tap still types the key).
"""
import map2

reader = map2.Reader(filter="/dev/input/by-id/example")
writer = map2.Writer(clone_from=reader)

mod1 = map2.ModifierMapper("a")
mod2 = map2.ModifierMapper("b")

map2.link([reader, mod1, mod2, writer])

# a+z -> 1, b+z -> 2
mod1.map("z", "1")
mod2.map("z", "2")
# b+a -> y
mod2.map("a", "y")

map2.wait()
