use anyhow::{Result, anyhow};
use evdev_rs::enums::EV_ABS;

use super::error::KeyParseError;
use super::key_action::ParsedKeyAction;
use super::parser::{parse_abs_axis, parse_sequence, parse_single};
use crate::key_primitives::Key;
use crate::xkb::XKBTransformer;

/// Parses exactly one key action with an optional modifier prefix (`map_key` destinations, `press()`).
/// Errors are [`super::ParseFailure`]s (downcastable from the returned `anyhow::Error`).
pub fn parse_key_action_with_mods(raw: &str, transformer: Option<&XKBTransformer>) -> Result<ParsedKeyAction> {
    Ok(parse_single(raw, transformer, false)?.0)
}

/// Like [`parse_key_action_with_mods`], also accepting a leading `*` (mapping sources).
pub fn parse_mapping_source(raw: &str, transformer: Option<&XKBTransformer>) -> Result<ParsedKeyAction> {
    Ok(parse_single(raw, transformer, true)?.0)
}

/// Parses a key sequence (`send()`, mapping destinations).
pub fn parse_key_sequence(raw: &str, transformer: Option<&XKBTransformer>) -> Result<Vec<ParsedKeyAction>> {
    Ok(parse_sequence(raw, transformer)?)
}

/// Parses a single plain key (`"a"`, `"tab"`, `"{tab}"`). Modifier flags and states are rejected; the whole input
/// must be consumed. Modifiers implied by the layout (`"A"` is shift+a) are dropped.
pub fn parse_key(raw: &str, transformer: Option<&XKBTransformer>) -> Result<Key> {
    let (action, has_prefix) = parse_single(raw, transformer, false)?;
    match action {
        ParsedKeyAction::KeyClickAction(action) if !has_prefix => Ok(action.key),
        _ => Err(super::ParseFailure { input: raw.to_string(), pos: 0, error: KeyParseError::NotAPlainKey }.into()),
    }
}

/// Parses an absolute axis name such as `"X"` or `"MT_POSITION_X"` (case-insensitive, `ABS_` prefix optional).
pub fn parse_abs_tag(input: &str) -> Result<EV_ABS> {
    parse_abs_axis(input).ok_or_else(|| anyhow!("invalid absolute axis '{input}'"))
}
