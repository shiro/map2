//! Hyprland window backend: reads `activewindow>>` events from Hyprland's event socket
//! (`.socket2.sock`) on a dedicated thread, and asks the request socket (`.socket.sock`) for the
//! active window at start.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::python::*;
use crate::window::window_base::{ActiveWindowInfo, WindowBackend, WindowBackendHandle, WindowEventSink};

pub struct HyprlandBackend;

/// Candidate directories of the Hyprland instance (newer versions use `$XDG_RUNTIME_DIR/hypr`,
/// older ones `/tmp/hypr`).
fn socket_dirs() -> Vec<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    vec![crate::platform::runtime_dir().join("hypr").join(&sig), PathBuf::from("/tmp/hypr").join(&sig)]
}

fn socket_path(name: &str) -> Option<PathBuf> {
    socket_dirs().into_iter().map(|d| d.join(name)).find(|p| p.exists())
}

/// `activewindow>>CLASS,TITLE` (the title may contain commas; both empty: no window).
pub(crate) fn parse_event(line: &str) -> Option<Option<ActiveWindowInfo>> {
    let payload = line.strip_prefix("activewindow>>")?;
    let (class, title) = payload.split_once(',').unwrap_or((payload, ""));
    if class.is_empty() && title.is_empty() {
        return Some(None);
    }
    Some(Some(ActiveWindowInfo { class: class.to_string(), instance: String::new(), title: title.to_string() }))
}

/// The active window via the request socket (`j/activewindow`).
fn query_active_window() -> anyhow::Result<Option<ActiveWindowInfo>> {
    let path = socket_path(".socket.sock").ok_or_else(|| anyhow::anyhow!("Hyprland request socket not found"))?;
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(b"j/activewindow")?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    let json: serde_json::Value = serde_json::from_str(&reply)?;
    let class = json.get("class").and_then(|v| v.as_str()).unwrap_or_default();
    let title = json.get("title").and_then(|v| v.as_str()).unwrap_or_default();
    if class.is_empty() && title.is_empty() {
        return Ok(None);
    }
    Ok(Some(ActiveWindowInfo { class: class.to_string(), instance: String::new(), title: title.to_string() }))
}

struct Stop {
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<UnixStream>>>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // unblocks the reader thread's read()
        if let Some(s) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl WindowBackend for HyprlandBackend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let connect = || -> std::io::Result<UnixStream> {
            let path = socket_path(".socket2.sock").ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("event socket not found in {:?}", socket_dirs()),
                )
            })?;
            UnixStream::connect(path)
        };
        let first = connect().map_err(|err| {
            crate::error::backend_unavailable(format!("cannot connect to Hyprland for map2.Window: {err}"))
        })?;

        let stop = Arc::new(AtomicBool::new(false));
        let current: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(first.try_clone().ok()));
        let (thread_stop, thread_current) = (stop.clone(), current.clone());

        std::thread::Builder::new()
            .name("map2-hyprland".into())
            .spawn(move || {
                match query_active_window() {
                    Ok(info) => sink(info),
                    Err(err) => crate::logging::warn(format!("could not query the active Hyprland window: {err}")),
                }
                let mut stream = Some(first);
                let mut backoff = Duration::from_millis(100);
                while !thread_stop.load(Ordering::SeqCst) {
                    let s = match stream.take() {
                        Some(s) => s,
                        None => match connect() {
                            Ok(s) => {
                                *thread_current.lock().unwrap_or_else(|e| e.into_inner()) = s.try_clone().ok();
                                backoff = Duration::from_millis(100);
                                s
                            }
                            Err(_) => {
                                std::thread::sleep(backoff);
                                backoff = (backoff * 2).min(Duration::from_secs(5));
                                continue;
                            }
                        },
                    };
                    if thread_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    for line in BufReader::new(s).lines() {
                        let Ok(line) = line else { break };
                        if let Some(info) = parse_event(&line) {
                            sink(info);
                        }
                    }
                }
            })
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start Hyprland thread: {err}")))?;

        Ok(WindowBackendHandle::new(Stop { stop, stream: current }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_activewindow_events() {
        assert_eq!(parse_event("workspace>>2"), None);
        assert_eq!(parse_event("activewindow>>,"), Some(None));
        let info = parse_event("activewindow>>firefox,Hello, world - Firefox").unwrap().unwrap();
        assert_eq!(info.class, "firefox");
        assert_eq!(info.title, "Hello, world - Firefox");
    }
}
