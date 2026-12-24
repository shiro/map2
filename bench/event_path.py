"""Event-path benchmark for map2 (in-memory testing backends, no devices are opened or created).

Graph: fake keyboard -> Reader -> 0..3 nodes -> Writer, inside ``map2.testing.session()``.

For every variant two numbers are measured:

- **latency**: one key event at a time (``FakeDevice.write("+q")`` -> ``settle()``), wall time per event. The
  device emits the event plus its SYN_REPORT, so that is two messages through every node. Each sample includes
  the harness cost (Python call, notation parsing, in-flight token bookkeeping, the condvar wake-up of
  ``settle()``); the ``passthrough`` variant (Reader -> Writer, no mapper) measures that floor, so
  ``variant - passthrough`` is the cost the nodes add.
- **throughput**: a whole typing stream written at once, then one ``settle()``; key events per second.

Usage (needs a built extension on PYTHONPATH, see bench/README.md)::

    python bench/event_path.py [--events 2000] [--rounds 5] [--only remap1,callback] [--json out.json]
"""

from __future__ import annotations

import argparse
import gc
import json
import statistics
import sys
import time

import map2
from map2 import testing as t

LETTERS = "qwertyuiopasdfghjklzxcvbnm"


def build(variant: str, kbd):
    """Returns (reader, writer, keep-alive list) for a variant."""
    r = map2.Reader(filter=kbd.path)
    w = map2.Writer()
    nodes: list = []
    if variant == "passthrough":
        pass
    elif variant.startswith("remap"):
        n = int(variant[len("remap") :])
        for i in range(n):
            m = map2.Mapper()
            # a realistic small config: a few holds, a modded remap, a sequence, a nop
            m.map("capslock", "{leftctrl}")
            m.map("^h", "{left}")
            m.map("^l", "{right}")
            m.map("!x", "hello")
            m.nop("f13")
            m.map("y", "y")  # touched by the stream
            nodes.append(m)
    elif variant == "callback":
        m = map2.Mapper()
        for ch in LETTERS:
            m.map(ch, lambda key, state: True)
        nodes.append(m)
    elif variant == "callback_seq":
        m = map2.Mapper()
        for ch in LETTERS:
            m.map(ch, lambda key, state: "{" + key + " " + state + "}" if state != "repeat" else None)
        nodes.append(m)
    elif variant == "fallback":
        m = map2.Mapper()
        m.map("capslock", "{leftctrl}")
        m.map_fallback(lambda key, state: True)
        nodes.append(m)
    elif variant == "chord":
        c = map2.ChordMapper()
        c.map(["f1", "f2"], "x")  # chords on keys the stream doesn't use: typing passes straight through
        c.map(["f3", "f4"], "y")
        nodes.append(c)
    elif variant == "text":
        tm = map2.TextMapper()
        tm.map("hello", "bye")
        tm.map("btw", "by the way")
        nodes.append(tm)
    elif variant == "mixed3":
        m = map2.Mapper()
        m.map("capslock", "{leftctrl}")
        m.map("^h", "{left}")
        tm = map2.TextMapper()
        tm.map("hello", "bye")
        m2 = map2.Mapper()
        m2.map("f13", "x")
        nodes += [m, tm, m2]
    else:
        raise SystemExit(f"unknown variant {variant}")
    map2.link([r, *nodes, w])
    return r, w, nodes


VARIANTS = ["passthrough", "remap1", "remap3", "callback", "callback_seq", "fallback", "chord", "text", "mixed3"]


def pct(xs: list[float], p: float) -> float:
    xs = sorted(xs)
    k = (len(xs) - 1) * p
    lo, hi = int(k), min(int(k) + 1, len(xs) - 1)
    return xs[lo] + (xs[hi] - xs[lo]) * (k - lo)


def stream(n_keys: int) -> list[str]:
    """Tap stream (down/up alternating) over the letters, n_keys key events."""
    out = []
    i = 0
    while len(out) < n_keys:
        ch = LETTERS[i % len(LETTERS)]
        out += [f"+{ch}", f"-{ch}"]
        i += 1
    return out[:n_keys]


def run_variant(variant: str, n_events: int) -> dict:
    with t.session(clock="virtual"):
        kbd = t.add_device("bench keyboard")
        r, w, nodes = build(variant, kbd)
        t.settle()
        items = [t.ev(s) for s in stream(n_events)]
        # warm-up
        for ev in items[:200]:
            kbd.write(ev)
        t.settle()
        t.drain(w)

        # latency: one event at a time
        lat = []
        gc.disable()
        try:
            for ev in items:
                t0 = time.perf_counter_ns()
                kbd.write(ev)
                t.settle()
                lat.append((time.perf_counter_ns() - t0) / 1000.0)
        finally:
            gc.enable()
        t.drain(w)

        # throughput: the whole stream at once
        big = t.ev(" ".join(stream(n_events)))
        t0 = time.perf_counter_ns()
        kbd.write(big)
        t.settle()
        dt = (time.perf_counter_ns() - t0) / 1e9
        out = t.drain(w)
        del r, nodes
    return {
        "p50": statistics.median(lat),
        "p90": pct(lat, 0.90),
        "p99": pct(lat, 0.99),
        "max": max(lat),
        "eps": n_events / dt,
        "out": len(out),
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--events", type=int, default=2000)
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--only", default="")
    ap.add_argument("--json", default="")
    a = ap.parse_args()
    variants = [v for v in a.only.split(",") if v] or VARIANTS
    results: dict[str, list[dict]] = {v: [] for v in variants}
    for _ in range(a.rounds):
        for v in variants:  # interleave variants so machine noise spreads evenly
            results[v].append(run_variant(v, a.events))
    summary = {}
    print(f"{'variant':14} {'p50 us':>8} {'p90 us':>8} {'p99 us':>8} {'max us':>9} {'events/s':>10}   (median of {a.rounds} rounds)")
    for v, rs in results.items():
        s = {k: statistics.median(r[k] for r in rs) for k in ("p50", "p90", "p99", "max", "eps")}
        summary[v] = s
        print(f"{v:14} {s['p50']:8.1f} {s['p90']:8.1f} {s['p99']:8.1f} {s['max']:9.0f} {s['eps']:10.0f}")
    if a.json:
        with open(a.json, "w") as f:
            json.dump({"summary": summary, "raw": results}, f, indent=1)
    return 0


if __name__ == "__main__":
    sys.exit(main())
