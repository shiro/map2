//! Key syntax parsing. See [`parser`] for the grammar.

mod error;
mod key_action;
mod parser;
mod public_parsing_api;

pub use error::{KeyParseError, ParseFailure};
pub use key_action::{ParsedKeyAction, ParsedKeyActionVecExt};
pub use parser::parse_abs_axis;
pub use public_parsing_api::*;
