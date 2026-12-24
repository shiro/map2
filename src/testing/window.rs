//! Fake window backend for `map2.testing`: `focus(cls, title, instance)` / `blur()`.

use crate::python::*;
use crate::window::{ActiveWindowInfo, WindowBackend, WindowBackendHandle, WindowEventSink, set_window_backend};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub struct FakeWindows {
    current: Mutex<Option<ActiveWindowInfo>>,
    sinks: Arc<Mutex<Vec<(u64, WindowEventSink)>>>,
    next: Mutex<u64>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Guard {
    id: u64,
    sinks: Weak<Mutex<Vec<(u64, WindowEventSink)>>>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(s) = self.sinks.upgrade() {
            lock(&s).retain(|(id, _)| *id != self.id);
        }
    }
}

impl FakeWindows {
    pub fn set_active(&self, info: Option<ActiveWindowInfo>) {
        *lock(&self.current) = info.clone();
        let sinks: Vec<WindowEventSink> = lock(&self.sinks).iter().map(|(_, s)| s.clone()).collect();
        for s in sinks {
            s(info.clone());
        }
    }
}

impl WindowBackend for FakeWindows {
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        let id = {
            let mut n = lock(&self.next);
            *n += 1;
            *n
        };
        if let Some(info) = lock(&self.current).clone() {
            sink(Some(info));
        }
        lock(&self.sinks).push((id, sink));
        Ok(WindowBackendHandle::new(Guard { id, sinks: Arc::downgrade(&self.sinks) }))
    }
}

static FAKE: Mutex<Option<Arc<FakeWindows>>> = Mutex::new(None);

pub(crate) fn install() {
    let w = Arc::new(FakeWindows::default());
    *lock(&FAKE) = Some(w.clone());
    set_window_backend(Some(w));
}

pub(crate) fn uninstall() {
    *lock(&FAKE) = None;
    set_window_backend(None);
}

pub fn fake() -> Option<Arc<FakeWindows>> {
    lock(&FAKE).clone()
}
