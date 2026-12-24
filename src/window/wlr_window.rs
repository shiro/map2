//! wlroots window backend: tracks toplevels through the `wlr-foreign-toplevel-management-unstable-v1`
//! Wayland protocol (Sway, river, Wayfire, labwc, niri, ...) on a dedicated thread, and reports the
//! `activated` one.
//!
//! The protocol has no X11-style instance name, so the reported window has `class` = `app_id`,
//! `instance` = `""` (as with Hyprland) and `title` = `title`.

use std::collections::HashMap;
use std::hash::Hash;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self, ZwlrForeignToplevelManagerV1,
};

use crate::platform::EventFd;
use crate::python::*;
use crate::window::window_base::{ActiveWindowInfo, WindowBackend, WindowBackendHandle, WindowEventSink};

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

const NEEDS: &str = "map2.Window on Wayland needs Hyprland or a compositor with the \
                     wlr-foreign-toplevel-management protocol (e.g. Sway, river, Wayfire, labwc, niri)";

/// Reads and dispatches Wayland events until stopped, the compositor goes away or stops sending
/// toplevel events. Reports the active window after each batch of events if it changed.
fn run(
    conn: Connection,
    mut queue: EventQueue<State>,
    mut state: State,
    mut last: Option<ActiveWindowInfo>,
    sink: WindowEventSink,
    stop: Arc<AtomicBool>,
    wake: Arc<EventFd>,
) {
    let lost = |err: &dyn std::fmt::Display| {
        crate::logging::warn(format!("Wayland connection lost, map2.Window stops: {err}"));
    };
    while !stop.load(Ordering::SeqCst) {
        if let Err(err) = queue.dispatch_pending(&mut state) {
            lost(&err);
            return;
        }
        let active = state.tracker.active();
        if active != last {
            last = active.clone();
            sink(active);
        }
        if state.finished {
            crate::logging::warn("the compositor stopped sending toplevel events, map2.Window stops");
            return;
        }
        if let Err(err) = conn.flush() {
            lost(&err);
            return;
        }
        // events were queued meanwhile: dispatch them first
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fds = [
            libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake.raw(), events: libc::POLLIN, revents: 0 },
        ];
        let res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if res < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            lost(&err);
            return;
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if fds[0].revents != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => {
                }
                Err(err) => {
                    lost(&err);
                    return;
                }
            }
        }
    }
}

impl WindowBackend for WlrBackend {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        use crate::error::backend_unavailable;

        let conn = Connection::connect_to_env()
            .map_err(|err| backend_unavailable(format!("cannot connect to the Wayland compositor ({err}); {NEEDS}")))?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)
            .map_err(|err| backend_unavailable(format!("Wayland registry error ({err}); {NEEDS}")))?;
        let manager: ZwlrForeignToplevelManagerV1 = globals.bind(&queue.handle(), 1..=3, ()).map_err(|err| {
            backend_unavailable(format!(
                "the compositor does not support zwlr_foreign_toplevel_manager_v1 ({err}); {NEEDS}"
            ))
        })?;

        // the first roundtrip announces the toplevels, the second makes sure every handle's
        // initial properties and `done` arrived
        let mut state = State { tracker: ToplevelTracker::default(), finished: false };
        for _ in 0..2 {
            queue
                .roundtrip(&mut state)
                .map_err(|err| backend_unavailable(format!("Wayland error while listing windows: {err}")))?;
        }
        let initial = state.tracker.active();
        sink(initial.clone());

        let wake = Arc::new(EventFd::new().map_err(|err| PyRuntimeError::new_err(format!("eventfd failed: {err}")))?);
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_wake, thread_stop) = (wake.clone(), stop.clone());
        crate::user_code::spawn_map2_thread("map2-wlr", move || {
            // keep the manager proxy for as long as toplevel events are read
            let _manager = manager;
            run(conn, queue, state, initial, sink, thread_stop, thread_wake)
        })
        .map_err(|err| PyRuntimeError::new_err(format!("failed to start Wayland window thread: {err}")))?;

        Ok(WindowBackendHandle::new(Stop { stop, wake }))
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
