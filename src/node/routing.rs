use crate::hops::Hop;
use crate::python::*;
use crate::*;

pub fn node_to_link_dst(target: &PyBound<PyAny>) -> Option<Arc<dyn LinkDst>> {
    // PyRef (not PyRefMut): node methods take &self, and a mutable borrow would fail for `m.link_to(m)`
    if let Ok(target) = target.extract::<PyRef<Mapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<TextMapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<ChordMapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<ModifierMapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.downcast::<Writer>() {
        return Some(Writer::get_link(target.clone()));
    }
    None
}

pub fn node_to_link_src(target: &PyBound<PyAny>) -> Option<Arc<dyn LinkSrc>> {
    if let Ok(target) = target.extract::<PyRef<Reader>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.downcast::<crate::device::py::DevicePy>() {
        return Some(target.borrow().link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<Mapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<TextMapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<ChordMapper>>() {
        return Some(target.link.clone());
    }
    if let Ok(target) = target.extract::<PyRef<ModifierMapper>>() {
        return Some(target.link.clone());
    }
    None
}

fn wrong_node(target: &PyBound<PyAny>, what: &str) -> PyErr {
    PyTypeError::new_err(format!(
        "expected a {what} node (Reader, Device, Mapper, TextMapper, ChordMapper, ModifierMapper or Writer as \
         applicable), not {}",
        crate::conversions::get_py_type(target)
    ))
}

/// Links `src -> dst` on both sides. Cycles (including a self-link) are allowed: the hop limit stops events that go
/// around forever (see [`crate::hops`]). Use this for every user-facing link operation (`link_to`, `link_from`,
/// `map2.link`, `insert_*`).
pub fn connect(src: &Arc<dyn LinkSrc>, dst: &Arc<dyn LinkDst>) -> PyResult<()> {
    // the destination first: it takes presses only from nodes it is linked to
    dst.link_from(src.clone()).map_err(err_to_py)?;
    src.link_to(dst.clone()).map_err(err_to_py)?;
    Ok(())
}

/// Removes the `src -> dst` link on both sides; true if it existed.
pub fn disconnect(src: &Arc<dyn LinkSrc>, dst: &Arc<dyn LinkDst>) -> PyResult<bool> {
    // the source first: once the destination releases what it holds for the link, nothing more arrives over it
    let a = src.unlink_to(dst.id()).map_err(err_to_py)?;
    let b = dst.unlink_from(src.id()).map_err(err_to_py)?;
    Ok(a || b)
}

pub trait LinkSrc: Send + Sync {
    fn id(&self) -> &Uuid;
    fn link_to(&self, node: Arc<dyn LinkDst>) -> Result<()>;
    fn unlink_to(&self, id: &Uuid) -> Result<bool>;
    fn py_object(&self) -> Arc<PyObject>;
    fn clear_next(&self) -> Vec<Arc<dyn LinkDst>>;
    fn next(&self) -> Vec<Arc<dyn LinkDst>>;
}

pub trait LinkSrcExt {
    fn py_insert_after(self, target: &PyBound<PyAny>) -> PyResult<()>;
    fn py_link_to(self, target: &PyBound<PyAny>) -> PyResult<()>;
    fn py_unlink_to(self, target: &PyBound<PyAny>) -> PyResult<bool>;
    fn py_unlink_to_all(self);
}

impl LinkSrcExt for Arc<dyn LinkSrc> {
    fn py_link_to(self, target: &PyBound<PyAny>) -> PyResult<()> {
        let target_dst = node_to_link_dst(target).ok_or_else(|| wrong_node(target, "destination"))?;
        connect(&self, &target_dst)
    }

    fn py_unlink_to(self, target: &PyBound<PyAny>) -> PyResult<bool> {
        let target_dst = node_to_link_dst(target).ok_or_else(|| wrong_node(target, "destination"))?;
        disconnect(&self, &target_dst)
    }

    fn py_unlink_to_all(self) {
        for node in self.clear_next() {
            let _ = node.unlink_from(self.id());
        }
    }

    /// `self -> next...` becomes `self -> target -> next...`.
    fn py_insert_after(self, target: &PyBound<PyAny>) -> PyResult<()> {
        let target_src = node_to_link_src(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        let target_dst = node_to_link_dst(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        let moved = self.clear_next();
        for node in &moved {
            let _ = node.unlink_from(self.id());
        }
        for node in &moved {
            if node.id() != target_dst.id() {
                connect(&target_src, node)?;
            }
        }
        connect(&self, &target_dst)
    }
}

/// Who sent an event, for a node that merges several upstreams into one output and counts key holds per sender
/// (the Writer). Each origin keeps its own key events balanced: no key-up without its key-down, no second key-down.
///
/// `SourceId` can't serve here: mappers dedupe holds across their sources and tag each output event with the
/// source of the input that caused it, so a key pressed "by" one source may be released "by" another.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum Origin {
    /// A node that keeps its output balanced itself (mappers, `Reader.send()`), by its link id.
    Node(Uuid),
    /// A device connection, delivered over the links of `link` (the Device's own or its Reader's link id).
    Device { link: Uuid, source: crate::node::state::SourceId },
    /// The receiving node itself (`send()`), or an event without a sender (`LinkDst::send`).
    Local,
}

impl Origin {
    /// The upstream link this origin arrives over, if any.
    pub fn link(&self) -> Option<&Uuid> {
        match self {
            Origin::Node(id) | Origin::Device { link: id, .. } => Some(id),
            Origin::Local => None,
        }
    }
}

pub trait LinkDst: Send + Sync {
    fn id(&self) -> &Uuid;
    fn link_from(&self, node: Arc<dyn LinkSrc>) -> Result<()>;
    fn unlink_from(&self, id: &Uuid) -> Result<bool>;
    /// The linked node `id` was garbage collected. The script didn't ask for that, so unlike [`Self::unlink_from`] it
    /// runs no callbacks for keys held over the link.
    fn upstream_freed(&self, id: &Uuid) {
        let _ = self.unlink_from(id);
    }
    fn send(&self, ev: InputEvent) -> Result<()>;
    fn py_object(&self) -> Arc<PyObject>;
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>>;
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>>;
    /// Sends an event on behalf of `source` (a device connection, see `crate::device::sources`), sent by
    /// `origin`, with hop count `hop` (see [`crate::hops`]). Nodes that track per-source or per-sender state
    /// override this; the default ignores all three.
    fn send_from(&self, ev: InputEvent, source: crate::node::state::SourceId, origin: Origin, hop: Hop) -> Result<()> {
        let _ = (source, origin, hop);
        self.send(ev)
    }
    /// `source` is about to end: the key releases sent next are synthetic. Default: nothing to do.
    fn source_closing(&self, source: crate::node::state::SourceId, hop: Hop) {
        let _ = (source, hop);
    }
    /// `source` is gone; its synthetic releases were already sent. Default: nothing to forget.
    fn source_gone(&self, source: crate::node::state::SourceId, hop: Hop) {
        let _ = (source, hop);
    }
    /// `key` (sent tagged `from`) is now held for `to`; not a press. Sent before `source_gone(from)`. Default: ignore.
    fn handover(
        &self,
        key: crate::key_primitives::Key,
        from: crate::node::state::SourceId,
        to: crate::node::state::SourceId,
        hop: Hop,
    ) {
        let _ = (key, from, to, hop);
    }
}

pub trait LinkDstExt {
    fn py_insert_before(self, target: &PyBound<PyAny>) -> PyResult<()>;
    fn py_link_from(self, target: &PyBound<PyAny>) -> PyResult<()>;
    fn py_unlink_from(self, target: &PyBound<PyAny>) -> PyResult<bool>;
    fn py_unlink_from_all(self);
}

impl LinkDstExt for Arc<dyn LinkDst> {
    fn py_link_from(self, target: &PyBound<PyAny>) -> PyResult<()> {
        let target_src = node_to_link_src(target).ok_or_else(|| wrong_node(target, "source"))?;
        connect(&target_src, &self)
    }

    fn py_unlink_from(self, target: &PyBound<PyAny>) -> PyResult<bool> {
        let target_src = node_to_link_src(target).ok_or_else(|| wrong_node(target, "source"))?;
        disconnect(&target_src, &self)
    }

    fn py_unlink_from_all(self) {
        for node in self.prev() {
            let _ = node.unlink_to(self.id());
        }
        self.clear_prev();
    }

    /// `prev... -> self` becomes `prev... -> target -> self`.
    fn py_insert_before(self, target: &PyBound<PyAny>) -> PyResult<()> {
        let target_src = node_to_link_src(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        let target_dst = node_to_link_dst(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        let moved = self.prev();
        for node in &moved {
            let _ = node.unlink_to(self.id());
        }
        self.clear_prev();
        for node in &moved {
            if node.id() != target_src.id() {
                connect(node, &target_dst)?;
            }
        }
        connect(&target_src, &self)
    }
}

pub trait SubscriberHashmapExt {
    fn send_all(&self, ev: InputEvent);
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId, origin: Origin, hop: Hop);
}

impl SubscriberHashmapExt for HashMap<Uuid, Arc<dyn LinkDst>> {
    fn send_all(&self, ev: InputEvent) {
        self.values().for_each(|link| {
            let _ = link.send(ev.clone());
        });
    }
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId, origin: Origin, hop: Hop) {
        self.values().for_each(|link| {
            let _ = link.send_from(ev.clone(), source, origin, hop);
        });
    }
}

pub trait SubscriberVecExt {
    fn send_all(&self, ev: InputEvent);
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId, origin: Origin, hop: Hop);
}

impl SubscriberVecExt for Vec<Arc<dyn LinkDst>> {
    fn send_all(&self, ev: InputEvent) {
        self.iter().for_each(|link| {
            let _ = link.send(ev.clone());
        });
    }
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId, origin: Origin, hop: Hop) {
        self.iter().for_each(|link| {
            let _ = link.send_from(ev.clone(), source, origin, hop);
        });
    }
}
