//! X11 window backend: watches `_NET_ACTIVE_WINDOW` on the root window, on a dedicated thread
//! with one reused connection.

use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GetPropertyReply, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::platform::EventFd;
use crate::python::*;
use crate::window::window_base::{ActiveWindowInfo, WindowBackend, WindowBackendHandle, WindowEventSink};

pub struct X11Backend;

#[allow(non_snake_case)]
struct Atoms {
    NET_ACTIVE_WINDOW: Atom,
    NET_WM_NAME: Atom,
    UTF8_STRING: Atom,
}

struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

fn intern(conn: &RustConnection, name: &[u8]) -> anyhow::Result<Atom> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

impl X11 {
    fn connect() -> anyhow::Result<Self> {
        let (conn, screen_num) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen_num].root;
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?
            .check()?;
        let atoms = Atoms {
            NET_ACTIVE_WINDOW: intern(&conn, b"_NET_ACTIVE_WINDOW")?,
            NET_WM_NAME: intern(&conn, b"_NET_WM_NAME")?,
            UTF8_STRING: intern(&conn, b"UTF8_STRING")?,
        };
        Ok(X11 { conn, root, atoms })
    }

    /// The focused window, or `None` if no window has focus.
    fn active_window(&self) -> anyhow::Result<Option<ActiveWindowInfo>> {
        let reply =
            self.conn.get_property(false, self.root, self.atoms.NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1)?.reply()?;
        let window = match reply.value32().and_then(|mut v| v.next()) {
            Some(w) if w != 0 => w,
            _ => return Ok(None),
        };
        let name = self
            .conn
            .get_property(false, window, self.atoms.NET_WM_NAME, self.atoms.UTF8_STRING, 0, u32::MAX)?
            .reply()?;
        let title = if name.value.is_empty() {
            // fall back to the legacy WM_NAME
            let legacy =
                self.conn.get_property(false, window, AtomEnum::WM_NAME, AtomEnum::STRING, 0, u32::MAX)?.reply()?;
            String::from_utf8_lossy(&legacy.value).into_owned()
        } else {
            String::from_utf8_lossy(&name.value).into_owned()
        };
        let class =
            self.conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, u32::MAX)?.reply()?;
        let (instance, class) = parse_wm_class(&class);
        Ok(Some(ActiveWindowInfo { class, instance, title }))
    }
}

fn parse_wm_class(property: &GetPropertyReply) -> (String, String) {
    if property.format != 8 {
        return (String::new(), String::new());
    }
    // two NUL-terminated strings: instance, class
    let mut parts = property.value.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).into_owned());
    let instance = parts.next().unwrap_or_default();
    let class = parts.next().unwrap_or_default();
    (instance, class)
}

struct Stop {
    stop: Arc<AtomicBool>,
    wake: Arc<EventFd>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.signal();
    }
}

impl WindowBackend for X11Backend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let x11 = X11::connect().map_err(|err| {
            crate::error::backend_unavailable(format!("cannot connect to the X server for map2.Window: {err}"))
        })?;
        let wake = Arc::new(EventFd::new().map_err(|err| PyRuntimeError::new_err(format!("eventfd failed: {err}")))?);
        let thread_wake = wake.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();

        std::thread::Builder::new()
            .name("map2-x11".into())
            .spawn(move || {
                if let Ok(info) = x11.active_window() {
                    sink(info);
                }
                let mut fds = [
                    libc::pollfd { fd: x11.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: thread_wake.raw(), events: libc::POLLIN, revents: 0 },
                ];
                'outer: while !thread_stop.load(Ordering::SeqCst) {
                    // drain events x11rb already buffered before sleeping in poll()
                    loop {
                        match x11.conn.poll_for_event() {
                            Ok(Some(Event::PropertyNotify(ev))) if ev.atom == x11.atoms.NET_ACTIVE_WINDOW => {
                                // a window that vanished mid-query is skipped
                                if let Ok(info) = x11.active_window() {
                                    sink(info);
                                }
                            }
                            Ok(Some(_)) => {}
                            Ok(None) => break,
                            Err(err) => {
                                crate::logging::warn(format!("X11 connection lost, map2.Window stops: {err}"));
                                break 'outer;
                            }
                        }
                    }
                    if x11.conn.flush().is_err() {
                        break;
                    }
                    let res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                    if res < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        break;
                    }
                }
            })
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start X11 thread: {err}")))?;

        Ok(WindowBackendHandle::new(Stop { stop, wake }))
    }
}
