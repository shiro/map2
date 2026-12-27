//! Event-path latency benchmark (Rust side, no Python involved). Ignored by default; run with
//!
//! ```text
//! cargo test --release --no-default-features --lib node::bench -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Graph: `send_from` (what a Reader's device task does per event) -> 0..3 Mapper node tasks -> a sink standing in
//! for the Writer's queue. The sink timestamps arrivals; the sending thread spins on an atomic counter, so the
//! numbers contain no wake-up latency on the measuring side. Every key event is followed by a SYN_REPORT like a real
//! keyboard frame; the next event is sent once the SYN arrived. Latency = send of the key event -> its arrival at the
//! sink.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use evdev_rs::enums::{EV_SYN, EventCode};
use pyo3::prelude::*;
use uuid::Uuid;

use super::engine::{KeyEngine, ModifierScope};
use super::mapper::{MapperCore, MapperLink};
use super::mapping_functions::{Destination, insert_mapping};
use super::routing::{LinkDst, LinkSrc};
use super::shell::spawn_task;
use super::state::SourceId;
use crate::event::InputEvent;
use crate::node_util::lock;
use crate::xkb::XKBTransformer;
use crate::*;

struct Sink {
    id: Uuid,
    base: Instant,
    count: AtomicU64,
    last_key_ns: AtomicU64,
}

impl LinkDst for Sink {
    fn id(&self) -> &Uuid {
        &self.id
    }
    fn link_from(&self, _node: Arc<dyn LinkSrc>) -> anyhow::Result<()> {
        Ok(())
    }
    fn unlink_from(&self, _id: &Uuid) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn send(&self, ev: InputEvent) -> anyhow::Result<()> {
        let InputEvent::Raw(ev) = ev;
        if matches!(ev.event_code, EventCode::EV_KEY(_)) {
            self.last_key_ns.store(self.base.elapsed().as_nanos() as u64, Ordering::SeqCst);
        }
        self.count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn py_object(&self) -> Arc<PyObject> {
        unreachable!()
    }
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        vec![]
    }
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        vec![]
    }
}

const LETTERS: &str = "qwertyuiopasdfghjklzxcvbnm";

#[derive(Clone, Copy, PartialEq)]
enum Letters {
    /// the letters are unmapped (passthrough)
    Unmapped,
    /// every letter is remapped to another letter
    Remapped,
    /// every letter is mapped to `lambda key, state: True`
    Callback,
    /// unmapped, with `map_fallback(lambda key, state: True)`
    Fallback,
}

fn py_true_callback() -> Arc<super::callback::Callback> {
    Python::with_gil(|py| {
        let f = py.eval(c"lambda key, state: True", None, None).unwrap();
        super::callback::Callback::new(&f).unwrap()
    })
}

