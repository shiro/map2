//! wlroots window backend: tracks toplevels through the `wlr-foreign-toplevel-management-unstable-v1`
//! Wayland protocol (Sway, river, Wayfire, labwc, niri, ...) on a dedicated thread, and reports the
//! `activated` one.
//!
//! The protocol has no X11-style instance name, so the reported window has `class` = `app_id`,
//! `instance` = `""` (as with Hyprland) and `title` = `title`.

use std::collections::HashMap;
use std::hash::Hash;
use std::os::fd::AsRawFd;

use anyhow::anyhow;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self, ZwlrForeignToplevelManagerV1,
};

use crate::python::*;
use crate::window::window_base::{
    ActiveWindowInfo, Stop, StopOnDrop, WindowBackend, WindowBackendHandle, WindowEventSink, run_connected,
};

pub struct WlrBackend;

/// One toplevel's double-buffered properties (applied on `done`).
#[derive(Debug, Clone, Default)]
struct Props {
    app_id: String,
    title: String,
    activated: bool,
}

#[derive(Debug, Default)]
struct Toplevel {
    pending: Props,
    current: Props,
    /// Orders activations, to pick the most recent one if several toplevels claim to be
    /// activated (e.g. one per seat).
    activated_at: u64,
}

/// The toplevels announced by the compositor, independent of the Wayland I/O so it can be tested
/// without a compositor. `K` identifies a toplevel handle.
#[derive(Debug)]
pub(crate) struct ToplevelTracker<K> {
    toplevels: HashMap<K, Toplevel>,
    activations: u64,
}

impl<K: Hash + Eq> Default for ToplevelTracker<K> {
    fn default() -> Self {
        ToplevelTracker { toplevels: HashMap::new(), activations: 0 }
    }
}

impl<K: Hash + Eq> ToplevelTracker<K> {
    pub fn added(&mut self, id: K) {
        self.toplevels.insert(id, Toplevel::default());
    }

    fn pending(&mut self, id: &K) -> Option<&mut Props> {
        self.toplevels.get_mut(id).map(|t| &mut t.pending)
    }

    pub fn app_id(&mut self, id: &K, app_id: String) {
        if let Some(p) = self.pending(id) {
            p.app_id = app_id;
        }
    }

    pub fn title(&mut self, id: &K, title: String) {
        if let Some(p) = self.pending(id) {
            p.title = title;
        }
    }

    pub fn activated(&mut self, id: &K, activated: bool) {
        if let Some(p) = self.pending(id) {
            p.activated = activated;
        }
    }

    /// Applies the pending properties.
    pub fn done(&mut self, id: &K) {
        let Some(t) = self.toplevels.get_mut(id) else { return };
        if t.pending.activated && !t.current.activated {
            self.activations += 1;
            t.activated_at = self.activations;
        }
        t.current = t.pending.clone();
    }

    pub fn closed(&mut self, id: &K) {
        self.toplevels.remove(id);
    }

    /// The activated toplevel (the most recently activated one if there are several).
    pub fn active(&self) -> Option<ActiveWindowInfo> {
        self.toplevels.values().filter(|t| t.current.activated).max_by_key(|t| t.activated_at).map(|t| {
            ActiveWindowInfo {
                class: t.current.app_id.clone(),
                instance: String::new(),
                title: t.current.title.clone(),
            }
        })
    }
}

struct State {
    tracker: ToplevelTracker<wayland_client::backend::ObjectId>,
    /// The compositor sent `finished`: no more toplevel events will come.
    finished: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => state.tracker.added(toplevel.id()),
            zwlr_foreign_toplevel_manager_v1::Event::Finished => state.finished = true,
            _ => {}
        }
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

/// Whether a `state` event's array (native-endian u32 values) contains `activated`.
fn has_activated(raw: &[u8]) -> bool {
    let activated = zwlr_foreign_toplevel_handle_v1::State::Activated as u32;
    raw.chunks_exact(4).any(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) == activated)
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event;
        let id = handle.id();
        match event {
            Event::AppId { app_id } => state.tracker.app_id(&id, app_id),
            Event::Title { title } => state.tracker.title(&id, title),
            Event::State { state: raw } => state.tracker.activated(&id, has_activated(&raw)),
            Event::Done => state.tracker.done(&id),
            Event::Closed => {
                state.tracker.closed(&id);
                handle.destroy();
            }
            _ => {}
        }
    }
}

const NEEDS: &str = "map2.Window on Wayland needs Hyprland or a compositor with the \
                     wlr-foreign-toplevel-management protocol (e.g. Sway, river, Wayfire, labwc, niri)";

struct Wlr {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    /// kept for as long as toplevel events are read
    _manager: ZwlrForeignToplevelManagerV1,
}

impl Wlr {
    /// Connects and lists the windows. The error says what is missing.
    fn connect() -> anyhow::Result<Self> {
        let conn = Connection::connect_to_env()
            .map_err(|err| anyhow!("cannot connect to the Wayland compositor ({err}); {NEEDS}"))?;
        let (globals, mut queue) =
            registry_queue_init::<State>(&conn).map_err(|err| anyhow!("Wayland registry error ({err}); {NEEDS}"))?;
        let manager = globals.bind(&queue.handle(), 1..=3, ()).map_err(|err| {
            anyhow!("the compositor does not support zwlr_foreign_toplevel_manager_v1 ({err}); {NEEDS}")
        })?;

        // the first roundtrip announces the toplevels, the second makes sure every handle's
        // initial properties and `done` arrived
        let mut state = State { tracker: ToplevelTracker::default(), finished: false };
        for _ in 0..2 {
            queue.roundtrip(&mut state).map_err(|err| anyhow!("Wayland error while listing windows: {err}"))?;
        }
        Ok(Wlr { conn, queue, state, _manager: manager })
    }

