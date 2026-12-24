use crate::key_primitives::*;
use crate::modifier::{ModifierPattern, ModifierSet};
use crate::*;

#[derive(PartialEq, Debug, Clone)]
pub enum ParsedKeyAction {
    KeyAction(KeyActionWithMods),
    KeyClickAction(KeyClickActionWithMods),
    Action(KeyAction),
}

pub trait ParsedKeyActionVecExt {
    fn to_input_ev(self) -> Vec<EvdevInputEvent>;
    fn to_key_actions(self) -> Vec<KeyAction>;
    fn to_key_actions_with_mods(self) -> Vec<KeyActionWithMods>;
}

impl ParsedKeyActionVecExt for Vec<ParsedKeyAction> {
    fn to_key_actions_with_mods(self) -> Vec<KeyActionWithMods> {
        self.into_iter().fold(vec![], |mut acc, v| match v {
            ParsedKeyAction::KeyAction(action) => {
                acc.push(action);
                acc
            }
            ParsedKeyAction::KeyClickAction(action) => {
                acc.push(action.to_key_action_with_mods(1));
                acc.push(action.to_key_action_with_mods(0));
                acc
            }
            ParsedKeyAction::Action(action) => {
                acc.push(action.to_key_action_with_mods(ModifierPattern::EMPTY));
                acc
            }
        })
    }

    fn to_key_actions(self) -> Vec<KeyAction> {
        self.into_iter().fold(vec![], |mut acc, v| match v {
            ParsedKeyAction::KeyAction(action) => {
                let mods = action.modifiers.resolve(ModifierSet::EMPTY);
                acc.extend(ModifierSet::diff(ModifierSet::EMPTY, mods));
                acc.push(KeyAction::new(action.key, action.value));
                acc.extend(ModifierSet::diff(mods, ModifierSet::EMPTY));
                acc
            }
            ParsedKeyAction::KeyClickAction(action) => {
                let mods = action.modifiers.resolve(ModifierSet::EMPTY);
                acc.extend(ModifierSet::diff(ModifierSet::EMPTY, mods));
                acc.push(KeyAction::new(action.key, TYPE_DOWN));
                acc.push(KeyAction::new(action.key, TYPE_UP));
                acc.extend(ModifierSet::diff(mods, ModifierSet::EMPTY));
                acc
            }
            ParsedKeyAction::Action(action) => {
                acc.push(action);
                acc
            }
        })
    }

    fn to_input_ev(self) -> Vec<EvdevInputEvent> {
        self.to_key_actions().into_iter().map(|x| x.to_input_ev()).collect()
    }
}