fn mapper(t: &Arc<XKBTransformer>, maps: &[(&str, &str)], letters: Letters) -> Arc<MapperLink> {
    let (link, rx) = MapperLink::new("bench".into(), t.clone(), |py, _| Ok(py.None()));
    for (src, dst) in maps {
        let src = parse_key_action_with_mods(src, Some(t)).unwrap();
        let dst = parse_key_sequence(dst, Some(t)).unwrap();
        insert_mapping(&mut lock(&link.table).mappings, src, Destination::Seq(dst)).unwrap();
    }
    match letters {
        Letters::Callback => {
            let cb = py_true_callback();
            for c in LETTERS.chars() {
                let src = parse_key_action_with_mods(&c.to_string(), Some(t)).unwrap();
                insert_mapping(&mut lock(&link.table).mappings, src, Destination::Callback(cb.clone())).unwrap();
            }
        }
        Letters::Fallback => lock(&link.table).fallback_handler = Some(py_true_callback()),
        _ => {}
    }
    spawn_task(&link, rx, MapperCore { engine: KeyEngine::new(true, ModifierScope::Shared) });
    link
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn run(label: &str, n_mappers: usize, kind: Letters, n: usize) {
    let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
    let config: Vec<(&str, &str)> =
        vec![("capslock", "{leftctrl}"), ("^h", "{left}"), ("^l", "{right}"), ("!x", "hello"), ("f13", "")];
    let letters: Vec<String> = LETTERS.chars().map(|c| c.to_string()).collect();
    let rotated: Vec<String> = LETTERS.chars().cycle().skip(1).take(26).map(|c| c.to_string()).collect();
    let mut maps = config.clone();
    if kind == Letters::Remapped {
        maps.extend(letters.iter().zip(&rotated).map(|(a, b)| (a.as_str(), b.as_str())));
    }
    maps.retain(|(_, d)| !d.is_empty());

    let sink = Arc::new(Sink {
        id: Uuid::new_v4(),
        base: Instant::now(),
        count: AtomicU64::new(0),
        last_key_ns: AtomicU64::new(0),
    });
    let mut nodes: Vec<Arc<MapperLink>> = (0..n_mappers).map(|_| mapper(&t, &maps, kind)).collect();
    let first: Arc<dyn LinkDst> = match nodes.first() {
        Some(n) => n.clone(),
        None => sink.clone(),
    };
    for i in 0..nodes.len() {
        let next: Arc<dyn LinkDst> = if i + 1 < nodes.len() { nodes[i + 1].clone() } else { sink.clone() };
        super::routing::connect(&(nodes[i].clone() as Arc<dyn LinkSrc>), &next).unwrap();
    }
    // stands for the device
    let source: Arc<dyn LinkSrc> = mapper(&t, &[], kind);
    super::routing::connect(&source, &first).unwrap();

    let keys: Vec<Key> = LETTERS.chars().map(|c| crate::key_defs::key_from_name(&c.to_string()).unwrap()).collect();
    let syn = EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0);
    let src = SourceId(SourceId::FIRST_DEVICE + 100);
    let origin = super::routing::Origin::Device { link: *source.id(), source: src };
    let mut expected = 0u64;
    let mut lat = Vec::with_capacity(n);
    let warmup = 500;
    for i in 0..(n + warmup) {
        let key = keys[(i / 2) % keys.len()];
        let ev = key.to_input_ev(if i % 2 == 0 { 1 } else { 0 });
        let t0 = sink.base.elapsed().as_nanos() as u64;
        first.send_from(InputEvent::Raw(ev), src, origin, 0).unwrap();
        first.send_from(InputEvent::Raw(syn.clone()), src, origin, 0).unwrap();
        expected += 2;
        let deadline = Instant::now() + Duration::from_secs(2);
        while sink.count.load(Ordering::SeqCst) < expected {
            std::hint::spin_loop();
            assert!(Instant::now() < deadline, "{label}: event lost");
        }
        if i >= warmup {
            lat.push((sink.last_key_ns.load(Ordering::SeqCst) - t0) as f64 / 1000.0);
        }
    }
    // throughput: the whole stream at once
    let t0 = Instant::now();
    for i in 0..n {
        let key = keys[(i / 2) % keys.len()];
        first.send_from(InputEvent::Raw(key.to_input_ev(if i % 2 == 0 { 1 } else { 0 })), src, origin, 0).unwrap();
        first.send_from(InputEvent::Raw(syn.clone()), src, origin, 0).unwrap();
    }
    expected += 2 * n as u64;
    while sink.count.load(Ordering::SeqCst) < expected {
        std::hint::spin_loop();
    }
    let eps = n as f64 / t0.elapsed().as_secs_f64();

    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "BENCH {label:12} p50 {:7.2} us  p90 {:7.2} us  p99 {:7.2} us  max {:8.1} us  {:9.0} events/s",
        percentile(&lat, 0.5),
        percentile(&lat, 0.9),
        percentile(&lat, 0.99),
        lat.last().unwrap(),
        eps
    );
    nodes.clear();
}

/// Discards events (the CPU bench measures the node's own work).
struct NullSink(Uuid, AtomicU64);

impl LinkDst for NullSink {
    fn id(&self) -> &Uuid {
        &self.0
    }
    fn link_from(&self, _node: Arc<dyn LinkSrc>) -> anyhow::Result<()> {
        Ok(())
    }
    fn unlink_from(&self, _id: &Uuid) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn send(&self, ev: InputEvent) -> anyhow::Result<()> {
        std::hint::black_box(ev);
        self.1.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn py_object(&self) -> Arc<PyObject> {
        unreachable!()
    }
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        vec![]
    }
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        vec![]
    }
}

