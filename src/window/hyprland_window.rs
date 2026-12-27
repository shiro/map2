//! Hyprland window backend: reads `activewindow>>` events from Hyprland's event socket
//! (`.socket2.sock`) on a dedicated thread, and asks the request socket (`.socket.sock`) for the
//! active window at start.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::python::*;
use crate::window::window_base::{
    ActiveWindowInfo, Stop, StopOnDrop, WindowBackend, WindowBackendHandle, WindowEventSink, run_connected,
};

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

fn connect() -> anyhow::Result<UnixStream> {
    let path =
        socket_path(".socket2.sock").ok_or_else(|| anyhow::anyhow!("event socket not found in {:?}", socket_dirs()))?;
    Ok(UnixStream::connect(path)?)
}

/// Reports the active window at the start and on every event until stopped. An error means the connection is lost.
fn run(mut stream: UnixStream, sink: &WindowEventSink, stop: &Stop) -> anyhow::Result<()> {
    match query_active_window() {
        Ok(info) => sink(info),
        Err(err) => crate::logging::warn(format!("could not query the active Hyprland window: {err}")),
    }
    let mut buffer = vec![];
    while !stop.stopped() {
        let mut fds = [
            libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stop.wake.raw(), events: libc::POLLIN, revents: 0 },
        ];
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if fds[0].revents == 0 {
            continue;
        }
        let mut chunk = [0; 4096];
        match stream.read(&mut chunk)? {
            0 => return Err(anyhow::anyhow!("Hyprland closed the event socket")),
            n => buffer.extend_from_slice(&chunk[..n]),
        }
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=end).collect();
            if let Some(info) = parse_event(String::from_utf8_lossy(&line[..end]).as_ref()) {
                sink(info);
            }
        }
    }
    Ok(())
}

impl WindowBackend for HyprlandBackend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let stream = connect().map_err(|err| {
            crate::error::backend_unavailable(format!("cannot connect to Hyprland for map2.Window: {err}"))
        })?;
        let stop = Stop::new()?;
        let guard = StopOnDrop(stop.clone());
        crate::user_code::spawn_map2_thread("map2-hyprland", move || {
            run_connected("Hyprland", &stop, &sink, stream, connect, |stream| run(stream, &sink, &stop))
        })
        .map_err(|err| PyRuntimeError::new_err(format!("failed to start Hyprland thread: {err}")))?;
        Ok(WindowBackendHandle::new(guard))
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
