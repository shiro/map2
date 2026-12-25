//! Hand-written parser for map2's key syntax.
//!
//! Key sequences (`send()`, mapping destinations):
//! - any character types itself through the keyboard layout (`"Hi!"`); `\n` types Enter, `\t` Tab
//! - `{name}` taps a key by name (`{enter}`, `{left_ctrl}`, `{f13}`); `{name down|up|repeat}` sends one state
//! - `{&name}` is a virtual modifier, `{%name}` a virtual key (`{&nav down}`, `{%launch}`); names are
//!   `[a-z][a-z0-9_]*` (at most 32 characters), registered on first use. Unbraced, `&`/`%` are characters.
//! - `{relative X 10}` / `{absolute Y 5}` emit motion events
//! - `\X` types the character X literally (`\{`, `\}`, `\\`)
//! - whitespace inside braces is ignored (`{ a down }`); names are case-insensitive and ignore `_`/`-`
//!
//! Single key actions (mapping sources, `map_key`):
//! - mapping sources only: a leading `*` (`*{&nav}h`) also matches while extra modifiers are held
//! - an optional modifier prefix: sigils `^` ctrl, `+` shift, `!` alt, `#` meta (either side), and/or braced
//!   modifier names `{left_ctrl}`, `{right_alt}`, `{ctrl}` (a sided name matches that side only), and virtual
//!   modifiers `{&nav}`
//! - then exactly one key: `a`, `tab`, `{tab}`, `a down`, `{a down}`, `\^`, `%launch`, `&nav`, or a motion action
//!   (no prefix allowed)

use evdev_rs::enums::{EV_ABS, EV_REL, EventCode};
use std::str::FromStr;

use super::error::{KeyParseError, ParseFailure};
use super::key_action::ParsedKeyAction;
use crate::key_defs::{key_from_name, suggest_key_names};
use crate::key_primitives::{Key, KeyAction, KeyActionWithMods, KeyClickActionWithMods};
use crate::modifier::{Modifier, ModifierKind, ModifierPattern, VirtualId, VirtualKind};
use crate::xkb::XKBTransformer;

type PResult<T> = std::result::Result<T, (usize, KeyParseError)>;

/// The parsed content of a key "body": `a`, `a down`, `relative X 5`.
#[derive(Debug, Clone, PartialEq)]
enum Body {
    Key { key: Key, mods: ModifierPattern, state: Option<i32> },
    Motion(KeyAction),
}

impl Body {
    fn into_action(self) -> ParsedKeyAction {
        match self {
            Body::Key { key, mods, state: Some(value) } => {
                ParsedKeyAction::KeyAction(KeyActionWithMods::new(key, value, mods))
            }
            Body::Key { key, mods, state: None } => {
                ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new_with_mods(key, mods))
            }
            Body::Motion(action) => ParsedKeyAction::Action(action),
        }
    }
}

struct Parser<'a> {
    input: &'a str,
    transformer: Option<&'a XKBTransformer>,
    /// a leading `*` is allowed (mapping sources)
    wildcard: bool,
}

/// `&name` / `%name` (at least one character after the sigil): the kind and the name.
fn virtual_token(token: &str) -> Option<(VirtualKind, &str)> {
    let mut chars = token.chars();
    let kind = VirtualKind::from_sigil(chars.next()?)?;
    let name = chars.as_str();
    (!name.is_empty()).then_some((kind, name))
}

