//! Python view of [`NodeSnapshot`].

use std::sync::Arc;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyTuple};

use super::shell::{KeyQuery, parse_key_query};
use super::state::{NodeExtra, NodeSnapshot};
use crate::modifier::Modifier;
use crate::xkb::XKBTransformer;

/// Immutable, internally consistent snapshot of a node, taken after it finished processing a message. Not
/// synchronised with events still in flight; use `node.sync()` when that matters.
#[pyclass(frozen, module = "map2")]
pub struct NodeState {
    inner: Arc<NodeSnapshot>,
    /// messages processed (the snapshot can be older if the later messages didn't change the state)
    seq: u64,
}

impl NodeState {
    pub fn new(inner: Arc<NodeSnapshot>, seq: u64) -> Self {
        Self { inner, seq }
    }
}

fn names(py: Python, keys: &[crate::Key]) -> PyResult<PyObject> {
    let names: Vec<String> = keys.iter().map(|k| k.canonical_name()).collect();
    Ok(PyFrozenSet::new(py, &names)?.into_any().unbind())
}

#[pymethods]
impl NodeState {
    /// Number of messages the node has processed.
    #[getter]
    fn seq(&self) -> u64 {
        self.seq
    }

    /// Keys held on the input side, merged over all sources (including ones ignored after `reset()`).
    #[getter]
    fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
        names(py, &self.inner.pressed_keys())
    }

    /// Keys held on the input side per source (`"upstream"`, `"script"`).
    #[getter]
    fn pressed_keys_by_source(&self, py: Python) -> PyResult<PyObject> {
        let d = PyDict::new(py);
        for (src, keys) in &self.inner.pressed_by_source() {
            d.set_item(src.label(), names(py, keys)?)?;
        }
        Ok(d.into_any().unbind())
    }

    /// Modifiers used for matching: held, not consumed by a mapping, not ignored after `reset()`. Sided names
    /// (`"left_ctrl"`) and virtual modifiers (`"&nav"`).
    #[getter]
    fn modifiers(&self, py: Python) -> PyResult<PyObject> {
        Ok(PyFrozenSet::new(py, self.inner.modifiers.names())?.into_any().unbind())
    }

    /// Keys this node currently holds down on its output.
    #[getter]
    fn output_keys(&self, py: Python) -> PyResult<PyObject> {
        names(py, &self.inner.output)
    }

    /// The held input keys and what they are doing: a tuple of dicts with `key`, `source`, `trigger` (mapping
    /// source in key syntax, or None), `kind` (`"passthrough"`, `"hold"`, `"consumed"`, `"callback"`,
    /// `"swallowed"`), `outputs` (keys it holds downstream) and `held_for` (milliseconds).
    #[getter]
    fn active(&self, py: Python) -> PyResult<PyObject> {
        let now = crate::testing::now();
        let items = self
            .inner
            .active
            .iter()
            .map(|a| {
                let d = PyDict::new(py);
                d.set_item("key", a.key.canonical_name())?;
                d.set_item("source", a.source.label())?;
                d.set_item("trigger", a.trigger())?;
                d.set_item("kind", a.kind)?;
                d.set_item("outputs", names(py, &self.inner.outputs_of(a))?)?;
                d.set_item("held_for", now.saturating_duration_since(a.since).as_secs_f64() * 1000.0)?;
                Ok(d.into_any())
            })
            .collect::<PyResult<Vec<_>>>()?;
        Ok(PyTuple::new(py, items)?.into_any().unbind())
    }

    /// TextMapper: recently typed text used for matching. None for other nodes.
    #[getter]
    fn buffer(&self) -> Option<String> {
        match &self.inner.extra {
            NodeExtra::Text { buffer } => Some(buffer.clone()),
            _ => None,
        }
    }

    /// ChordMapper: keys buffered while waiting for the chord timeout (not yet emitted). None for other nodes.
    #[getter]
    fn pending(&self, py: Python) -> PyResult<Option<PyObject>> {
        match &self.inner.extra {
            NodeExtra::Chord { pending, .. } => {
                let names: Vec<String> = pending.iter().map(|k| k.canonical_name()).collect();
                Ok(Some(PyTuple::new(py, names)?.into_any().unbind()))
            }
            _ => Ok(None),
        }
    }

    /// ChordMapper: keys that fired a chord; their release is swallowed. None for other nodes.
    #[getter]
    fn consumed(&self, py: Python) -> PyResult<Option<PyObject>> {
        match &self.inner.extra {
            NodeExtra::Chord { consumed, .. } => Ok(Some(names(py, consumed)?)),
            _ => Ok(None),
        }
    }

    /// ModifierMapper: the node's trigger key is held. None for other nodes.
    #[getter]
    fn trigger_down(&self) -> Option<bool> {
        match &self.inner.extra {
            NodeExtra::ModifierMapper { trigger_down, .. } => Some(*trigger_down),
            _ => None,
        }
    }

    /// ModifierMapper: releasing the trigger now would fire the click action (no other key was pressed). None for
    /// other nodes.
    #[getter]
    fn tap_pending(&self) -> Option<bool> {
        match &self.inner.extra {
            NodeExtra::ModifierMapper { tap_pending, .. } => Some(*tap_pending),
            _ => None,
        }
    }

    /// ModifierMapper: the trigger currently acts as its `hold=` key (pressed downstream). None for other nodes.
    #[getter]
    fn holding(&self) -> Option<bool> {
        match &self.inner.extra {
            NodeExtra::ModifierMapper { holding, .. } => Some(*holding),
            _ => None,
        }
    }

    fn __repr__(&self) -> String {
        let keys = |ks: &[crate::Key]| ks.iter().map(|k| k.canonical_name()).collect::<Vec<_>>().join(", ");
        format!(
            "NodeState(pressed_keys={{{}}}, modifiers={{{}}}, output_keys={{{}}})",
            keys(&self.inner.pressed_keys()),
            self.inner.modifiers.names().join(", "),
            keys(&self.inner.output)
        )
    }
}

/// `node.is_held(key, side=...)`.
pub fn is_held(snap: &NodeSnapshot, key: &str, side: &str, transformer: &XKBTransformer) -> PyResult<bool> {
    let output = match side {
        "input" => false,
        "output" => true,
        other => {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "side must be 'input' or 'output', got '{other}'"
            )));
        }
    };
    Ok(match parse_key_query(key, transformer)? {
        KeyQuery::Kind(kind) => {
            if output {
                snap.output.iter().filter_map(Modifier::from_key).any(|m| m.kind() == Some(kind))
            } else {
                snap.modifiers.contains_kind(kind)
            }
        }
        KeyQuery::Key(k) => match (Modifier::from_key(&k), output) {
            (Some(m), false) => snap.modifiers.contains(m),
            (_, true) => snap.output.contains(&k),
            (None, false) => snap.is_pressed(&k),
        },
        KeyQuery::UnknownVirtual => false,
    })
}
