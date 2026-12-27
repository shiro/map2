//! Character <-> key translation through an xkb keymap.
//!
//! The transformer enumerates, for every key of the keymap, the characters it produces under each combination of
//! the four "level" modifier keys (left/right shift, left/right alt). Sides are kept apart, so AltGr (right alt on
//! most layouts) is distinguished from left alt.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use evdev_rs::enums::{EV_KEY, int_to_ev_key};
use itertools::Itertools;
use xkbcommon::xkb;
use xkbcommon::xkb::Keycode;
use xkeysym::Keysym;

use crate::modifier::{Modifier, ModifierKind, ModifierPattern, ModifierSet};
use crate::xkb_transformer_registry::TransformerParams;
use crate::*;

/// The modifier keys that are enumerated (they select levels on common layouts).
const LEVEL_MODIFIERS: [Modifier; 4] =
    [Modifier::LeftShift, Modifier::RightShift, Modifier::LeftAlt, Modifier::RightAlt];

fn level_relevant() -> ModifierSet {
    LEVEL_MODIFIERS.iter().copied().collect()
}

#[derive(Clone)]
pub struct XKBTransformer {
    /// keysym -> (evdev key, modifiers to hold), the cheapest way to type it
    utf_to_raw_map: HashMap<Keysym, (EV_KEY, ModifierSet)>,
    /// (evdev key, held level modifiers) -> character
    raw_to_utf_map: HashMap<(EV_KEY, ModifierSet), char>,
    /// the same with Caps Lock on, only where the character differs
    caps_lock_map: HashMap<(EV_KEY, ModifierSet), char>,
    /// the keys that toggle Caps Lock (none with an option such as `ctrl:nocaps`)
    caps_lock_keys: Vec<EV_KEY>,
    layout: String,
}

/// Cost of typing a character with `key` while holding `mods`; lower is better.
/// Main-block keys beat keypad and exotic keys (e.g. `KEY_NUMERIC_POUND`, keycodes > 255), then the extra ISO key loses
/// against a key every keyboard has if that needs at most shift (`<` on us), then fewer modifiers win, then left
/// modifiers over right ones, then lower keycodes.
fn candidate_cost(key: EV_KEY, mods: ModifierSet) -> (bool, u8, u32, u8, u32) {
    let code = key as u32;
    let keypad = code == 55 || (71..=83).contains(&code);
    let main_block = ((1..=88).contains(&code) || code == 89 || code == 124) && !keypad;
    let needs_alt = mods.contains_kind(ModifierKind::Alt);
    let rank = match (needs_alt, key) {
        (false, KEY_102ND) => 1,
        (false, _) => 0,
        (true, _) => 2,
    };
    (!main_block, rank, mods.len(), mods.hardware_bits(), code)
}

