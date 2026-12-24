"""
Tab as a modifier: tab+<key> sends alt+meta+shift+<key>; a tap of tab alone still types tab.
"""
import map2

reader = map2.Reader(filter="/dev/input/by-id/example")
writer = map2.Writer(clone_from=reader)

mapper = map2.ModifierMapper("tab")


def as_sequence(key):
    """The key name passed to callbacks, as key-sequence syntax."""
    if len(key) > 1:
        return "{" + key + "}"  # named keys: "f1" -> "{f1}", "space" -> "{space}"
    if key in "{}\\":
        return "\\" + key  # characters that are special in sequences
    return key


# called for every key pressed while tab is held: fn(key, state), state is "down", "repeat" or "up"
def fn(key, state):
    if state != "down":
        return None  # drop repeats and releases
    return "{alt down}{meta down}{shift down}" + as_sequence(key) + "{alt up}{meta up}{shift up}"


mapper.map_fallback(fn)

map2.link([reader, mapper, writer])

map2.wait()
