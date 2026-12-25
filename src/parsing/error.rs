use std::fmt;

/// What went wrong while parsing key syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyParseError {
    /// A multi-character key name that isn't known.
    UnknownKeyName { name: String, suggestions: Vec<String> },
    /// A character that can't be typed with the keyboard layout.
    UnmappableChar { ch: char, layout: Option<String> },
    /// A modifier sigil (`^ + ! #`) with no key after it.
    LoneModifierFlag { flag: char },
    /// The same modifier sigil twice.
    DuplicateModifierFlag { flag: char },
    /// Modifier flags in front of a motion action (`^{relative X 5}`).
    FlagsOnMotion,
    /// Modifier flags or a state where only a plain key is accepted.
    NotAPlainKey,
    /// A number that doesn't fit in 32 bits.
    NumberOutOfRange { number: String },
    /// Unknown axis in a motion action.
    UnknownAxis { kind: &'static str, axis: String },
    /// `{` without `}`.
    UnclosedBrace,
    /// `}` without `{`.
    UnexpectedClosingBrace,
    /// `{}` or `{  }`.
    EmptyBraces,
    /// `\` at the end of the input.
    DanglingBackslash,
    /// Something other than `down`/`up`/`repeat` after a key name.
    InvalidState { found: String },
    /// More than one key action where exactly one is expected.
    ExpectedSingleKeyAction,
    /// Empty input.
    Empty,
    /// Anything else.
    Syntax { message: String },
    /// A bad virtual name (`{&Nav}`), a name used as both kinds, or too many names.
    Virtual(crate::modifier::VirtualNameError),
    /// A virtual key used as a modifier prefix (`{%launch}h`).
    VirtualKeyAsModifier { name: String },
    /// `*` somewhere other than at the start of a mapping source. `source`: the input is a mapping source.
    MisplacedWildcard { source: bool },
}

impl KeyParseError {
    /// What failed, without the fix-it hint.
    pub fn message(&self) -> String {
        use KeyParseError::*;
        match self {
            UnknownKeyName { name, .. } => format!("unknown key name '{name}'"),
            UnmappableChar { ch, layout: Some(layout) } => {
                format!("character '{ch}' can't be typed with the keyboard layout '{layout}'")
            }
            UnmappableChar { ch, layout: None } => format!("character '{ch}' is not a key"),
            LoneModifierFlag { flag } => format!("modifier flag '{flag}' without a key"),
            DuplicateModifierFlag { flag } => format!("modifier flag '{flag}' used twice"),
            FlagsOnMotion => "modifier flags can't be used on relative/absolute motion actions".to_string(),
            NotAPlainKey => "expected a single key without modifier flags or state".to_string(),
            NumberOutOfRange { number } => format!("number '{number}' is out of range"),
            UnknownAxis { kind, axis } => format!("unknown {kind} axis '{axis}'"),
            UnclosedBrace => "unclosed '{'".to_string(),
            UnexpectedClosingBrace => "unexpected '}'".to_string(),
            EmptyBraces => "empty braces".to_string(),
            DanglingBackslash => "'\\' at the end of the input".to_string(),
            InvalidState { found } => format!("expected 'down', 'up' or 'repeat', found '{found}'"),
            ExpectedSingleKeyAction => "expected exactly 1 key action".to_string(),
            Empty => "empty input".to_string(),
            Syntax { message } => message.clone(),
            Virtual(e) => e.message(),
            VirtualKeyAsModifier { name } => format!("'%{name}' is a virtual key, not a modifier"),
            MisplacedWildcard { source: true } => "'*' must come first in a mapping source".to_string(),
            MisplacedWildcard { source: false } => {
                "'*' (match while other modifiers are held) can only start a mapping source".to_string()
            }
        }
    }

    /// How to fix it, if there is something useful to say.
    pub fn hint(&self) -> Option<String> {
        use KeyParseError::*;
        match self {
            UnknownKeyName { suggestions, .. } if !suggestions.is_empty() => {
                Some(format!("did you mean: {}?", suggestions.join(", ")))
            }
            UnknownKeyName { .. } => Some("see the list of valid key names in the docs".to_string()),
            UnmappableChar { .. } => Some(
                "use a key name like {key_name}, pick another layout, or use map2.VirtualWriter for arbitrary text"
                    .to_string(),
            ),
            LoneModifierFlag { flag } => Some(format!("to use the character itself, escape it: '\\{flag}'")),
            NotAPlainKey => Some("use a plain key such as 'a' or 'tab'".to_string()),
            NumberOutOfRange { .. } => Some("use a 32-bit integer".to_string()),
            UnexpectedClosingBrace => Some("to type it, escape it: '\\}' or use {rightbrace}".to_string()),
            UnclosedBrace => Some("to type '{' escape it: '\\{' or use {leftbrace}".to_string()),
            EmptyBraces => Some("to type a space use {space}".to_string()),
            DanglingBackslash => Some("to type a backslash use '\\\\'".to_string()),
            UnknownAxis { kind, .. } => Some(format!("use an evdev axis name, e.g. '{} X 10'", kind)),
            InvalidState { .. } => Some("e.g. '{a down}'".to_string()),
            Virtual(e) => Some(e.hint()),
            VirtualKeyAsModifier { name } => Some(format!("a virtual modifier prefix uses '&': '{{&{name}}}h'")),
            MisplacedWildcard { source: true } => {
                Some("e.g. '*^a' or '*{&nav}h'; to use the '*' key, escape it: '\\*'".to_string())
            }
            MisplacedWildcard { source: false } => Some("to use the '*' key, escape it: '\\*'".to_string()),
            ExpectedSingleKeyAction => {
                Some("a mapping source is a single key, optionally with modifiers, e.g. '^a' or '{a down}'".to_string())
            }
            _ => None,
        }
    }
}

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message())?;
        if let Some(hint) = self.hint() {
            write!(f, "; {hint}")?;
        }
        Ok(())
    }
}

/// A [`KeyParseError`] with the input and the (character) position it refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseFailure {
    pub input: String,
    /// byte offset into `input`
    pub pos: usize,
    pub error: KeyParseError,
}

impl ParseFailure {
    /// Character (not byte) position of the problem in `input`.
    pub fn position(&self) -> usize {
        self.input.get(..self.pos).map(|s| s.chars().count()).unwrap_or(0)
    }

    pub fn message(&self) -> String {
        self.error.message()
    }

    pub fn hint(&self) -> Option<String> {
        self.error.hint()
    }
}

/// `<message>` on the first line, then the input with a caret under the problem, then the hint.
impl fmt::Display for ParseFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pos = self.position();
        write!(f, "{}\n  {}\n  {: >pos$}^", self.error.message(), self.input, "")?;
        if let Some(hint) = self.error.hint() {
            write!(f, "\n{hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseFailure {}
