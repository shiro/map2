//! Debug aid for hangs: the Rust stack of every thread of the process, without ptrace (gdb/py-spy may be blocked).
//!
//! Only active when the environment variable `MAP2_DEBUG_STACKS` is set (to anything) when map2 is imported:
//! a `SIGUSR2` handler is installed that captures the receiving thread's backtrace. `map2.map2._debug_dump_stacks()`
//! sends `SIGUSR2` to every thread, collects the backtraces and returns them as one string (thread id, name, frames).
//! Combine with `faulthandler.dump_traceback(all_threads=True)` for the Python side.
//!
//! The handler isn't async-signal-safe (it allocates): a thread interrupted inside the allocator could deadlock.
//! Good enough for diagnosing a hang that already happened; never enabled by default.

use std::backtrace::Backtrace;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pyo3::prelude::*;

const ENV: &str = "MAP2_DEBUG_STACKS";

static ENABLED: AtomicBool = AtomicBool::new(false);
static CAPTURED: Mutex<Vec<(i32, String, Backtrace)>> = Mutex::new(Vec::new());

extern "C" fn on_signal(_: libc::c_int) {
    let tid = unsafe { libc::gettid() };
    let name = std::thread::current().name().unwrap_or("?").to_string();
    // captured unresolved; symbols are resolved by the dumping thread
    let bt = Backtrace::force_capture();
    if let Ok(mut c) = CAPTURED.try_lock() {
        c.push((tid, name, bt));
    }
}

/// Installs the handler if `MAP2_DEBUG_STACKS` is set.
pub fn install() {
    if std::env::var_os(ENV).is_none() || ENABLED.swap(true, Ordering::SeqCst) {
        return;
    }
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGUSR2, &sa, std::ptr::null_mut());
    }
}

fn comm(tid: i32) -> String {
    std::fs::read_to_string(format!("/proc/self/task/{tid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn wchan(tid: i32) -> String {
    std::fs::read_to_string(format!("/proc/self/task/{tid}/wchan")).unwrap_or_default()
}

/// The Rust backtrace of every thread (see the module docs). Raises `RuntimeError` unless `MAP2_DEBUG_STACKS` was
/// set at import.
#[pyfunction]
pub fn _debug_dump_stacks(py: Python) -> PyResult<String> {
    if !ENABLED.load(Ordering::SeqCst) {
        return Err(pyo3::exceptions::PyRuntimeError::new_err(format!("set {ENV}=1 before importing map2")));
    }
    py.allow_threads(|| {
        CAPTURED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let me = unsafe { libc::gettid() };
        let tids: Vec<i32> = std::fs::read_dir("/proc/self/task")
            .map(|d| d.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok()).collect())
            .unwrap_or_default();
        let pid = unsafe { libc::getpid() };
        for &tid in &tids {
            if tid != me {
                unsafe { libc::syscall(libc::SYS_tgkill, pid, tid, libc::SIGUSR2) };
            }
        }
        // threads run the handler when they next get scheduled; blocked ones are woken by the signal
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && CAPTURED.lock().unwrap_or_else(|e| e.into_inner()).len() + 1 < tids.len() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let captured = std::mem::take(&mut *CAPTURED.lock().unwrap_or_else(|e| e.into_inner()));
        let mut out = String::new();
        for (tid, name, bt) in captured {
            out += &format!("--- thread {tid} {name} (comm {}, wchan {})\n", comm(tid), wchan(tid));
            // keep only frames of interest: drop the signal plumbing and std/backtrace internals at the top
            let text = bt.to_string();
            let mut skipping = true;
            for line in text.lines() {
                if skipping && line.contains("on_signal") {
                    skipping = false;
                    continue;
                }
                if !skipping {
                    out += line;
                    out.push('\n');
                }
            }
            if skipping {
                out += &text;
            }
        }
        let missing: Vec<i32> =
            tids.iter().copied().filter(|t| *t != me && !out.contains(&format!("thread {t} "))).collect();
        if !missing.is_empty() {
            out += &format!("(no backtrace from threads {missing:?})\n");
        }
        Ok(out)
    })
}
