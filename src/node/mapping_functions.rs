//! Mapping tables of Mapper and ModifierMapper and how parsed mappings are stored in them.

use std::sync::Arc;

use pyo3::prelude::*;

use super::callback::Callback;
use crate::*;

#[derive(Clone, Debug)]
pub enum RuntimeAction {
    /// emitted as a sequence (taps, `{x down}`, ...); shared, as a key press copies the actions it runs
    /// out of the table (see `lookup_plan`)
    ActionSequence(Arc<[KeyActionWithMods]>),
    PythonCallback(Arc<Callback>),
    NOP,
    /// hold `key` (with modifiers) while the trigger key is held: down presses it, repeat repeats it, up releases it
    Hold(KeyClickActionWithMods),
}

pub type Mappings = crate::fast_hash::FastMap<KeyActionWithMods, RuntimeAction>;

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
                Destination::Seq(dst) => RuntimeAction::ActionSequence(dst.to_key_actions_with_mods().into()),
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
                        _ => RuntimeAction::ActionSequence(dst.to_key_actions_with_mods().into()),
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

/// What a destination string that is probably a mistake would do instead of what was meant.
fn literal_destination_hint(s: &str) -> Option<String> {
    let is_key_name = |n: &str| n.chars().count() > 1 && crate::key_defs::key_from_name(n).is_some();
    // "esc", "left", "f1": a sequence types the letters, the key needs braces
    if !s.contains(['{', '}', ' ', '\\']) && is_key_name(s) {
        return Some(format!(
            "'{s}' is typed as the letters {}; to press the {s} key use '{{{s}}}'",
            s.chars().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ")
        ));
    }
    // "%launch", "&nav": virtual names are only names inside braces ("{%launch}", "{&nav}" are silent)
    if let Some(name) = s.strip_prefix(['%', '&']).filter(|n| crate::modifier::is_valid_virtual_name(n)) {
        let what = if s.starts_with('%') { "virtual key" } else { "virtual modifier" };
        return Some(format!("'{s}' is typed as the characters of '{s}'; to press the {what} {name} use '{{{s}}}'"));
    }
    // "^c", "#{left}", "!f4": modifier prefixes are characters in a sequence
    let rest = s.trim_start_matches(['^', '!', '+', '#']);
    let prefix = &s[..s.len() - rest.len()];
    if prefix.is_empty() || rest.is_empty() {
        return None;
    }
    let braced = rest.starts_with('{') && rest.ends_with('}') && rest.matches('{').count() == 1;
    let single_letter = rest.chars().count() == 1 && rest.chars().all(|c| c.is_ascii_alphabetic());
    // "+1" or "#1" may well be meant as text; "^c", "!x", "#q" almost never are
    let combo = braced || is_key_name(rest) || (single_letter && prefix.contains(['^', '!', '#']));
    combo.then(|| {
        format!(
            "modifier prefixes are typed as characters in a key sequence, so '{s}' types '{prefix}' and '{rest}'; to \
             press the combination use map_key(src, '{s}') or hold the modifiers with states, e.g. \
             '{{ctrl down}}c{{ctrl up}}'"
        )
    })
}

/// Warns (`UserWarning`) when a `map()` destination string is most likely a mistake: a key name without braces
/// (`"esc"` types e-s-c) or a modifier combination (`"^c"` types ^ and c). TextMapper doesn't call this: typing
/// words is its job.
pub fn warn_literal_destination(dst: &Bound<PyAny>, what: &str) -> PyResult<()> {
    let Ok(s) = dst.extract::<String>() else { return Ok(()) };
    let Some(hint) = literal_destination_hint(&s) else { return Ok(()) };
    let py = dst.py();
    let msg =
        std::ffi::CString::new(format!("{what}: {hint} (silence with warnings.filterwarnings)")).unwrap_or_default();
    PyErr::warn(py, &py.get_type::<pyo3::exceptions::PyUserWarning>(), &msg, 1)
}

/// Parses the destination of `map()`: a key sequence string or a callable.
pub fn parse_destination(dst: &Bound<PyAny>, transformer: &crate::xkb::XKBTransformer) -> PyResult<Destination> {
    if let Ok(s) = dst.extract::<String>() {
        let seq = parse_key_sequence(&s, Some(transformer)).map_err(super::callback::parse_anyhow_to_py)?;
        return Ok(Destination::Seq(seq));
    }
    Ok(Destination::Callback(Callback::new(dst)?))
}

#[cfg(test)]
mod literal_tests {
    use super::literal_destination_hint as hint;

    #[test]
    fn virtual_names() {
        assert!(hint("%launch").unwrap().contains("'{%launch}'"));
        assert!(hint("&nav").unwrap().contains("'{&nav}'"));
        for ok in ["{%launch}", "{&nav}", "{&nav}h", "{%launch down}", "%", "&", "%Launch", "100%", "a & b"] {
            assert_eq!(hint(ok), None, "{ok}");
        }
    }

    #[test]
    fn literal_destinations() {
        for s in ["esc", "left", "f1", "enter", "space", "^c", "!x", "#q", "^{left}", "#tab", "+{tab}", "!f4"] {
            assert!(hint(s).is_some(), "{s}");
        }
        for s in ["a", "B", "hello", "{esc}", "+1", "#1", "1+1", "a b", "^", "#", "hello world!", "\\\\left", "{left}x"]
        {
            assert!(hint(s).is_none(), "{s}");
        }
    }
}