fn is_name_start(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_name_continue(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

impl<'a> Parser<'a> {
    fn fail<T>(&self, pos: usize, error: KeyParseError) -> PResult<T> {
        Err((pos, error))
    }

    /// Resolves one character through the layout, falling back to key names (`"1"`).
    fn resolve_char(&self, ch: char, pos: usize) -> PResult<(Key, ModifierPattern)> {
        if let Some(t) = self.transformer
            && let Some(res) = t.char_to_key(ch)
        {
            return Ok(res);
        }
        if let Some(key) = key_from_name(&ch.to_string()) {
            return Ok((key, ModifierPattern::EMPTY));
        }
        self.fail(pos, KeyParseError::UnmappableChar { ch, layout: self.transformer.map(|t| t.layout().to_string()) })
    }

    /// Resolves `&name` / `%name`, registering the name on first use.
    fn resolve_virtual(&self, kind: VirtualKind, name: &str, pos: usize) -> PResult<VirtualId> {
        VirtualId::register(kind, name).map_err(|e| (pos, KeyParseError::Virtual(e)))
    }

    /// Resolves a key token: one character goes through the layout, `&name`/`%name` are virtual, longer tokens are
    /// key names.
    fn resolve_token(&self, token: &str, pos: usize) -> PResult<(Key, ModifierPattern)> {
        if let Some((kind, name)) = virtual_token(token) {
            return Ok((self.resolve_virtual(kind, name, pos)?.key(), ModifierPattern::EMPTY));
        }
        let mut chars = token.chars();
        if let (Some(ch), None) = (chars.next(), chars.clone().next()) {
            return self.resolve_char(ch, pos);
        }
        match key_from_name(token) {
            Some(key) => Ok((key, ModifierPattern::EMPTY)),
            None => self.fail(
                pos,
                KeyParseError::UnknownKeyName { name: token.to_string(), suggestions: suggest_key_names(token, 3) },
            ),
        }
    }

    /// Byte index of the `}` closing the `{` at `open`, honouring `\` escapes.
    fn find_closing(&self, open: usize) -> PResult<usize> {
        let mut it = self.input[open + 1..].char_indices();
        while let Some((i, c)) = it.next() {
            match c {
                '\\' => {
                    it.next();
                }
                '}' => return Ok(open + 1 + i),
                _ => {}
            }
        }
        self.fail(open, KeyParseError::UnclosedBrace)
    }

    /// Parses a key body in `self.input[start..end]`. With `trim`, surrounding whitespace is ignored (inside braces).
    fn body(&self, start: usize, end: usize, trim: bool) -> PResult<Body> {
        let raw = &self.input[start..end];
        let (content, offset) = if trim {
            let t = raw.trim_start();
            (t.trim_end(), start + (raw.len() - t.len()))
        } else {
            (raw, start)
        };
        if content.is_empty() {
            return self.fail(start, if trim { KeyParseError::EmptyBraces } else { KeyParseError::Empty });
        }

        // the key token
        let first = content.chars().next().unwrap();
        let (token, token_len, escaped) = if first == '\\' {
            let mut it = content.chars();
            it.next();
            match it.next() {
                Some(c) => (&content[1..1 + c.len_utf8()], 1 + c.len_utf8(), true),
                None => return self.fail(offset, KeyParseError::DanglingBackslash),
            }
        } else if VirtualKind::from_sigil(first).is_some() && !content[1..].starts_with(char::is_whitespace) {
            // virtual key/modifier: the whole word is the name (validated when it is resolved); a lone sigil is the
            // character
            let len = content.find(char::is_whitespace).unwrap_or(content.len());
            (&content[..len], len, false)
        } else if is_name_start(first) {
            let len =
                content.char_indices().find(|(_, c)| !is_name_continue(*c)).map(|(i, _)| i).unwrap_or(content.len());
            (&content[..len], len, false)
        } else {
            (&content[..first.len_utf8()], first.len_utf8(), false)
        };

        let rest = &content[token_len..];
        let rest_offset = offset + token_len;

        if rest.is_empty() {
            let (key, mods) = self.resolve_token(token, offset + if escaped { 1 } else { 0 })?;
            return Ok(Body::Key { key, mods, state: None });
        }

        if !rest.starts_with(char::is_whitespace) {
            // e.g. "ab" or "a!"; report as an unknown name if it looks like one
            let word_end = content.find(char::is_whitespace).unwrap_or(content.len());
            let word = &content[..word_end];
            if !escaped && word.chars().count() > 1 {
                return self.fail(
                    offset,
                    KeyParseError::UnknownKeyName { name: word.to_string(), suggestions: suggest_key_names(word, 3) },
                );
            }
            return self.fail(rest_offset, KeyParseError::ExpectedSingleKeyAction);
        }

        let rest_trimmed = rest.trim_start();
        let rest_offset = rest_offset + (rest.len() - rest_trimmed.len());
        let words: Vec<&str> = rest_trimmed.split_whitespace().collect();

        // motion action
        if !escaped {
            let kind = token.to_lowercase();
            if kind == "relative" || kind == "absolute" {
                return self.motion(&kind, &words, rest_offset).map(Body::Motion);
            }
        }

        if words.len() != 1 {
            return self.fail(rest_offset, KeyParseError::InvalidState { found: rest_trimmed.to_string() });
        }
        let state = match words[0].to_lowercase().as_str() {
            "down" => 1,
            "up" => 0,
            "repeat" => 2,
            _ => return self.fail(rest_offset, KeyParseError::InvalidState { found: words[0].to_string() }),
        };
        let (key, mods) = self.resolve_token(token, offset + if escaped { 1 } else { 0 })?;
        Ok(Body::Key { key, mods, state: Some(state) })
    }

    fn motion(&self, kind: &str, words: &[&str], pos: usize) -> PResult<KeyAction> {
        if words.len() != 2 {
            return self.fail(
                pos,
                KeyParseError::Syntax { message: format!("expected '{kind} <axis> <number>', e.g. '{kind} X 10'") },
            );
        }
        let axis = words[0];
        let number = words[1];
        let upper = axis.to_uppercase().replace('-', "_");
        let event_code = if kind == "relative" {
            let name = if upper.starts_with("REL_") { upper.clone() } else { format!("REL_{upper}") };
            match EV_REL::from_str(&name) {
                Ok(code) if !name.ends_with("_MAX") && !name.ends_with("_CNT") => EventCode::EV_REL(code),
                _ => return self.fail(pos, KeyParseError::UnknownAxis { kind: "relative", axis: axis.to_string() }),
            }
        } else {
            match parse_abs_axis(&upper) {
                Some(code) => EventCode::EV_ABS(code),
                None => return self.fail(pos, KeyParseError::UnknownAxis { kind: "absolute", axis: axis.to_string() }),
            }
        };
        let number_pos = pos + self.input[pos..].find(number).unwrap_or(0);
        let valid = {
            let digits = number.strip_prefix('-').unwrap_or(number);
            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
        };
        if !valid {
            return self
                .fail(number_pos, KeyParseError::Syntax { message: format!("expected a number, found '{number}'") });
        }
        let value: i32 =
            number.parse().map_err(|_| (number_pos, KeyParseError::NumberOutOfRange { number: number.to_string() }))?;
        Ok(KeyAction::new(Key { event_code }, value))
    }

    fn sequence(&self) -> PResult<Vec<ParsedKeyAction>> {
        let mut out = vec![];
        let mut pos = 0;
        let input = self.input;
        if input.is_empty() {
            return self.fail(0, KeyParseError::Empty);
        }
        while pos < input.len() {
            let c = input[pos..].chars().next().unwrap();
            match c {
                '{' => {
                    let close = self.find_closing(pos)?;
                    out.push(self.body(pos + 1, close, true)?.into_action());
                    pos = close + 1;
                }
                '}' => return self.fail(pos, KeyParseError::UnexpectedClosingBrace),
                '\\' => {
                    let Some(next) = input[pos + 1..].chars().next() else {
                        return self.fail(pos, KeyParseError::DanglingBackslash);
                    };
                    let (key, mods) = self.resolve_char(next, pos + 1)?;
                    out.push(ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new_with_mods(key, mods)));
                    pos += 1 + next.len_utf8();
                }
                c => {
                    let (key, mods) = self.resolve_char(c, pos)?;
                    out.push(ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new_with_mods(key, mods)));
                    pos += c.len_utf8();
                }
            }
        }
        Ok(out)
    }

    /// Returns the action and whether an explicit modifier prefix was written.
    fn single(&self) -> PResult<(ParsedKeyAction, bool)> {
        let input = self.input;
        if input.is_empty() {
            return self.fail(0, KeyParseError::Empty);
        }
        let mut prefix = ModifierPattern::EMPTY;
        let mut has_prefix = false;
        let mut pos = 0;

        // modifier prefix
        #[allow(clippy::while_let_loop)] // several exits; a plain loop reads better
        loop {
            let Some(c) = input[pos..].chars().next() else { break };
            // `*` followed by more input is the wildcard marker; alone (or before a state) it is the `*` key
            if c == '*' && input[pos + 1..].starts_with(|c: char| !c.is_whitespace()) {
                if pos != 0 || !self.wildcard {
                    return self.fail(pos, KeyParseError::MisplacedWildcard { source: pos != 0 && self.wildcard });
                }
                prefix.wildcard = true;
                has_prefix = true;
                pos += 1;
                continue;
            }
            if let Some(kind) = ModifierKind::from_sigil(c) {
                if pos + 1 >= input.len() {
                    return self.fail(pos, KeyParseError::LoneModifierFlag { flag: c });
                }
                if prefix.any.contains(kind) {
                    return self.fail(pos, KeyParseError::DuplicateModifierFlag { flag: c });
                }
                prefix.add_any(kind);
                has_prefix = true;
                pos += 1;
                continue;
            }
            if c == '{' {
                let close = self.find_closing(pos)?;
                // a braced modifier name followed by more input is a prefix
                if close + 1 < input.len() {
                    let name = input[pos + 1..close].trim();
                    let name_pos = pos + 1 + input[pos + 1..close].find(name).unwrap_or(0);
                    if let Some((kind, vname)) = virtual_token(name)
                        && !vname.contains(char::is_whitespace)
                    {
                        if kind == VirtualKind::Key {
                            return self
                                .fail(name_pos, KeyParseError::VirtualKeyAsModifier { name: vname.to_string() });
                        }
                        let id = self.resolve_virtual(kind, vname, name_pos)?;
                        prefix.add_exact(Modifier::Virtual(id));
                        has_prefix = true;
                        pos = close + 1;
                        continue;
                    }
                    if let Some(m) = Modifier::from_name(name) {
                        prefix.add_exact(m);
                        has_prefix = true;
                        pos = close + 1;
                        continue;
                    }
                    if let Some(kind) = ModifierKind::from_name(name) {
                        prefix.add_any(kind);
                        has_prefix = true;
                        pos = close + 1;
                        continue;
                    }
                }
            }
            break;
        }

        // the key
        let body = if input[pos..].starts_with('{') {
            let close = self.find_closing(pos)?;
            if close + 1 != input.len() {
                return self.fail(close + 1, KeyParseError::ExpectedSingleKeyAction);
            }
            self.body(pos + 1, close, true)?
        } else {
            if input[pos..].starts_with('}') {
                return self.fail(pos, KeyParseError::UnexpectedClosingBrace);
            }
            self.body(pos, input.len(), false)?
        };

        let body = match body {
            Body::Motion(_) if has_prefix => return self.fail(0, KeyParseError::FlagsOnMotion),
            Body::Key { key, mods, state } => Body::Key { key, mods: mods.merge(prefix), state },
            b => b,
        };
        Ok((body.into_action(), has_prefix))
    }
}

