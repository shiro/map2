use evdev_rs::enums::{EventCode, EventType};

use crate::modifier::{Modifier, ModifierPattern, VirtualId};
use crate::*;

#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub struct Key {
    pub event_code: EventCode,
}

impl Key {
    #[allow(clippy::should_implement_trait)] // returns anyhow::Result, used as an inherent constructor
    pub fn from_str(key_name: &str) -> Result<Self> {
        let mut key_name = key_name.to_uppercase();

        // prefix if not already
        if !key_name.starts_with("KEY_") && !key_name.starts_with("BTN_") {
            key_name = format!("KEY_{key_name}");
        }

        match EventCode::from_str(&EventType::EV_KEY, &key_name) {
            Some(event_code) => Ok(Key { event_code }),
            None => Err(anyhow!("key not found: '{}'", key_name)),
        }
    }

    pub fn to_input_ev(&self, state: i32) -> EvdevInputEvent {
        EvdevInputEvent::new(&Default::default(), &self.event_code, state)
    }

    pub fn is_modifier(&self) -> bool {
        Modifier::from_key(self).is_some()
    }

    pub fn as_modifier(&self) -> Option<Modifier> {
        Modifier::from_key(self)
    }

    /// A virtual key (`%launch`) or virtual modifier (`&nav`, also [`Key::is_modifier`]).
    pub fn is_virtual(&self) -> bool {
        VirtualId::from_event_code(&self.event_code).is_some()
    }

    /// The key of a key-like event: `EV_KEY` codes and registered virtual keys/modifiers. None for motion, SYN, etc.
    pub fn from_key_event(code: &EventCode) -> Option<Key> {
        match code {
            EventCode::EV_KEY(_) => Some(Key { event_code: *code }),
            c => VirtualId::from_event_code(c).map(|id| id.key()),
        }
    }

    /// Canonical, layout-independent name that round-trips through the parser as `{name}`:
    /// modifiers use their sided name (`"left_ctrl"`), virtual keys/modifiers `"%launch"`/`"&nav"`, other keys the
    /// lowercase evdev name without `key_` (`"a"`, `"f13"`, `"btn_left"`).
    pub fn canonical_name(&self) -> String {
        if let Some(id) = VirtualId::from_event_code(&self.event_code) {
            return id.display_name().to_string();
        }
        if let Some(m) = self.as_modifier() {
            return m.canonical_name().to_string();
        }
        let name = match self.event_code {
            EventCode::EV_KEY(k) => format!("{k:?}").to_lowercase(),
            other => other.to_string().to_lowercase(),
        };
        match name.strip_prefix("key_") {
            Some(n) => n.to_string(),
            None => name,
        }
    }
}

impl From<evdev_rs::enums::EV_KEY> for Key {
    fn from(value: evdev_rs::enums::EV_KEY) -> Self {
        Self { event_code: EventCode::EV_KEY(value) }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
#[allow(unused)]
pub enum KeyValue {
    KEEP,
    UP,
    DOWN,
}

impl KeyValue {
    #[allow(unused)]
    fn to_event_value(self) -> i32 {
        match self {
            KeyValue::KEEP => 2,
            KeyValue::UP => 0,
            KeyValue::DOWN => 1,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct KeyAction {
    pub key: Key,
    pub value: i32,
}

impl KeyAction {
    pub fn new(key: Key, value: i32) -> Self {
        KeyAction { key, value }
    }
    pub fn from_input_ev(ev: &EvdevInputEvent) -> Self {
        KeyAction { key: Key { event_code: ev.event_code }, value: ev.value }
    }
    pub fn to_input_ev(&self) -> EvdevInputEvent {
        EvdevInputEvent { event_code: self.key.event_code, value: self.value, time: INPUT_EV_DUMMY_TIME }
    }
    pub fn to_key_action_with_mods(self, modifiers: ModifierPattern) -> KeyActionWithMods {
        KeyActionWithMods { key: self.key, value: self.value, modifiers }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct KeyActionWithMods {
    pub key: Key,
    pub value: i32,
    pub modifiers: ModifierPattern,
}

impl KeyActionWithMods {
    pub fn new(key: Key, value: i32, modifiers: ModifierPattern) -> Self {
        KeyActionWithMods { key, value, modifiers }
    }
    pub fn to_key_action(self) -> KeyAction {
        KeyAction::new(self.key, self.value)
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct KeyClickActionWithMods {
    pub key: Key,
    pub modifiers: ModifierPattern,
}

impl KeyClickActionWithMods {
    pub fn new(key: Key) -> Self {
        KeyClickActionWithMods { key, modifiers: ModifierPattern::EMPTY }
    }
    pub fn new_with_mods(key: Key, modifiers: ModifierPattern) -> Self {
        KeyClickActionWithMods { key, modifiers }
    }
    pub fn to_key_action_with_mods(self, value: i32) -> KeyActionWithMods {
        KeyActionWithMods::new(self.key, value, self.modifiers)
    }
}

pub const TYPE_UP: i32 = 0;
pub const TYPE_DOWN: i32 = 1;
pub const TYPE_REPEAT: i32 = 2;