impl XKBTransformer {
    pub fn new(model: &str, layout: &str, variant: Option<&str>, options: Option<String>) -> Result<Self> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            "evdev", // rules
            model,
            layout,
            variant.unwrap_or_default(),
            options,
            xkb::COMPILE_NO_FLAGS,
        )
        .ok_or_else(|| {
            let variant = variant.map(|v| format!(", variant '{v}'")).unwrap_or_default();
            anyhow!("failed to initialize XKB keyboard (layout '{layout}'{variant})")
        })?;

        let mut utf_to_raw_map: HashMap<Keysym, (EV_KEY, ModifierSet)> = HashMap::new();
        let mut raw_to_utf_map: HashMap<(EV_KEY, ModifierSet), char> = HashMap::new();

        let combos: Vec<ModifierSet> =
            LEVEL_MODIFIERS.iter().copied().powerset().map(|ms| ms.into_iter().collect::<ModifierSet>()).collect();

        let mut caps_lock_map: HashMap<(EV_KEY, ModifierSet), char> = HashMap::new();
        let mut caps_lock_codes: Vec<Keycode> = vec![];
        keymap.key_for_each(|keymap, code| {
            if keymap.key_get_syms_by_level(code, 0, 0).contains(&Keysym::Caps_Lock) {
                caps_lock_codes.push(code);
            }
        });

        keymap.key_for_each(|_, code| {
            let Some(ev_key) = code.raw().checked_sub(8).and_then(int_to_ev_key) else { return };
            if Modifier::from_ev_key(ev_key).is_some() {
                return;
            }

            for &mods in combos.iter() {
                // a fresh state per combination: nothing can leak between iterations
                let mut state = xkb::State::new(&keymap);
                hold_modifiers(&mut state, mods);

                let keysym = parse_keycode(&state, code);
                if keysym.raw() == 0 {
                    continue;
                }

                match utf_to_raw_map.entry(keysym) {
                    Entry::Occupied(mut entry) => {
                        let (k, m) = *entry.get();
                        if candidate_cost(ev_key, mods) < candidate_cost(k, m) {
                            entry.insert((ev_key, mods));
                        }
                    }
                    Entry::Vacant(entry) => {
                        entry.insert((ev_key, mods));
                    }
                }

                let Some(ch) = typed_char(&state, code) else { continue };
                raw_to_utf_map.entry((ev_key, mods)).or_insert(ch);

                if let Some(&caps_lock) = caps_lock_codes.first() {
                    let mut state = xkb::State::new(&keymap);
                    state.update_key(caps_lock, xkb::KeyDirection::Down);
                    state.update_key(caps_lock, xkb::KeyDirection::Up);
                    hold_modifiers(&mut state, mods);
                    if let Some(locked) = typed_char(&state, code).filter(|locked| *locked != ch) {
                        caps_lock_map.insert((ev_key, mods), locked);
                    }
                }
            }
        });

        let caps_lock_keys = caps_lock_codes.iter().filter_map(|c| int_to_ev_key(c.raw() - 8)).collect();
        Ok(Self { utf_to_raw_map, raw_to_utf_map, caps_lock_map, caps_lock_keys, layout: layout.to_string() })
    }

    /// Whether `key` toggles Caps Lock.
    pub fn is_caps_lock(&self, key: &EV_KEY) -> bool {
        self.caps_lock_keys.contains(key)
    }

    /// The layout name this transformer was built for (for error messages).
    pub fn layout(&self) -> &str {
        &self.layout
    }

    /// The key and modifiers that type `ch` on this layout. Shift is returned as "either side"; alt keeps its side
    /// (AltGr is right alt). `\n`/`\r` map to Enter and `\t` to Tab.
    pub fn char_to_key(&self, ch: char) -> Option<(Key, ModifierPattern)> {
        match ch {
            '\n' | '\r' => return Some((KEY_ENTER.into(), ModifierPattern::EMPTY)),
            '\t' => return Some((KEY_TAB.into(), ModifierPattern::EMPTY)),
            _ => {}
        }
        let keysym = xkb::utf32_to_keysym(ch as u32);
        let &(key, mods) = self.utf_to_raw_map.get(&keysym)?;
        let mut pattern = ModifierPattern::EMPTY;
        for m in mods.iter() {
            if m.kind() == Some(ModifierKind::Shift) {
                pattern.add_any(ModifierKind::Shift);
            } else {
                pattern.add_exact(m);
            }
        }
        Some((key.into(), pattern))
    }

    /// Like [`Self::char_to_key`] for a string that must contain exactly one character.
    pub fn utf_to_raw(&self, key: &str) -> Result<(Key, ModifierPattern)> {
        let mut it = key.chars();
        let ch = it.next().ok_or_else(|| anyhow!("empty input"))?;
        if it.next().is_some() {
            return Err(anyhow!("received more than 1 UTF character"));
        }
        self.char_to_key(ch).ok_or_else(|| anyhow!("character '{ch}' can't be typed with layout '{}'", self.layout))
    }

    /// The character `key` produces while `mods` are held. Only shift and alt (per side) are considered;
    /// ctrl and meta are ignored. Returns None for keys that don't produce a printable character.
    pub fn raw_to_utf(&self, key: &EV_KEY, mods: ModifierSet) -> Option<String> {
        self.raw_to_char(key, mods).map(|c| c.to_string())
    }

    pub fn raw_to_char(&self, key: &EV_KEY, mods: ModifierSet) -> Option<char> {
        self.raw_to_entry(key, mods).map(|(_, c)| c)
    }

    /// Like [`Self::raw_to_char`], but the character that appears on screen when Caps Lock is on.
    pub fn raw_to_char_with_caps_lock(&self, key: &EV_KEY, mods: ModifierSet) -> Option<char> {
        let (mods, c) = self.raw_to_entry(key, mods)?;
        Some(self.caps_lock_map.get(&(*key, mods)).copied().unwrap_or(c))
    }

    fn raw_to_entry(&self, key: &EV_KEY, mods: ModifierSet) -> Option<(ModifierSet, char)> {
        let relevant = mods & level_relevant();
        if let Some(c) = self.raw_to_utf_map.get(&(*key, relevant)) {
            return Some((relevant, *c));
        }
        // fall back to left shift when an unusual shift side combination isn't in the map
        if relevant.contains_kind(ModifierKind::Shift) {
            let canonical = (relevant - ModifierKind::Shift.both()).with(Modifier::LeftShift);
            return self.raw_to_utf_map.get(&(*key, canonical)).map(|c| (canonical, *c));
        }
        None
    }
}