    /// Reads and dispatches Wayland events until stopped. Reports the active window at the start and after each batch
    /// of events if it changed. An error means the connection is lost.
    fn run(mut self, sink: &WindowEventSink, stop: &Stop) -> anyhow::Result<()> {
        let mut last = None;
        while !stop.stopped() {
            self.queue.dispatch_pending(&mut self.state)?;
            let active = Some(self.state.tracker.active());
            if active != last {
                last = active.clone();
                sink(active.flatten());
            }
            if self.state.finished {
                return Err(anyhow!("the compositor stopped sending toplevel events"));
            }
            self.conn.flush()?;
            // events were queued meanwhile: dispatch them first
            let Some(guard) = self.queue.prepare_read() else { continue };
            let mut fds = [
                libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: stop.wake.raw(), events: libc::POLLIN, revents: 0 },
            ];
            let res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            if res < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err.into());
            }
            if fds[0].revents != 0 && !stop.stopped() {
                match guard.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(err))
                        if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(err) => return Err(err.into()),
                }
            }
        }
        Ok(())
    }
}

impl WindowBackend for WlrBackend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let wlr = Wlr::connect().map_err(|err| crate::error::backend_unavailable(err.to_string()))?;
        let stop = Stop::new()?;
        let guard = StopOnDrop(stop.clone());
        crate::user_code::spawn_map2_thread("map2-wlr", move || {
            run_connected("Wayland", &stop, &sink, wlr, Wlr::connect, |wlr| wlr.run(&sink, &stop))
        })
        .map_err(|err| PyRuntimeError::new_err(format!("failed to start Wayland window thread: {err}")))?;
        Ok(WindowBackendHandle::new(guard))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(class: &str, title: &str) -> Option<ActiveWindowInfo> {
        Some(ActiveWindowInfo { class: class.into(), instance: String::new(), title: title.into() })
    }

    fn open(t: &mut ToplevelTracker<u32>, id: u32, app_id: &str, title: &str, activated: bool) {
        t.added(id);
        t.app_id(&id, app_id.into());
        t.title(&id, title.into());
        t.activated(&id, activated);
        t.done(&id);
    }

    #[test]
    fn no_toplevels_no_active_window() {
        let t = ToplevelTracker::<u32>::default();
        assert_eq!(t.active(), None);
    }

    #[test]
    fn properties_apply_on_done() {
        let mut t = ToplevelTracker::<u32>::default();
        t.added(1);
        t.app_id(&1, "foot".into());
        t.title(&1, "shell".into());
        t.activated(&1, true);
        assert_eq!(t.active(), None, "nothing applies before done");
        t.done(&1);
        assert_eq!(t.active(), win("foot", "shell"));

        t.title(&1, "vim".into());
        assert_eq!(t.active(), win("foot", "shell"));
        t.done(&1);
        assert_eq!(t.active(), win("foot", "vim"));
    }

    #[test]
    fn focus_moves_between_toplevels() {
        let mut t = ToplevelTracker::<u32>::default();
        open(&mut t, 1, "foot", "shell", true);
        open(&mut t, 2, "firefox", "Mozilla Firefox", false);
        assert_eq!(t.active(), win("foot", "shell"));

        // the compositor deactivates the old toplevel and activates the new one
        t.activated(&1, false);
        t.done(&1);
        t.activated(&2, true);
        t.done(&2);
        assert_eq!(t.active(), win("firefox", "Mozilla Firefox"));

        // in the other order, the most recent activation wins in between
        t.activated(&1, true);
        t.done(&1);
        assert_eq!(t.active(), win("foot", "shell"));
        t.activated(&2, false);
        t.done(&2);
        assert_eq!(t.active(), win("foot", "shell"));
    }

    #[test]
    fn deactivating_or_closing_leaves_no_window() {
        let mut t = ToplevelTracker::<u32>::default();
        open(&mut t, 1, "foot", "shell", true);
        t.activated(&1, false);
        t.done(&1);
        assert_eq!(t.active(), None);

        open(&mut t, 2, "firefox", "web", true);
        assert_eq!(t.active(), win("firefox", "web"));
        t.closed(&2);
        assert_eq!(t.active(), None);
    }

    #[test]
    fn events_for_unknown_handles_are_ignored() {
        let mut t = ToplevelTracker::<u32>::default();
        t.app_id(&7, "x".into());
        t.activated(&7, true);
        t.done(&7);
        t.closed(&7);
        assert_eq!(t.active(), None);
    }

    #[test]
    fn state_array_parsing() {
        let encode = |v: &[u32]| v.iter().flat_map(|x| x.to_ne_bytes()).collect::<Vec<u8>>();
        assert!(!has_activated(&encode(&[])));
        assert!(!has_activated(&encode(&[0, 1, 3])));
        assert!(has_activated(&encode(&[0, 2])));
    }
}
