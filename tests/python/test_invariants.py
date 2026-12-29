"""Property tests (DT§3.13) over real node chains with seeded random inputs and mapping tables.

Invariants on what the Writer receives:
1. no stray up/repeat: ``-k``/``=k`` only while ``k`` is down;
2. no double down: ``+k`` never twice without ``-k`` in between;
3. no stuck keys: once every physical key is released and timers ran, nothing is held;
4. transparency: with no mappings the output equals the input.
"""

import random

import pytest

import map2
from map2 import testing as t
from waiting import HOUR

# random mappings include destinations such as "^c" that map() warns about on purpose
pytestmark = pytest.mark.filterwarnings("ignore::UserWarning")

KEYS = ["a", "b", "q", "x", "left_shift", "right_shift", "left_ctrl", "left_meta", "capslock"]
SEEDS = range(40)


def random_input(rng, n=30):
    held, out = [], []
    for _ in range(n):
        r = rng.random()
        free = [k for k in KEYS if k not in held]
        if held and r < 0.35:
            k = held.pop(rng.randrange(len(held)))
            out.append(f"-{k}")
        elif held and r < 0.45:
            out.append(f"={rng.choice(held)}")
        elif free:
            k = rng.choice(free)
            held.append(k)
            out.append(f"+{k}")
    rng.shuffle(held)
    out += [f"-{k}" for k in held]
    return " ".join(out)


def check(out, context):
    down = set()
    for e in out:
        s = str(e)
        if s == "|" or e.type != 1:
            continue
        k = s[1:]
        if s[0] == "+":
            assert k not in down, f"double down {s} in {out} ({context})"
            down.add(k)
        elif s[0] == "-":
            assert k in down, f"stray up {s} in {out} ({context})"
            down.discard(k)
        elif s[0] == "=":
            assert k in down, f"stray repeat {s} in {out} ({context})"
    assert not down, f"stuck keys {sorted(down)} after {out} ({context})"


SOURCES = ["a", "^a", "+b", "#q", "!a", "capslock", "x", "{left_ctrl}b"]
TARGETS = ["b", "x", "^c", "{left_ctrl}", "hi", "q", "+a", "{left_shift}"]


def mapper(rng):
    m = map2.Mapper()
    for _ in range(rng.randint(1, 4)):
        src, dst = rng.choice(SOURCES), rng.choice(TARGETS)
        if rng.random() < 0.3:
            m.map_key(src if src.startswith("{") or len(src) <= 2 else src, rng.choice(["b", "left_ctrl", "x"]))
        elif rng.random() < 0.15:
            m.map(src, lambda key, state, _r=rng.choice([None, True, "z"]): _r)
        else:
            m.map(src, dst)
    return m


def modifier_mapper(rng):
    m = map2.ModifierMapper(rng.choice(["capslock", "q"]))
    for _ in range(rng.randint(1, 3)):
        m.map(rng.choice(["a", "b", "x", "#q"]), rng.choice(TARGETS))
    return m


def chord_mapper(rng):
    c = map2.ChordMapper()
    c.map(["a", "b"], rng.choice(["x", "hi", "^c"]))
    if rng.random() < 0.5:
        c.map(["q", "x"], "b")
    return c


def text_mapper(rng):
    tm = map2.TextMapper()
    tm.map("ab", rng.choice(["x", "hi"]))
    return tm


FACTORIES = {"mapper": mapper, "modifier": modifier_mapper, "chord": chord_mapper, "text": text_mapper}


def run(nodes, inp):
    r, w = map2.Reader(), map2.Writer()
    map2.link([r, *nodes, w])
    t.push(r, inp)
    t.settle()
    t.run_timers()
    return t.drain(w)


@pytest.mark.parametrize("seed", SEEDS)
@pytest.mark.parametrize("kind", list(FACTORIES))
def test_single_node_invariants(kind, seed):
    rng = random.Random(f"{kind}-{seed}")
    node = FACTORIES[kind](rng)
    inp = random_input(rng)
    check(run([node], inp), f"{kind} seed={seed} input={inp!r}")


@pytest.mark.parametrize("seed", SEEDS)
def test_chain_invariants(seed):
    rng = random.Random(f"chain-{seed}")
    kinds = [rng.choice(list(FACTORIES)) for _ in range(2)]
    nodes = [FACTORIES[k](rng) for k in kinds]
    inp = random_input(rng)
    check(run(nodes, inp), f"chain {kinds} seed={seed} input={inp!r}")