/// Resolves an absolute axis name (`"X"`, `"abs_x"`, `"mt_position_x"`). `*_MAX`/`*_CNT` are rejected.
pub fn parse_abs_axis(name: &str) -> Option<EV_ABS> {
    let upper = name.to_uppercase().replace('-', "_");
    let name = if upper.starts_with("ABS_") { upper } else { format!("ABS_{upper}") };
    if name.ends_with("_MAX") || name.ends_with("_CNT") {
        return None;
    }
    EV_ABS::from_str(&name).ok()
}

fn to_failure(input: &str, (pos, error): (usize, KeyParseError)) -> ParseFailure {
    ParseFailure { input: input.to_string(), pos, error }
}

pub fn parse_sequence(input: &str, transformer: Option<&XKBTransformer>) -> Result<Vec<ParsedKeyAction>, ParseFailure> {
    Parser { input, transformer, wildcard: false }.sequence().map_err(|e| to_failure(input, e))
}

/// One key action. `wildcard`: a leading `*` is allowed (mapping sources). Also returns whether a modifier prefix
/// (or `*`) was written.
pub fn parse_single(
    input: &str,
    transformer: Option<&XKBTransformer>,
    wildcard: bool,
) -> Result<(ParsedKeyAction, bool), ParseFailure> {
    Parser { input, transformer, wildcard }.single().map_err(|e| to_failure(input, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modifier::{MAX_VIRTUAL_NAME_LEN, ModifierSet, VirtualNameError};
    use evdev_rs::enums::EV_KEY::{self, *};
    use evdev_rs::enums::EV_REL::*;

    fn us() -> XKBTransformer {
        XKBTransformer::new("pc105", "us", None, None).unwrap()
    }

    fn click(k: EV_KEY) -> ParsedKeyAction {
        ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new(k.into()))
    }

    fn click_m(k: EV_KEY, mods: ModifierPattern) -> ParsedKeyAction {
        ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new_with_mods(k.into(), mods))
    }

    fn act(k: EV_KEY, value: i32, mods: ModifierPattern) -> ParsedKeyAction {
        ParsedKeyAction::KeyAction(KeyActionWithMods::new(k.into(), value, mods))
    }

    fn shift() -> ModifierPattern {
        ModifierPattern::any_of(ModifierKind::Shift)
    }

    fn seq(s: &str) -> Vec<ParsedKeyAction> {
        let t = us();
        parse_sequence(s, Some(&t)).unwrap_or_else(|e| panic!("{e}"))
    }

    fn seq_err(s: &str) -> KeyParseError {
        let t = us();
        parse_sequence(s, Some(&t)).unwrap_err().error
    }

    fn single(s: &str) -> ParsedKeyAction {
        let t = us();
        parse_single(s, Some(&t), false).unwrap_or_else(|e| panic!("{e}")).0
    }

    fn single_err(s: &str) -> KeyParseError {
        let t = us();
        match parse_single(s, Some(&t), false) {
            Ok(v) => panic!("'{s}' parsed: {v:?}"),
            Err(e) => e.error,
        }
    }

    #[test]
    fn sequences() {
        assert_eq!(seq("abc"), vec![click(KEY_A), click(KEY_B), click(KEY_C)]);
        assert_eq!(
            seq("Hi there!"),
            vec![
                click_m(KEY_H, shift()),
                click(KEY_I),
                click(KEY_SPACE),
                click(KEY_T),
                click(KEY_H),
                click(KEY_E),
                click(KEY_R),
                click(KEY_E),
                click_m(KEY_1, shift()),
            ]
        );
        assert_eq!(seq("a{b down}c"), vec![click(KEY_A), act(KEY_B, 1, ModifierPattern::EMPTY), click(KEY_C)]);
        assert_eq!(
            seq("{shift down}a{shift up}"),
            vec![
                act(KEY_LEFTSHIFT, 1, ModifierPattern::EMPTY),
                click(KEY_A),
                act(KEY_LEFTSHIFT, 0, ModifierPattern::EMPTY)
            ]
        );
        assert_eq!(
            seq("{relative X 55}"),
            vec![ParsedKeyAction::Action(KeyAction::new(Key { event_code: EventCode::EV_REL(REL_X) }, 55))]
        );
        assert_eq!(seq("{enter}{Page-Down}{F13}"), vec![click(KEY_ENTER), click(KEY_PAGEDOWN), click(KEY_F13)]);
        assert_eq!(seq("{ a  down }"), vec![act(KEY_A, 1, ModifierPattern::EMPTY)]);
        assert_eq!(seq("{a DOWN}"), vec![act(KEY_A, 1, ModifierPattern::EMPTY)]);
        assert_eq!(seq("{A}"), vec![click_m(KEY_A, shift())]);
        assert_eq!(seq("^"), vec![click_m(KEY_6, shift())]);
        assert_eq!(seq("a\nb"), vec![click(KEY_A), click(KEY_ENTER), click(KEY_B)]);
        assert_eq!(seq("\t"), vec![click(KEY_TAB)]);
        assert_eq!(seq("{left_ctrl down}"), vec![act(KEY_LEFTCTRL, 1, ModifierPattern::EMPTY)]);
        assert_eq!(seq("{right_meta}"), vec![click(KEY_RIGHTMETA)]);
    }

    #[test]
    fn escapes() {
        assert_eq!(seq("\\{"), vec![click_m(KEY_LEFTBRACE, shift())]);
        assert_eq!(seq("\\}"), vec![click_m(KEY_RIGHTBRACE, shift())]);
        assert_eq!(seq("\\\\"), vec![click(KEY_BACKSLASH)]);
        // a backslash escapes exactly one character
        assert_eq!(seq("C:\\x"), vec![click_m(KEY_C, shift()), click_m(KEY_SEMICOLON, shift()), click(KEY_X)]);
        assert_eq!(seq("a\\esc"), vec![click(KEY_A), click(KEY_E), click(KEY_S), click(KEY_C)]);
        assert_eq!(seq("\\n"), vec![click(KEY_N)]);
        assert_eq!(seq("{\\} down}"), vec![act(KEY_RIGHTBRACE, 1, shift())]);
        assert_eq!(seq_err("a\\"), KeyParseError::DanglingBackslash);
    }

    #[test]
    fn sequence_errors() {
        assert_eq!(seq_err("{"), KeyParseError::UnclosedBrace);
        assert_eq!(seq_err("a}"), KeyParseError::UnexpectedClosingBrace);
        assert_eq!(seq_err("{}"), KeyParseError::EmptyBraces);
        assert!(matches!(seq_err("{abc}"), KeyParseError::UnknownKeyName { .. }));
        assert!(matches!(seq_err("{notakey}"), KeyParseError::UnknownKeyName { .. }));
        assert!(matches!(seq_err("é"), KeyParseError::UnmappableChar { ch: 'é', .. }));
        assert!(matches!(seq_err("{a sideways}"), KeyParseError::InvalidState { .. }));
        assert!(matches!(seq_err("{relative X 99999999999}"), KeyParseError::NumberOutOfRange { .. }));
        assert!(matches!(seq_err("{relative MAX 1}"), KeyParseError::UnknownAxis { .. }));
        assert!(matches!(seq_err("{relative foo 1}"), KeyParseError::UnknownAxis { .. }));
        assert_eq!(seq_err(""), KeyParseError::Empty);
        if let KeyParseError::UnknownKeyName { suggestions, .. } = seq_err("{pagedwn}") {
            assert!(suggestions.iter().any(|s| s.replace('_', "") == "pagedown"), "{suggestions:?}");
        }
        let t = us();
        let err = parse_sequence("ab{notakey}", Some(&t)).unwrap_err();
        assert_eq!(err.position(), 3);
        let msg = err.to_string();
        assert!(msg.starts_with("unknown key name 'notakey'\n  ab{notakey}\n     ^"), "{msg}");
    }

    #[test]
    fn motion() {
        let rel = |c, v| ParsedKeyAction::Action(KeyAction::new(Key { event_code: EventCode::EV_REL(c) }, v));
        let abs = |c, v| ParsedKeyAction::Action(KeyAction::new(Key { event_code: EventCode::EV_ABS(c) }, v));
        assert_eq!(seq("{relative X 33}"), vec![rel(REL_X, 33)]);
        assert_eq!(seq("{RELATIVE y -5}"), vec![rel(REL_Y, -5)]);
        assert_eq!(seq("{Relative hwheel 120}"), vec![rel(REL_HWHEEL, 120)]);
        assert_eq!(seq("{absolute hat0x 1}"), vec![abs(EV_ABS::ABS_HAT0X, 1)]);
        assert_eq!(seq("{absolute TILT_X -5}"), vec![abs(EV_ABS::ABS_TILT_X, -5)]);
        assert_eq!(single("relative X 5"), rel(REL_X, 5));
        assert_eq!(single("{relative X 5}"), rel(REL_X, 5));
        assert_eq!(single_err("^{relative X 5}"), KeyParseError::FlagsOnMotion);
        assert_eq!(single_err("^relative X 5"), KeyParseError::FlagsOnMotion);
        assert_eq!(parse_abs_axis("x"), Some(EV_ABS::ABS_X));
        assert_eq!(parse_abs_axis("MAX"), None);
    }

    #[test]
    fn single_actions() {
        assert_eq!(single("a"), click(KEY_A));
        assert_eq!(single("A"), click_m(KEY_A, shift()));
        assert_eq!(single("page_down"), click(KEY_PAGEDOWN));
        assert_eq!(single("{tab}"), click(KEY_TAB));
        assert_eq!(single("a down"), act(KEY_A, 1, ModifierPattern::EMPTY));
        assert_eq!(single("{a up}"), act(KEY_A, 0, ModifierPattern::EMPTY));
        assert_eq!(single("+a down"), act(KEY_A, 1, shift()));
        assert_eq!(single("!j down"), act(KEY_J, 1, ModifierPattern::any_of(ModifierKind::Alt)));
        assert_eq!(single("^a"), click_m(KEY_A, ModifierPattern::any_of(ModifierKind::Ctrl)));
        assert_eq!(single("^{a down}"), act(KEY_A, 1, ModifierPattern::any_of(ModifierKind::Ctrl)));
        assert_eq!(single("\\^"), click_m(KEY_6, shift()));
        assert_eq!(single("\\{"), click_m(KEY_LEFTBRACE, shift()));
        assert_eq!(single(" "), click(KEY_SPACE));
        assert_eq!(single("{left_ctrl}"), click(KEY_LEFTCTRL));
        assert_eq!(single("{shift down}"), act(KEY_LEFTSHIFT, 1, ModifierPattern::EMPTY));
        assert_eq!(single("left_meta"), click(KEY_LEFTMETA));
        assert_eq!(single("return"), click(KEY_ENTER));
        let mut ctrl_shift = ModifierPattern::any_of(ModifierKind::Ctrl);
        ctrl_shift.add_any(ModifierKind::Shift);
        assert_eq!(single("^+a"), click_m(KEY_A, ctrl_shift));
        assert_eq!(single("+^a"), click_m(KEY_A, ctrl_shift));
    }

    #[test]
    fn braced_modifier_prefix() {
        let left_ctrl = ModifierPattern::from_set(ModifierSet::single(Modifier::LeftCtrl));
        assert_eq!(single("{left_ctrl}a"), click_m(KEY_A, left_ctrl));
        assert_eq!(
            single("{ right_alt }{h down}"),
            act(KEY_H, 1, ModifierPattern::from_set(ModifierSet::single(Modifier::RightAlt)))
        );
        assert_eq!(single("{ctrl}a"), click_m(KEY_A, ModifierPattern::any_of(ModifierKind::Ctrl)));
        let mut mixed = left_ctrl;
        mixed.add_any(ModifierKind::Shift);
        assert_eq!(single("{left_ctrl}+a"), click_m(KEY_A, mixed));
        assert_eq!(single("+{left_ctrl}a"), click_m(KEY_A, mixed));
        // xkb-implied shift merges with a sided prefix: exact wins
        assert_eq!(
            single("{right_shift}A"),
            click_m(KEY_A, ModifierPattern::from_set(ModifierSet::single(Modifier::RightShift)))
        );
    }

    #[test]
    fn single_errors() {
        assert_eq!(single_err("^"), KeyParseError::LoneModifierFlag { flag: '^' });
        assert_eq!(single_err("+"), KeyParseError::LoneModifierFlag { flag: '+' });
        assert_eq!(single_err("^^a"), KeyParseError::DuplicateModifierFlag { flag: '^' });
        assert_eq!(
            single_err("qq"),
            KeyParseError::UnknownKeyName { name: "qq".into(), suggestions: suggest_key_names("qq", 3) }
        );
        assert!(matches!(
            single_err("shift+a"),
            KeyParseError::UnknownKeyName { .. } | KeyParseError::ExpectedSingleKeyAction
        ));
        assert_eq!(single_err("a "), KeyParseError::InvalidState { found: "".into() });
        assert_eq!(single_err("{a}b"), KeyParseError::ExpectedSingleKeyAction);
        assert_eq!(single_err("{a}{b}"), KeyParseError::ExpectedSingleKeyAction);
        assert!(matches!(single_err("é"), KeyParseError::UnmappableChar { .. }));
        assert!(matches!(single_err("notakey"), KeyParseError::UnknownKeyName { .. }));
        assert_eq!(single_err(""), KeyParseError::Empty);
    }

    fn source(s: &str) -> ParsedKeyAction {
        let t = us();
        parse_single(s, Some(&t), true).unwrap_or_else(|e| panic!("{e}")).0
    }

    fn source_err(s: &str) -> ParseFailure {
        let t = us();
        match parse_single(s, Some(&t), true) {
            Ok(v) => panic!("'{s}' parsed: {v:?}"),
            Err(e) => e,
        }
    }

    fn vid(kind: VirtualKind, name: &str) -> VirtualId {
        VirtualId::register(kind, name).unwrap()
    }

    fn vclick(id: VirtualId, mods: ModifierPattern) -> ParsedKeyAction {
        ParsedKeyAction::KeyClickAction(KeyClickActionWithMods::new_with_mods(id.key(), mods))
    }

    fn vact(id: VirtualId, value: i32) -> ParsedKeyAction {
        ParsedKeyAction::KeyAction(KeyActionWithMods::new(id.key(), value, ModifierPattern::EMPTY))
    }

    #[test]
    fn virtual_names() {
        let nav = vid(VirtualKind::Modifier, "p_nav");
        let sym = vid(VirtualKind::Modifier, "p_sym");
        let launch = vid(VirtualKind::Key, "p_launch");
        let e = ModifierPattern::EMPTY;
        let p_nav = ModifierPattern::from_set(ModifierSet::single(Modifier::Virtual(nav)));
        let mut p_nav_shift = p_nav;
        p_nav_shift.add_any(ModifierKind::Shift);
        let p_nav_sym =
            ModifierPattern::from_set([Modifier::Virtual(nav), Modifier::Virtual(sym)].into_iter().collect());

        // sequences: braced only
        assert_eq!(seq("{&p_nav}"), vec![vclick(nav, e)]);
        assert_eq!(seq("{%p_launch}"), vec![vclick(launch, e)]);
        assert_eq!(seq("{ &p_nav down }a{&p_nav up}"), vec![vact(nav, 1), click(KEY_A), vact(nav, 0)]);
        assert_eq!(seq("{%p_launch repeat}"), vec![vact(launch, 2)]);
        // the first use registers a name
        let fresh = seq("{%p_fresh}");
        assert_eq!(fresh, vec![vclick(VirtualId::lookup(VirtualKind::Key, "p_fresh").unwrap().unwrap(), e)]);

        // single key actions: bare or braced
        for (input, want) in [
            ("&p_nav", vclick(nav, e)),
            ("{&p_nav}", vclick(nav, e)),
            ("%p_launch", vclick(launch, e)),
            ("{ %p_launch }", vclick(launch, e)),
            ("&p_nav down", vact(nav, 1)),
            ("{%p_launch up}", vact(launch, 0)),
            // virtual modifier prefixes
            ("{&p_nav}h", click_m(KEY_H, p_nav)),
            ("{ &p_nav }{h down}", act(KEY_H, 1, p_nav)),
            ("{&p_nav}+h", click_m(KEY_H, p_nav_shift)),
            ("+{&p_nav}H", click_m(KEY_H, p_nav_shift)),
            ("{&p_nav}{&p_sym}h", click_m(KEY_H, p_nav_sym)),
            ("{&p_nav}%p_launch", vclick(launch, p_nav)),
            ("{&p_nav}{&p_sym}", vclick(sym, p_nav)),
        ] {
            assert_eq!(single(input), want, "{input}");
            assert_eq!(source(input), want, "{input}");
        }

        // the sigils alone, '@' and unbraced names in sequences are characters
        let amp = click_m(KEY_7, shift());
        let pct = click_m(KEY_5, shift());
        let at = click_m(KEY_2, shift());
        assert_eq!(seq("{&}"), vec![amp.clone()]);
        assert_eq!(seq("{%}"), vec![pct.clone()]);
        assert_eq!(seq("{@}"), vec![at.clone()]);
        assert_eq!(seq("&n"), vec![amp.clone(), click(KEY_N)]);
        assert_eq!(seq("5%"), vec![click(KEY_5), pct.clone()]);
        assert_eq!(seq("@nav")[0], at);
        assert_eq!(seq("\\&"), vec![amp.clone()]);
        assert_eq!(single("&"), amp);
        assert_eq!(single("%"), pct);
        assert_eq!(single("{& down}"), act(KEY_7, 1, shift()));
        assert_eq!(single("^&"), click_m(KEY_7, shift().merge(ModifierPattern::any_of(ModifierKind::Ctrl))));
        assert!(matches!(single_err("@nav"), KeyParseError::UnknownKeyName { .. }));
    }

    #[test]
    fn virtual_name_errors() {
        vid(VirtualKind::Modifier, "p_err_nav");
        vid(VirtualKind::Key, "p_err_launch");
        let invalid = |kind| move |e: KeyParseError| matches!(e, KeyParseError::Virtual(VirtualNameError::Invalid { kind: k, .. }) if k == kind);
        let long = format!("{{&{}}}", "a".repeat(MAX_VIRTUAL_NAME_LEN + 1));
        for bad in ["{&Nav}", "{&1x}", "{&_x}", "{&na-v}", "{&nav!}", "{&nav.x}", "{&é}", "{&&}", long.as_str()] {
            assert!(invalid(VirtualKind::Modifier)(seq_err(bad)), "{bad}");
            assert!(invalid(VirtualKind::Modifier)(single_err(bad)), "{bad}");
        }
        for bad in ["{%Launch}", "{%9}", "{%a b c}"] {
            let err = seq_err(bad);
            assert!(
                invalid(VirtualKind::Key)(err.clone()) || matches!(err, KeyParseError::InvalidState { .. }),
                "{bad}"
            );
        }
        assert!(invalid(VirtualKind::Key)(single_err("%Launch")));
        assert!(invalid(VirtualKind::Modifier)(single_err("{&Nav}h")));
        // longest valid name
        assert!(parse_sequence(&format!("{{&{}}}", "b".repeat(MAX_VIRTUAL_NAME_LEN)), None).is_ok());
        // one name, one kind
        for bad in ["{%p_err_nav}", "{&p_err_launch}"] {
            assert!(matches!(seq_err(bad), KeyParseError::Virtual(VirtualNameError::Clash { .. })), "{bad}");
        }
        assert!(matches!(single_err("{&p_err_launch}h"), KeyParseError::Virtual(VirtualNameError::Clash { .. })));
        // a virtual key isn't a modifier prefix
        assert_eq!(single_err("{%p_err_launch}h"), KeyParseError::VirtualKeyAsModifier { name: "p_err_launch".into() });
        // a held state can't be a prefix
        assert_eq!(single_err("{&p_err_nav down}h"), KeyParseError::ExpectedSingleKeyAction);
        assert!(matches!(seq_err("{& nav}"), KeyParseError::InvalidState { .. }));

        // messages and positions
        let t = us();
        let err = parse_sequence("ab{&Bad}", Some(&t)).unwrap_err();
        assert_eq!(err.position(), 3);
        assert!(
            err.to_string().starts_with("invalid virtual modifier name '&Bad'\n  ab{&Bad}\n     ^\nnames use"),
            "{err}"
        );
        let err = parse_single("{ &Bad }h", Some(&t), true).unwrap_err();
        assert_eq!(err.position(), 2);
        assert!(err.to_string().contains("e.g. '{&nav}'"), "{err}");
        let err = parse_single("%Bad", Some(&t), true).unwrap_err();
        assert!(err.to_string().contains("e.g. '{%nav}'"), "{err}");
        let err = parse_sequence("{%p_err_nav}", Some(&t)).unwrap_err();
        assert!(err.to_string().starts_with("'%p_err_nav' can't be a virtual key"), "{err}");
        let err = parse_single("{%p_err_launch}h", Some(&t), true).unwrap_err();
        assert!(err.to_string().contains("'{&p_err_launch}h'"), "{err}");
    }

    #[test]
    fn wildcard() {
        let nav = vid(VirtualKind::Modifier, "p_w_nav");
        let launch = vid(VirtualKind::Key, "p_w_launch");
        let star = |p: ModifierPattern| ModifierPattern { wildcard: true, ..p };
        let w = star(ModifierPattern::EMPTY);
        let w_nav = star(ModifierPattern::from_set(ModifierSet::single(Modifier::Virtual(nav))));
        let mut w_ctrl_shift = star(ModifierPattern::any_of(ModifierKind::Ctrl));
        w_ctrl_shift.add_any(ModifierKind::Shift);
        for (input, want) in [
            ("*h", click_m(KEY_H, w)),
            ("*{&p_w_nav}h", click_m(KEY_H, w_nav)),
            ("*{&p_w_nav}{h down}", act(KEY_H, 1, w_nav)),
            ("*^+a", click_m(KEY_A, w_ctrl_shift)),
            ("*^A", click_m(KEY_A, w_ctrl_shift)),
            ("*%p_w_launch", vclick(launch, w)),
            ("*{&p_w_nav}", vclick(nav, w)),
            ("*capslock", click_m(KEY_CAPSLOCK, w)),
            ("*h down", act(KEY_H, 1, w)),
            ("**", click_m(KEY_8, star(shift()))),
            ("*\\*", click_m(KEY_8, star(shift()))),
            // alone or before a state, '*' is the key
            ("*", click_m(KEY_8, shift())),
            ("* down", act(KEY_8, 1, shift())),
            ("^*", click_m(KEY_8, shift().merge(ModifierPattern::any_of(ModifierKind::Ctrl)))),
        ] {
            assert_eq!(source(input), want, "{input}");
        }
        // has_prefix: '*' counts (parse_key rejects it)
        let t = us();
        assert!(parse_single("*h", Some(&t), true).unwrap().1);

        // misplaced in a source
        for (bad, pos) in [("^*a", 1), ("{&p_w_nav}*h", 10), ("**a", 1), ("+*{a down}", 1)] {
            let err = source_err(bad);
            assert_eq!((err.error, err.pos), (KeyParseError::MisplacedWildcard { source: true }, pos), "{bad}");
        }
        assert!(source_err("^*a").to_string().contains("e.g. '*^a'"));
        // not a source: '*' only as the key itself
        for bad in ["*a", "*{&p_w_nav}h", "**"] {
            assert_eq!(single_err(bad), KeyParseError::MisplacedWildcard { source: false }, "{bad}");
        }
        assert_eq!(single("*"), click_m(KEY_8, shift()));
        assert!(parse_single("*a", Some(&t), false).unwrap_err().to_string().contains("escape it: '\\*'"));
        // motion
        assert_eq!(source_err("*{relative X 5}").error, KeyParseError::FlagsOnMotion);
        // sequences: '*' is text
        assert_eq!(seq("*a"), vec![click_m(KEY_8, shift()), click(KEY_A)]);
    }

    #[test]
    fn without_transformer() {
        assert_eq!(parse_sequence("d", None).unwrap(), vec![click(KEY_D)]);
        assert_eq!(parse_single("btn_forward", None, false).unwrap().0, click(BTN_FORWARD));
        assert!(matches!(
            parse_sequence("é", None).unwrap_err().error,
            KeyParseError::UnmappableChar { layout: None, .. }
        ));
    }

    #[test]
    fn layout_de() {
        let t = XKBTransformer::new("pc105", "de", None, None).unwrap();
        // single characters go through the layout, names don't
        assert_eq!(parse_sequence("z", Some(&t)).unwrap(), vec![click(KEY_Y)]);
        assert_eq!(parse_sequence("{key_z}", Some(&t)).unwrap(), vec![click(KEY_Z)]);
        assert_eq!(
            parse_sequence("@", Some(&t)).unwrap(),
            vec![click_m(KEY_Q, ModifierPattern::from_set(ModifierSet::single(Modifier::RightAlt)))]
        );
    }
}
