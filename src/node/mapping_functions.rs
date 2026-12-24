//! Mapping tables of Mapper and ModifierMapper and how parsed mappings are stored in them.

use std::sync::Arc;

use pyo3::prelude::*;

use super::callback::Callback;
use crate::*;

#[derive(Clone, Debug)]
pub enum RuntimeAction {
    /// emitted as a sequence (taps, `{x down}`, ...)
    ActionSequence(Vec<KeyActionWithMods>),
    PythonCallback(Arc<Callback>),
    NOP,
    /// hold `key` (with modifiers) while the trigger key is held: down presses it, repeat repeats it, up releases it
    Hold(KeyClickActionWithMods),
}

pub type Mappings = HashMap<KeyActionWithMods, RuntimeAction>;

/// Actions displaced by an edit of a mapping table.
pub type Replaced = Vec<RuntimeAction>;

/// What a mapping source maps to.
pub enum Destination {
    Seq(Vec<ParsedKeyAction>),
    Callback(Arc<Callback>),
}

fn non_button(input: &str) -> PyErr {
    crate::error::parse_error(
        "a mapping source must be a key (optionally with modifiers and a state), not a relative/absolute motion",
        input,
        Some(0),
        Some("to react to motion, use map_relative() / map_absolute() with a handler".to_string()),
    )
}

/// Parses the source of `map()` / `map_key()` / `nop()` (a leading `*` is allowed); motions like `{relative X 5}` raise `ParseError`.
pub fn parse_source(src: &str, transformer: &crate::xkb::XKBTransformer) -> PyResult<ParsedKeyAction> {
    match crate::parsing::parse_mapping_source(src, Some(transformer)).map_err(super::callback::parse_anyhow_to_py)? {
        ParsedKeyAction::Action(_) => Err(non_button(src)),
        other => Ok(other),
    }
}

/// Inserts a parsed mapping. A key without state (`"a"`) maps all of down/repeat/up:
/// - to a single key (`"b"`): `b` is held while `a` is held (repeat repeats `b`);
/// - to a sequence or a key state: the sequence runs on down, repeat/up do nothing;
/// - to a callback: the callback runs on every state.
///
/// Returns the replaced actions: drop them after releasing the table lock (see [`super::shell::edit`]).
pub fn insert_mapping(mappings: &mut Mappings, src: ParsedKeyAction, dst: Destination) -> PyResult<Replaced> {
    let mut replaced = Replaced::new();
    match src {
        ParsedKeyAction::Action(_) => return Err(non_button("")),
        ParsedKeyAction::KeyAction(src) => {
            let action = match dst {
                Destination::Callback(cb) => RuntimeAction::PythonCallback(cb),
                Destination::Seq(dst) => RuntimeAction::ActionSequence(dst.to_key_actions_with_mods()),
            };
            replaced.extend(mappings.insert(src, action));
        }
        ParsedKeyAction::KeyClickAction(src) => {
            let at = |value| KeyActionWithMods::new(src.key, value, src.modifiers);
            match dst {
                Destination::Callback(cb) => {
                    for value in [TYPE_DOWN, TYPE_REPEAT, TYPE_UP] {
                        replaced.extend(mappings.insert(at(value), RuntimeAction::PythonCallback(cb.clone())));
                    }
                }
                Destination::Seq(dst) => {
                    let down = match dst.as_slice() {
                        [ParsedKeyAction::KeyClickAction(d)] => RuntimeAction::Hold(*d),
                        _ => RuntimeAction::ActionSequence(dst.to_key_actions_with_mods()),
                    };
                    replaced.extend(mappings.insert(at(TYPE_DOWN), down));
                    replaced.extend(mappings.insert(at(TYPE_REPEAT), RuntimeAction::NOP));
                    replaced.extend(mappings.insert(at(TYPE_UP), RuntimeAction::NOP));
                }
            }
        }
    }
    Ok(replaced)
}

/// `nop(src)`: the key (or key state) does nothing. Returns the replaced actions, like [`insert_mapping`].
pub fn insert_nop(mappings: &mut Mappings, src: ParsedKeyAction) -> PyResult<Replaced> {
    let mut replaced = Replaced::new();
    match src {
        ParsedKeyAction::Action(_) => return Err(non_button("")),
        ParsedKeyAction::KeyAction(src) => {
            replaced.extend(mappings.insert(src, RuntimeAction::NOP));
        }
        ParsedKeyAction::KeyClickAction(src) => {
            for value in [TYPE_DOWN, TYPE_REPEAT, TYPE_UP] {
                replaced
                    .extend(mappings.insert(KeyActionWithMods::new(src.key, value, src.modifiers), RuntimeAction::NOP));
            }
        }
    }
    Ok(replaced)
}

/// Parses the destination of `map()`: a key sequence string or a callable.
pub fn parse_destination(dst: &Bound<PyAny>, transformer: &crate::xkb::XKBTransformer) -> PyResult<Destination> {
    if let Ok(s) = dst.extract::<String>() {
        let seq = parse_key_sequence(&s, Some(transformer)).map_err(super::callback::parse_anyhow_to_py)?;
        return Ok(Destination::Seq(seq));
    }
    Ok(Destination::Callback(Callback::new(dst)?))
}
