# Event-path benchmarks

map2 sits between the keyboard and the desktop, so what matters most is the latency each node adds to a
key event (and its jitter), then throughput. Two benchmarks measure it; neither opens or creates devices.

## Rust: `src/node/bench.rs` (precise, no harness overhead)

### Latency and throughput: `node::bench::event_path_latency`

An ignored test. It sends events straight into 0..3 Mapper node tasks, the way a Reader's device task
does, and spin-waits on a sink that stands in for the Writer's queue. Each key event is followed by a
SYN_REPORT, like a keyboard frame, and the next event is sent once the SYN has arrived. Latency is the
time from sending the key event to its arrival at the sink. Throughput comes from sending the whole
stream at once. The `callback`/`fallback` variants map every letter to `lambda key, state: True`
(or use it as `map_fallback`) through an embedded interpreter whose main thread doesn't hold the GIL,
like a script idling in `map2.wait()`.

```sh
nix-shell shell.nix   # or any env with the Rust toolchain and python3 dev files
cargo test --release --no-default-features --lib node::bench::event_path -- --ignored --nocapture --test-threads 1
# MAP2_BENCH_EVENTS=20000 (default) sets the stream length
```

Variants: `direct` (no node, the floor), `mapper1`/`mapper3` (1 or 3 Mappers with a small config the
typed letters don't hit), `-all` (every letter is also remapped to another letter), `callback`, `fallback`.

### Per-message CPU time: `node::bench::node_cpu`

The latency bench is dominated by channel hops and wake-ups, so savings of a few hundred nanoseconds
inside a node vanish in its noise. `node_cpu` feeds the same key + SYN_REPORT frames straight into the
node task's per-message code (`NodeRunner::process`: handle, flush the output, publish the state) on one
thread, with no queue in between, and prints the median ns/message of 7 repetitions plus the cost of one
state snapshot rebuild with a key held. It also times `lookup_plan` (the mapping lookup on each press).

```sh
cargo test --release --no-default-features --lib node::bench::node_cpu -- --ignored --nocapture --test-threads 1
```

Variants: `cpu-unmapped`, `cpu-remapped` (letters remapped to letters), `cpu-seq` (letters mapped to
two-key sequences), `cpu-fanout2` (two destinations), `cpu-callback`; `lookup`/`lookup-ctrl` (ns per
press, no modifier / ctrl held).

To compare two commits, build each one's test binary (`cargo test --release --no-default-features --lib
--no-run` prints its path) or use a second worktree with its own `CARGO_TARGET_DIR`, and run them
alternately; on a shared machine take medians over several rounds.

## Python: `bench/event_path.py` (end to end, through map2.testing)

Fake keyboard → `Reader` → 0..3 nodes → `Writer` inside `map2.testing.session()`. Variants:
`passthrough` (no node), `remap1`, `remap3`, `callback`, `callback_seq` (the callback returns a
sequence), `fallback`, `chord` (ChordMapper, the typed keys aren't chord keys), `text` (TextMapper),
`mixed3` (Mapper → TextMapper → Mapper).

- **latency**: one event at a time, `FakeDevice.write("+q")` → `testing.settle()`. Each sample includes the
  harness: the Python call, notation conversion, the fake device's channel, in-flight token bookkeeping and
  the condvar wake-up in `settle()`; `passthrough` measures that floor (about 9-10 µs here). For variants
  without callbacks the floor and machine noise dominate, so use the Rust bench for those. Callback
  latency here also includes handing the GIL from the main thread (waiting in `settle()`) to the node.
- **throughput**: the whole typing stream written at once, then a single `settle()`.

```sh
# build a release extension and lay it out like the wheel (as test.sh does for the debug build)
cargo build --release --lib
mkdir -p /tmp/map2-bench && cp -r python/map2 /tmp/map2-bench/ && cp target/release/libmap2.so /tmp/map2-bench/map2/map2.so
PYTHONPATH=/tmp/map2-bench python bench/event_path.py --events 2000 --rounds 5 [--only callback,remap1] [--json out.json]
```

Variants run interleaved in every round, and the table shows medians over the rounds.

## Results

Machine: 4 cores, shared (noisy); CPython 3.13, abi3 build. "Before" is the commit that added the
benchmarks on the 3.0 code (no optimizations), "after" is the head of the series below. Rust numbers are
medians of 3 runs of each side, Python numbers of 3 runs × 3 rounds, sides interleaved.

### Rust latency bench (µs, events/s)

| variant     | p50 before | p50 after | p99 before | p99 after | events/s before | events/s after |
|-------------|-----------:|----------:|-----------:|----------:|----------------:|---------------:|
| mapper1     | 0.86       | 0.92      | 2.50       | 2.21      | 699k            | 1134k          |
| mapper1-all | 0.99       | 1.02      | 2.26       | 2.36      | 626k            | 1141k          |
| mapper3     | 5.00       | 3.08      | 9.49       | 7.36      | 422k            | 751k           |
| mapper3-all | 5.35       | 3.38      | 11.03      | 8.00      | 402k            | 728k           |
| callback    | 20.00      | **9.01**  | 46.2       | 30.7      | 39k             | **93k**        |
| fallback    | 20.82      | **9.28**  | 51.3       | 30.0      | 41k             | **95k**        |

### CPU per message (`node_cpu`, ns; snapshot = one rebuild with a key held)

`node_cpu` needs `NodeRunner`, so "before" here is the commit that added it (after the callback and
snapshot-skip changes).

| variant      | ns/msg before | ns/msg after | snapshot before | snapshot after |
|--------------|--------------:|-------------:|----------------:|---------------:|
| cpu-unmapped | 362           | 262          | 109             | 69             |
| cpu-remapped | 426           | 293          | 194             | 71             |
| cpu-seq      | 487           | 325          | 176             | 47             |
| cpu-fanout2  | 379           | 243          | 107             | 67             |
| cpu-callback | 774           | 564          | 193             | 67             |
| lookup       | 255 ns/press  | 118 ns/press |                 |                |
| lookup-ctrl  | 498 ns/press  | 261 ns/press |                 |                |

### Python bench (2000 events)

| variant      | p50 before | p50 after | events/s before | events/s after |
|--------------|-----------:|----------:|----------------:|---------------:|
| passthrough  | 9.8        | 9.2       | 1.89M           | 1.66M          |
| remap1       | 11.8       | 10.8      | 536k            | 679k           |
| remap3       | 16.9       | 15.9      | 317k            | 455k           |
| callback     | 36.5       | 36.7      | 41k             | **75k**        |
| callback_seq | 36.7       | 39.6      | 38k             | **68k**        |
| fallback     | 34.5       | 36.6      | 40k             | **76k**        |
| chord        | 11.0       | 10.7      | 646k            | 809k           |
| text         | 11.6       | 10.3      | 666k            | 876k           |
| mixed3       | 16.9       | 15.5      | 319k            | 431k           |

`passthrough` contains no node and moves with the machine's noise. Callback latency through the Python
harness doesn't improve: it is dominated by the GIL hand-off from the main thread, which the Rust bench
(main thread idle, like `map2.wait()`) doesn't have.

## What changed and why

1. **Callbacks ran via `spawn_blocking`** (two thread hand-offs per call). They now run in place with
   `tokio::task::block_in_place`: tokio moves the worker's other tasks away first, so a blocking callback
   still doesn't stall other nodes, and the no-wait rule holds as before (workers are map2 threads).
2. **Each node rebuilt and published its `state()` snapshot after every message.** Half of the messages
   are SYN_REPORTs that are only forwarded. Snapshots are now rebuilt only for messages that can change
   the state (keys, virtual keys and modifiers, control messages, Mapper axis events). `NodeState.seq`
   still counts every message: it is a separate atomic, paired consistently with the snapshot.
3. **Output flushing** read the links under a mutex into a new Vec and took the emitter's buffer by
   value. Links are now an `ArcSwap`'d list and the buffer is drained in place. This is within noise in
   these single-destination benches.
4. **Mapping lookup** cloned sequence actions and built three Vecs of candidate patterns per press. Plans
   share actions through an `Arc<[..]>` and candidates come from fixed-size arrays.
5. **Snapshots** sorted, grouped and formatted keys and triggers on every rebuild; they now store raw
   pairs and format when `state()` is read.
6. **Callback bookkeeping** formatted the panic description and copied strings on every call.
7. **Hashing**: the per-key maps use a small FxHash-style hasher instead of SipHash.

Not included: caching a Python thread state per runtime thread (saves ~10 µs per callback) needs
CPython API outside the stable ABI, so it isn't usable with abi3 wheels; see the
`future/perf-thread-state` branch.
