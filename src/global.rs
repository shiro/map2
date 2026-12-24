use crate::xkb_transformer_registry::TransformerParams;
use std::sync::{LazyLock, RwLock};

/// Keyboard layout parameters used when a node isn't given its own (`map2.default(...)`).
pub static DEFAULT_TRANSFORMER_PARAMS: LazyLock<RwLock<TransformerParams>> =
    LazyLock::new(|| RwLock::new(TransformerParams::default()));