@pytest.mark.parametrize("seed", range(10))
@pytest.mark.parametrize("kind", ["mapper", "modifier_noop", "chord_noop", "text_noop"])
def test_unmapped_transparency(kind, seed):
    rng = random.Random(f"transparent-{kind}-{seed}")
    node = {
        "mapper": map2.Mapper,
        "modifier_noop": lambda: map2.ModifierMapper("tab"),
        "chord_noop": map2.ChordMapper,
        "text_noop": map2.TextMapper,
    }[kind]()
    inp = random_input(rng).replace("=", "+").split()
    # repeats of held keys are fine too, but keep a simple, valid sequence
    held, seq = set(), []
    for item in inp:
        k = item[1:]
        if item[0] == "+" and k not in held:
            held.add(k)
            seq.append(item)
        elif item[0] == "-" and k in held:
            held.discard(k)
            seq.append(item)
    spec = " ".join(seq)
    assert run([node], spec) == spec


@pytest.mark.parametrize("seed", range(20))
def test_reset_releases_everything_and_is_idempotent(seed):
    rng = random.Random(f"reset-{seed}")
    m = mapper(rng)
    r, w = map2.Reader(), map2.Writer()
    map2.link([r, m, w])
    inp = random_input(rng).split()
    inp = " ".join(i for i in inp[: len(inp) // 2])  # stop with keys still held
    t.push(r, inp)
    t.settle()
    out = t.drain(w)
    m.reset(timeout=HOUR)
    t.settle()
    out += t.drain(w)
    check(out, f"reset seed={seed} input={inp!r}")
    m.reset(timeout=HOUR)
    t.settle()
    assert t.drain(w) == ""


@pytest.mark.parametrize("seed", SEEDS)
def test_nodes_are_like_new_once_everything_is_released(seed):
    """Whatever was typed, reset or timed out before, nodes then do the same as new ones with the same mappings."""
    map2.default(options="ctrl:nocaps")  # Caps Lock isn't a state of the nodes

    def build():
        rng = random.Random(f"like-new-{seed}")
        chain = [map2.Reader(), *(FACTORIES[rng.choice(list(FACTORIES))](rng) for _ in range(2)), map2.Writer()]
        map2.link(chain)
        return chain, rng

    def type_(chain, keys):
        t.push(chain[0], keys)
        t.settle()
        t.advance(20)

    used, rng = build()
    inp = random_input(rng).split()
    for i in range(0, len(inp), 5):
        type_(used, " ".join(inp[i : i + 5]))
        if rng.random() < 0.2:
            rng.choice([used[1].reset, used[2].reset, used[1].release_all, used[2].release_all])(timeout=HOUR)
    t.run_timers()
    check(t.drain(used[-1]), f"like new seed={seed} input={inp!r}")

    keys = "esc " + random_input(rng)  # esc: no hotstring starts before it
    results = []
    for chain in used, build()[0]:
        type_(chain, keys)
        t.run_timers()
        results.append(t.drain(chain[-1]))
    assert results[0] == results[1], f"seed={seed} input={inp!r} then {keys!r}"


@pytest.mark.parametrize("seed", SEEDS)
def test_nodes_replaced_while_typing(seed):
    """The replaced nodes are freed at once, some of them before they handled the releases for the removed link."""
    rng = random.Random(f"replace-{seed}")
    make = lambda: FACTORIES[rng.choice(list(FACTORIES))](rng)
    kbd = t.add_device("Fake Keyboard")
    chain = [map2.Reader(filter=kbd.path), make(), make(), map2.Writer()]
    map2.link(chain)
    t.settle()
    inp = random_input(rng)
    for event in inp.split():
        kbd.write(event)
        if rng.random() < 0.5:
            t.settle()
        if rng.random() < 0.2:
            i = rng.choice([1, 2])
            chain[i - 1].unlink_to(chain[i])
            chain[i] = make()
            map2.link(chain[i - 1 : i + 2])
    t.settle()
    t.run_timers()
    check(t.drain(chain[-1]), f"replace seed={seed} input={inp!r}")
    assert all(not node.pressed_keys and not node.output_keys for node in chain[1:3])
