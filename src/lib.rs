#![recursion_limit = "256"]

extern crate core;

use std::fs;
use std::hash::Hash;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, Weak};

pub use evdev_rs::enums::EV_ABS::*;
pub use evdev_rs::enums::EV_KEY::*;
pub use evdev_rs::enums::EV_REL::*;
pub use key_primitives::Key;
pub use parsing::*;

pub use anyhow::{Result, anyhow};
pub use evdev_rs::InputEvent as EvdevInputEvent;
use evdev_rs::enums::EventCode;
use nom::lib::std::collections::HashMap;
use uuid::Uuid;

use crate::error::*;
use crate::event::InputEvent;
pub use crate::key_defs::*;
use crate::key_primitives::*;
pub use crate::modifier::{KindSet, Modifier, ModifierKind, ModifierPattern, ModifierSet, Side};
pub use node::*;
pub use python::{PyBound, err_to_py};

pub mod capabilities;
pub mod conversions;
pub mod debug_stacks;
pub mod device;
pub mod error;
pub mod event;
pub mod fast_hash;
pub mod global;
pub mod hops;
pub mod key_defs;
pub mod key_primitives;
pub mod lock_keys;
pub mod logging;
pub mod modifier;
pub mod node_util;
pub mod parsing;
pub mod platform;
pub mod xkb;
pub mod xkb_transformer_registry;

pub mod shutdown;
pub mod testing;
pub mod trace;
pub mod user_code;

pub mod node;
pub mod python;
#[cfg(not(test))] // needs the linker arguments of build.rs, which are for the extension module only
mod python_calls;
pub mod python_util;
pub mod virtual_writer;
pub mod window;
