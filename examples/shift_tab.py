import map2

reader = map2.Reader(filters=["/dev/input/by-id/example"])
writer = map2.Writer(clone_from = "/dev/input/by-id/example")

# same setup as the 'tab mod' in the mappings config
mapper = map2.ModifierMapper("tab")


def fn(key, state):
    if state != "down":
        return
    return "{alt down}{meta down}{shift down}" + key + "{alt up}{meta up}{shift up}"


mapper.map_fallback(fn)

map2.link([reader, mapper, writer])
