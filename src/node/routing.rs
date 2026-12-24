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

fn link_name(obj: &PyObject) -> String {
    Python::with_gil(|py| {
        obj.bind(py)
            .getattr("name")
            .and_then(|n| n.extract::<String>())
            .unwrap_or_else(|_| crate::conversions::get_py_type(obj.bind(py)))
    })
}

/// True if `id` is reachable from `from` following `LinkDst::downstream()` (including `from` itself).
pub fn reaches(from: &Arc<dyn LinkDst>, id: &Uuid) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from.clone()];
    while let Some(n) = stack.pop() {
        if n.id() == id {
            return true;
        }
        if seen.insert(*n.id()) {
            stack.extend(n.downstream());
        }
    }
    false
}

/// Links `src -> dst` on both sides. Raises `ValueError` if this would create a cycle (including a self-link).
/// Use this for every user-facing link operation (`link_to`, `link_from`, `map2.link`, `insert_*`).
pub fn connect(src: &Arc<dyn LinkSrc>, dst: &Arc<dyn LinkDst>) -> PyResult<()> {
    if reaches(dst, src.id()) {
        let (a, b) = (link_name(&src.py_object()), link_name(&dst.py_object()));
        return Err(pyo3::exceptions::PyValueError::new_err(if src.id() == dst.id() {
            format!("can't link '{a}' to itself")
        } else {
            format!("linking '{a}' to '{b}' would create a cycle ('{b}' already leads to '{a}')")
        }));
    }
    src.link_to(dst.clone()).map_err(err_to_py)?;
    dst.link_from(src.clone()).map_err(err_to_py)?;
    Ok(())
}

/// Removes the `src -> dst` link on both sides; true if it existed.
pub fn disconnect(src: &Arc<dyn LinkSrc>, dst: &Arc<dyn LinkDst>) -> PyResult<bool> {
    let a = dst.unlink_from(src.id()).map_err(err_to_py)?;
    let b = src.unlink_to(dst.id()).map_err(err_to_py)?;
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
        if target_dst.id() == self.id() || reaches(&target_dst, self.id()) {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "insert_after(): the inserted node already leads back to this node (cycle)",
            ));
        }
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

pub trait LinkDst: Send + Sync {
    fn id(&self) -> &Uuid;
    fn link_from(&self, node: Arc<dyn LinkSrc>) -> Result<()>;
    fn unlink_from(&self, id: &Uuid) -> Result<bool>;
    fn send(&self, ev: InputEvent) -> Result<()>;
    fn py_object(&self) -> Arc<PyObject>;
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>>;
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>>;
    /// Sends an event on behalf of `source` (a device connection, see `crate::device::sources`).
    /// Nodes that track per-source state override this; the default ignores the source.
    fn send_from(&self, ev: InputEvent, source: crate::node::state::SourceId) -> Result<()> {
        let _ = source;
        self.send(ev)
    }
    /// `source` is gone; its synthetic releases were already sent. Default: nothing to forget.
    fn source_gone(&self, source: crate::node::state::SourceId) {
        let _ = source;
    }
    /// `key` (sent tagged `from`) is now held for `to`; not a press. Sent before `source_gone(from)`. Default: ignore.
    fn handover(
        &self,
        key: crate::key_primitives::Key,
        from: crate::node::state::SourceId,
        to: crate::node::state::SourceId,
    ) {
        let _ = (key, from, to);
    }
    /// The nodes this node sends to (used for cycle detection). Nodes that are also sources must override it.
    fn downstream(&self) -> Vec<Arc<dyn LinkDst>> {
        vec![]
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
        for node in self.clear_prev() {
            let _ = node.unlink_to(self.id());
        }
    }

    /// `prev... -> self` becomes `prev... -> target -> self`.
    fn py_insert_before(self, target: &PyBound<PyAny>) -> PyResult<()> {
        let target_src = node_to_link_src(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        let target_dst = node_to_link_dst(target).ok_or_else(|| wrong_node(target, "source & destination"))?;
        if target_dst.id() == self.id() || reaches(&self, target_src.id()) {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "insert_before(): this node already leads to the inserted node (cycle)",
            ));
        }
        let moved = self.clear_prev();
        for node in &moved {
            let _ = node.unlink_to(self.id());
        }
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
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId);
}

impl SubscriberHashmapExt for HashMap<Uuid, Arc<dyn LinkDst>> {
    fn send_all(&self, ev: InputEvent) {
        self.values().for_each(|link| {
            let _ = link.send(ev.clone());
        });
    }
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId) {
        self.values().for_each(|link| {
            let _ = link.send_from(ev.clone(), source);
        });
    }
}

pub trait SubscriberVecExt {
    fn send_all(&self, ev: InputEvent);
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId);
}

impl SubscriberVecExt for Vec<Arc<dyn LinkDst>> {
    fn send_all(&self, ev: InputEvent) {
        self.iter().for_each(|link| {
            let _ = link.send(ev.clone());
        });
    }
    fn send_all_from(&self, ev: InputEvent, source: crate::node::state::SourceId) {
        self.iter().for_each(|link| {
            let _ = link.send_from(ev.clone(), source);
        });
    }
}
