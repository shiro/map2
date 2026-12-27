//! X11 window backend: watches `_NET_ACTIVE_WINDOW` on the root window and the title of the active window, on a
//! dedicated thread with one connection.

use std::os::fd::AsRawFd;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GetPropertyReply, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::python::*;
use crate::window::window_base::{
    ActiveWindowInfo, Stop, StopOnDrop, WindowBackend, WindowBackendHandle, WindowEventSink, run_connected,
};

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
    fn active_window_id(&self) -> anyhow::Result<Option<Window>> {
        let reply =
            self.conn.get_property(false, self.root, self.atoms.NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1)?.reply()?;
        Ok(reply.value32().and_then(|mut v| v.next()).filter(|w| *w != 0))
    }

    fn window_info(&self, window: Window) -> anyhow::Result<ActiveWindowInfo> {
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
        Ok(ActiveWindowInfo { class, instance, title })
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

impl X11 {
    /// Watches the properties of `window` (its title can change while it stays active) instead of those of `old`.
    fn watch(&self, window: Option<Window>, old: Option<Window>) -> anyhow::Result<()> {
        // a window that is already gone gives an error event, which is ignored
        for (w, mask) in [(old, EventMask::NO_EVENT), (window, EventMask::PROPERTY_CHANGE)] {
            if let Some(w) = w.filter(|w| *w != self.root) {
                self.conn.change_window_attributes(w, &ChangeWindowAttributesAux::new().event_mask(mask))?;
            }
        }
        Ok(())
    }

    /// Reports the active window until stopped. An error means the connection is lost.
    fn run(&self, sink: &WindowEventSink, stop: &Stop) -> anyhow::Result<()> {
        let mut watched = None;
        let mut changed = true;
        while !stop.stopped() {
            // drain events x11rb already buffered before sleeping in poll()
            while let Some(event) = self.conn.poll_for_event()? {
                if let Event::PropertyNotify(ev) = event {
                    let a = &self.atoms;
                    changed |= ev.window == self.root && ev.atom == a.NET_ACTIVE_WINDOW
                        || Some(ev.window) == watched
                            && [a.NET_WM_NAME, AtomEnum::WM_NAME.into(), AtomEnum::WM_CLASS.into()].contains(&ev.atom);
                }
            }
            if std::mem::take(&mut changed) {
                let active = self.active_window_id()?;
                if active != watched {
                    self.watch(active, watched)?;
                    watched = active;
                }
                // a window that vanished mid-query is skipped
                if let Ok(info) = active.map(|w| self.window_info(w)).transpose() {
                    sink(info);
                }
                continue; // the replies may have brought events along
            }
            self.conn.flush()?;
            let mut fds = [
                libc::pollfd { fd: self.conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: stop.wake.raw(), events: libc::POLLIN, revents: 0 },
            ];
            let res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            let err = std::io::Error::last_os_error();
            if res < 0 && err.kind() != std::io::ErrorKind::Interrupted {
                return Err(err.into());
            }
        }
        Ok(())
    }
}

impl WindowBackend for X11Backend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let x11 = X11::connect().map_err(|err| {
            crate::error::backend_unavailable(format!("cannot connect to the X server for map2.Window: {err}"))
        })?;
        let stop = Stop::new()?;
        let guard = StopOnDrop(stop.clone());
        crate::user_code::spawn_map2_thread("map2-x11", move || {
            run_connected("X11", &stop, &sink, x11, X11::connect, |x11| x11.run(&sink, &stop))
        })
        .map_err(|err| PyRuntimeError::new_err(format!("failed to start X11 thread: {err}")))?;
        Ok(WindowBackendHandle::new(guard))
    }
}