impl Default for XKBTransformer {
    fn default() -> Self {
        let params = TransformerParams::default();
        Self::new(&params.model, &params.layout, params.variant.as_deref(), params.options.clone()).unwrap()
    }
}

fn hold_modifiers(state: &mut xkb::State, mods: ModifierSet) {
    for m in mods.iter() {
        if let Some(code) = m.xkb_keycode() {
            state.update_key(Keycode::new(code), xkb::KeyDirection::Down);
        }
    }
}

/// The printable character `code` types.
fn typed_char(state: &xkb::State, code: Keycode) -> Option<char> {
    char::from_u32(state.key_get_utf32(code)).filter(|c| !c.is_control())
}

fn parse_keycode(state: &xkb::State, keycode: Keycode) -> Keysym {
    let ucs = state.key_get_utf32(keycode);
    if ucs == 0 { state.key_get_one_sym(keycode) } else { xkb::utf32_to_keysym(ucs) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(layout: &str) -> XKBTransformer {
        XKBTransformer::new("pc105", layout, None, None).unwrap()
    }

    const MAIN_BLOCK_MAX: u32 = 124;

    #[test]
    fn us_printable_ascii_resolves_to_main_block() {
        let t = t("us");
        for c in (0x20u8..0x7f).map(|c| c as char) {
            let (key, mods) = t.char_to_key(c).unwrap_or_else(|| panic!("'{c}' unmappable"));
            let EventCode::EV_KEY(k) = key.event_code else { panic!() };
            assert!(
                (k as u32) <= MAIN_BLOCK_MAX && !(71..=83).contains(&(k as u32)) && k as u32 != 55,
                "'{c}' -> {k:?}"
            );
            assert!(mods.exact.is_empty(), "'{c}' -> {mods:?}");
            // round trip
            let held = mods.resolve(ModifierSet::EMPTY);
            assert_eq!(t.raw_to_char(&k, held), Some(c), "'{c}'");
        }
        let check = |c: char, k: EV_KEY, shift: bool| {
            let (key, mods) = t.char_to_key(c).unwrap();
            assert_eq!(key, k.into(), "{c}");
            assert_eq!(mods.any.contains(ModifierKind::Shift), shift, "{c}");
        };
        check('#', KEY_3, true);
        check('$', KEY_4, true);
        check('(', KEY_9, true);
        check(')', KEY_0, true);
        check('*', KEY_8, true);
        check('+', KEY_EQUAL, true);
        check('-', KEY_MINUS, false);
        check('A', KEY_A, true);
        // not the 102nd key, which types them too but only exists on ISO keyboards
        check('<', KEY_COMMA, true);
        check('>', KEY_DOT, true);
        check('\n', KEY_ENTER, false);
    }

    #[test]
    fn layouts_printable_ascii_round_trip() {
        for layout in ["de", "fr", "gb"] {
            let t = t(layout);
            for c in (0x20u8..0x7f).map(|c| c as char) {
                // dead keys (e.g. '^' and '`' on de) can't be typed directly
                let Some((key, mods)) = t.char_to_key(c) else { continue };
                let EventCode::EV_KEY(k) = key.event_code else { panic!() };
                assert!((k as u32) <= MAIN_BLOCK_MAX, "{layout} '{c}' -> {k:?}");
                assert_eq!(t.raw_to_char(&k, mods.resolve(ModifierSet::EMPTY)), Some(c), "{layout} '{c}'");
            }
        }
    }

    #[test]
    fn fr_digits_need_shift() {
        let t = t("fr");
        for (c, k) in [('1', KEY_1), ('5', KEY_5), ('0', KEY_0)] {
            let (key, mods) = t.char_to_key(c).unwrap();
            assert_eq!(key, k.into());
            assert!(mods.any.contains(ModifierKind::Shift));
        }
    }

    #[test]
    fn de_altgr() {
        let t = t("de");
        assert_eq!(t.raw_to_char(&KEY_Q, ModifierSet::single(Modifier::RightAlt)), Some('@'));
        assert_eq!(t.raw_to_char(&KEY_Q, ModifierSet::single(Modifier::LeftAlt)), Some('q'));
        assert_eq!(t.raw_to_char(&KEY_E, ModifierSet::single(Modifier::RightAlt)), Some('€'));
        assert_eq!(t.raw_to_char(&KEY_Y, ModifierSet::EMPTY), Some('z'));
        assert_eq!(t.raw_to_char(&KEY_A, ModifierSet::single(Modifier::RightShift)), Some('A'));
        let (key, mods) = t.char_to_key('@').unwrap();
        assert_eq!(key, KEY_Q.into());
        assert_eq!(mods, ModifierPattern::from_set(ModifierSet::single(Modifier::RightAlt)));
        assert_eq!(t.char_to_key('z').unwrap().0, KEY_Y.into());
    }

    #[test]
    fn iso_key_is_used_when_nothing_else_types_the_character() {
        for (layout, c) in [("de", '<'), ("fr", '<'), ("gb", '\\')] {
            assert_eq!(t(layout).char_to_key(c).unwrap().0, KEY_102ND.into(), "{layout} '{c}'");
        }
    }

    #[test]
    fn caps_lock_changes_letters_only() {
        let us = t("us");
        let shift = ModifierSet::EMPTY.with(Modifier::RightShift);
        assert_eq!(us.raw_to_char_with_caps_lock(&KEY_A, ModifierSet::EMPTY), Some('A'));
        assert_eq!(us.raw_to_char_with_caps_lock(&KEY_A, shift), Some('a'));
        assert_eq!(us.raw_to_char_with_caps_lock(&KEY_1, ModifierSet::EMPTY), Some('1'));
        assert_eq!(us.raw_to_char_with_caps_lock(&KEY_1, shift), Some('!'));
        assert_eq!(us.raw_to_char_with_caps_lock(&KEY_ESC, ModifierSet::EMPTY), None);
        assert_eq!(t("de").raw_to_char_with_caps_lock(&KEY_APOSTROPHE, ModifierSet::EMPTY), Some('Ä'));
    }

    #[test]
    fn caps_lock_key_follows_the_options() {
        assert!(t("us").is_caps_lock(&KEY_CAPSLOCK));
        let with = |options: &str| XKBTransformer::new("pc105", "us", None, Some(options.into())).unwrap();
        assert!(!with("ctrl:nocaps").is_caps_lock(&KEY_CAPSLOCK));
        assert!(with("caps:swapescape").is_caps_lock(&KEY_ESC));
        assert!(!with("caps:swapescape").is_caps_lock(&KEY_CAPSLOCK));
    }

    #[test]
    fn unmappable() {
        assert!(t("us").char_to_key('é').is_none());
    }
}