/// Per-message CPU time of one Mapper, without queues or thread hand-offs: the bench feeds messages straight into
/// the node task's per-message code ([`super::shell::NodeRunner::process`]) on one thread. `seq`: every letter is
/// mapped to a two-key sequence. `fanout2`: two destinations. Reports the median ns/message of several repetitions.
fn run_cpu(label: &str, kind: Letters, seq_maps: bool, sinks: usize, n: usize) {
    let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
    let mut maps: Vec<(String, String)> = [("capslock", "{leftctrl}"), ("^h", "{left}"), ("^l", "{right}")]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let rotated: Vec<char> = LETTERS.chars().cycle().skip(1).take(26).collect();
    for (a, b) in LETTERS.chars().zip(&rotated) {
        match (kind, seq_maps) {
            (_, true) => maps.push((a.to_string(), format!("{b}{a}"))),
            (Letters::Remapped, _) => maps.push((a.to_string(), b.to_string())),
            _ => {}
        }
    }
    let maps: Vec<(&str, &str)> = maps.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();

    let (link, rx) = MapperLink::new("bench".into(), t.clone(), |py, _| Ok(py.None()));
    std::mem::forget(rx);
    for (src, dst) in &maps {
        let src = parse_key_action_with_mods(src, Some(&t)).unwrap();
        let dst = parse_key_sequence(dst, Some(&t)).unwrap();
        insert_mapping(&mut lock(&link.table).mappings, src, Destination::Seq(dst)).unwrap();
    }
    match kind {
        Letters::Callback => {
            let cb = py_true_callback();
            for c in LETTERS.chars() {
                let src = parse_key_action_with_mods(&c.to_string(), Some(&t)).unwrap();
                insert_mapping(&mut lock(&link.table).mappings, src, Destination::Callback(cb.clone())).unwrap();
            }
        }
        Letters::Fallback => lock(&link.table).fallback_handler = Some(py_true_callback()),
        _ => {}
    }
    let sinks: Vec<Arc<NullSink>> = (0..sinks).map(|_| Arc::new(NullSink(Uuid::new_v4(), AtomicU64::new(0)))).collect();
    for s in &sinks {
        link.link_to(s.clone()).unwrap();
    }
    let mut runner = super::shell::NodeRunner::new(MapperCore { engine: KeyEngine::new(true, ModifierScope::Shared) });
    let keys: Vec<Key> = LETTERS.chars().map(|c| crate::key_defs::key_from_name(&c.to_string()).unwrap()).collect();
    let syn = EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0);
    let src = SourceId(SourceId::FIRST_DEVICE + 100);
    // a multi-thread runtime so callbacks take the same path (block_in_place) as in the node task
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let mut reps = vec![];
    rt.block_on(async {
        for rep in 0..8 {
            let t0 = Instant::now();
            for i in 0..n {
                let ev = keys[(i / 2) % keys.len()].to_input_ev(if i % 2 == 0 { 1 } else { 0 });
                runner.process(&link, super::state::NodeMsg::Event(InputEvent::Raw(ev), src), 0).await;
                runner.process(&link, super::state::NodeMsg::Event(InputEvent::Raw(syn.clone()), src), 0).await;
            }
            if rep > 0 {
                reps.push(t0.elapsed().as_nanos() as f64 / (2 * n) as f64);
            }
        }
    });
    assert!(sinks.iter().all(|s| s.1.load(Ordering::Relaxed) >= 16 * n as u64));
    reps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    // what one snapshot rebuild costs with a key held (the node rebuilds it after every key event)
    rt.block_on(runner.process(&link, super::state::NodeMsg::Event(InputEvent::Raw(keys[0].to_input_ev(1)), src), 0));
    let t0 = Instant::now();
    for i in 0..n {
        std::hint::black_box(super::shell::NodeCore::snapshot(&runner.core, i as u64));
    }
    let snap = t0.elapsed().as_nanos() as f64 / n as f64;
    println!("BENCH {label:12} cpu {:8.1} ns/msg  (snapshot build {snap:6.1} ns)", percentile(&reps, 0.5));
}

/// What finding the actions of one key press costs ([`super::engine::lookup_plan`]): letters mapped to two-key
/// sequences, with no modifier and with ctrl held (two candidate patterns).
fn run_lookup(n: usize) {
    let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
    let mut mappings = super::mapping_functions::Mappings::default();
    for c in LETTERS.chars() {
        let src = parse_key_action_with_mods(&c.to_string(), Some(&t)).unwrap();
        let dst = parse_key_sequence(&format!("{c}{c}"), Some(&t)).unwrap();
        insert_mapping(&mut mappings, src, Destination::Seq(dst)).unwrap();
    }
    let keys: Vec<Key> = LETTERS.chars().map(|c| crate::key_defs::key_from_name(&c.to_string()).unwrap()).collect();
    let ctrl = crate::modifier::ModifierSet::single(crate::modifier::Modifier::LeftCtrl);
    for (label, held) in [("lookup", crate::modifier::ModifierSet::EMPTY), ("lookup-ctrl", ctrl)] {
        let mut reps = vec![];
        for _ in 0..7 {
            let t0 = Instant::now();
            for i in 0..n {
                std::hint::black_box(super::engine::lookup_plan(&mappings, keys[i % keys.len()], held));
            }
            reps.push(t0.elapsed().as_nanos() as f64 / n as f64);
        }
        reps.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("BENCH {label:12} cpu {:8.1} ns/press", percentile(&reps, 0.5));
    }
}

#[test]
#[ignore]
fn node_cpu() {
    pyo3::prepare_freethreaded_python();
    let n = std::env::var("MAP2_BENCH_EVENTS").ok().and_then(|s| s.parse().ok()).unwrap_or(20000);
    run_cpu("cpu-unmapped", Letters::Unmapped, false, 1, n);
    run_cpu("cpu-remapped", Letters::Remapped, false, 1, n);
    run_cpu("cpu-seq", Letters::Unmapped, true, 1, n);
    run_cpu("cpu-fanout2", Letters::Unmapped, false, 2, n);
    run_cpu("cpu-callback", Letters::Callback, false, 1, n / 4);
    run_lookup(n * 10);
}

#[test]
#[ignore]
fn event_path_latency() {
    // the interpreter is initialized with the GIL released (like a map2 script idling in map2.wait())
    pyo3::prepare_freethreaded_python();
    let n = std::env::var("MAP2_BENCH_EVENTS").ok().and_then(|s| s.parse().ok()).unwrap_or(20000);
    run("direct", 0, Letters::Unmapped, n);
    run("mapper1", 1, Letters::Unmapped, n);
    run("mapper1-all", 1, Letters::Remapped, n);
    run("mapper3", 3, Letters::Unmapped, n);
    run("mapper3-all", 3, Letters::Remapped, n);
    run("callback", 1, Letters::Callback, n / 4);
    run("fallback", 1, Letters::Fallback, n / 4);
}
