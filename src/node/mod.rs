mod chord_mapper;
pub(crate) mod engine;
pub(crate) mod mapper;
mod mapping_functions;
mod modifier_mapper;
pub mod reader;
mod suffix_tree;
mod text_mapper;
pub mod watcher;
pub mod writer;

pub mod async_loop;
pub mod callback;
pub mod routing;
pub mod shell;
pub mod state;
pub mod state_py;

use routing::*;
pub use routing::{LinkDst, LinkSrc, Origin};

pub use chord_mapper::ChordMapper;
pub use mapper::{KeyMapperSnapshot, Mapper, MapperLink};
pub use mapping_functions::*;
pub use modifier_mapper::ModifierMapper;
pub use text_mapper::TextMapper;

pub use reader::Reader;
pub use watcher::Watcher;
pub use writer::Writer;

/// Registers module-level functions of the node layer (`map2.reset_all`).
pub fn register(m: &pyo3::Bound<pyo3::types::PyModule>) -> pyo3::PyResult<()> {
    shell::register(m)
}

#[cfg(test)]
mod bench;
