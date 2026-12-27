use evdev_rs::TimeVal;
use evdev_rs::enums::{EV_SYN, EventCode};

use crate::*;

pub const INPUT_EV_DUMMY_TIME: TimeVal = TimeVal { tv_sec: 0, tv_usec: 0 };

pub static SYN_REPORT: EvdevInputEvent =
    EvdevInputEvent { event_code: EventCode::EV_SYN(EV_SYN::SYN_REPORT), value: 0, time: INPUT_EV_DUMMY_TIME };

pub static ALL_KEYS: &[evdev_rs::enums::EV_KEY] = &[
    KEY_RESERVED,
    KEY_ESC,
    KEY_1,
    KEY_2,
    KEY_3,
    KEY_4,
    KEY_5,
    KEY_6,
    KEY_7,
    KEY_8,
    KEY_9,
    KEY_0,
    KEY_MINUS,
    KEY_EQUAL,
    KEY_BACKSPACE,
    KEY_TAB,
    KEY_Q,
    KEY_W,
    KEY_E,
    KEY_R,
    KEY_T,
    KEY_Y,
    KEY_U,
    KEY_I,
    KEY_O,
    KEY_P,
    KEY_LEFTBRACE,
    KEY_RIGHTBRACE,
    KEY_ENTER,
    KEY_LEFTCTRL,
    KEY_A,
    KEY_S,
    KEY_D,
    KEY_F,
    KEY_G,
    KEY_H,
    KEY_J,
    KEY_K,
    KEY_L,
    KEY_SEMICOLON,
    KEY_APOSTROPHE,
    KEY_GRAVE,
    KEY_LEFTSHIFT,
    KEY_BACKSLASH,
    KEY_Z,
    KEY_X,
    KEY_C,
    KEY_V,
    KEY_B,
    KEY_N,
    KEY_M,
    KEY_COMMA,
    KEY_DOT,
    KEY_SLASH,
    KEY_RIGHTSHIFT,
    KEY_KPASTERISK,
    KEY_LEFTALT,
    KEY_SPACE,
    KEY_CAPSLOCK,
    KEY_F1,
    KEY_F2,
    KEY_F3,
    KEY_F4,
    KEY_F5,
    KEY_F6,
    KEY_F7,
    KEY_F8,
    KEY_F9,
    KEY_F10,
    KEY_NUMLOCK,
    KEY_SCROLLLOCK,
    KEY_KP7,
    KEY_KP8,
    KEY_KP9,
    KEY_KPMINUS,
    KEY_KP4,
    KEY_KP5,
    KEY_KP6,
    KEY_KPPLUS,
    KEY_KP1,
    KEY_KP2,
    KEY_KP3,
    KEY_KP0,
    KEY_KPDOT,
    KEY_ZENKAKUHANKAKU,
    KEY_102ND,
    KEY_F11,
    KEY_F12,
    KEY_RO,
    KEY_KATAKANA,
    KEY_HIRAGANA,
    KEY_HENKAN,
    KEY_KATAKANAHIRAGANA,
    KEY_MUHENKAN,
    KEY_KPJPCOMMA,
    KEY_KPENTER,
    KEY_RIGHTCTRL,
    KEY_KPSLASH,
    KEY_SYSRQ,
    KEY_RIGHTALT,
    KEY_LINEFEED,
    KEY_HOME,
    KEY_UP,
    KEY_PAGEUP,
    KEY_LEFT,
    KEY_RIGHT,
    KEY_END,
    KEY_DOWN,
    KEY_PAGEDOWN,
    KEY_INSERT,
    KEY_DELETE,
    KEY_MACRO,
    KEY_MUTE,
    KEY_VOLUMEDOWN,
    KEY_VOLUMEUP,
    KEY_POWER,
    KEY_KPEQUAL,
    KEY_KPPLUSMINUS,
    KEY_PAUSE,
    KEY_SCALE,
    KEY_KPCOMMA,
    KEY_HANGEUL,
    KEY_HANJA,
    KEY_YEN,
    KEY_LEFTMETA,
    KEY_RIGHTMETA,
    KEY_COMPOSE,
    KEY_STOP,
    KEY_AGAIN,
    KEY_PROPS,
    KEY_UNDO,
    KEY_FRONT,
    KEY_COPY,
    KEY_OPEN,
    KEY_PASTE,
    KEY_FIND,
    KEY_CUT,
    KEY_HELP,
    KEY_MENU,
    KEY_CALC,
    KEY_SETUP,
    KEY_SLEEP,
    KEY_WAKEUP,
    KEY_FILE,
    KEY_SENDFILE,
    KEY_DELETEFILE,
    KEY_XFER,
    KEY_PROG1,
    KEY_PROG2,
    KEY_WWW,
    KEY_MSDOS,
    KEY_COFFEE,
    KEY_ROTATE_DISPLAY,
    KEY_CYCLEWINDOWS,
    KEY_MAIL,
    KEY_BOOKMARKS,
    KEY_COMPUTER,
    KEY_BACK,
    KEY_FORWARD,
    KEY_CLOSECD,
    KEY_EJECTCD,
    KEY_EJECTCLOSECD,
    KEY_NEXTSONG,
    KEY_PLAYPAUSE,
    KEY_PREVIOUSSONG,
    KEY_STOPCD,
    KEY_RECORD,
    KEY_REWIND,
    KEY_PHONE,
    KEY_ISO,
    KEY_CONFIG,
    KEY_HOMEPAGE,
    KEY_REFRESH,
    KEY_EXIT,
    KEY_MOVE,
    KEY_EDIT,
    KEY_SCROLLUP,
    KEY_SCROLLDOWN,
    KEY_KPLEFTPAREN,
    KEY_KPRIGHTPAREN,
    KEY_NEW,
    KEY_REDO,
    KEY_F13,
    KEY_F14,
    KEY_F15,
    KEY_F16,
    KEY_F17,
    KEY_F18,
    KEY_F19,
    KEY_F20,
    KEY_F21,
    KEY_F22,
    KEY_F23,
    KEY_F24,
    KEY_PLAYCD,
    KEY_PAUSECD,
    KEY_PROG3,
    KEY_PROG4,
    KEY_DASHBOARD,
    KEY_SUSPEND,
    KEY_CLOSE,
    KEY_PLAY,
    KEY_FASTFORWARD,
    KEY_BASSBOOST,
    KEY_PRINT,
    KEY_HP,
    KEY_CAMERA,
    KEY_SOUND,
    KEY_QUESTION,
    KEY_EMAIL,
    KEY_CHAT,
    KEY_SEARCH,
    KEY_CONNECT,
    KEY_FINANCE,
    KEY_SPORT,
    KEY_SHOP,
    KEY_ALTERASE,
    KEY_CANCEL,
    KEY_BRIGHTNESSDOWN,
    KEY_BRIGHTNESSUP,
    KEY_MEDIA,
    KEY_SWITCHVIDEOMODE,
    KEY_KBDILLUMTOGGLE,
    KEY_KBDILLUMDOWN,
    KEY_KBDILLUMUP,
    KEY_SEND,
    KEY_REPLY,
    KEY_FORWARDMAIL,
    KEY_SAVE,
    KEY_DOCUMENTS,
    KEY_BATTERY,
    KEY_BLUETOOTH,
    KEY_WLAN,
    KEY_UWB,
    KEY_UNKNOWN,
    KEY_VIDEO_NEXT,
    KEY_VIDEO_PREV,
    KEY_BRIGHTNESS_CYCLE,
    KEY_BRIGHTNESS_AUTO,
    KEY_DISPLAY_OFF,
    KEY_WWAN,
    KEY_RFKILL,
    KEY_MICMUTE,
    KEY_OK,
    KEY_SELECT,
    KEY_GOTO,
    KEY_CLEAR,
    KEY_POWER2,
    KEY_OPTION,
    KEY_INFO,
    KEY_TIME,
    KEY_VENDOR,
    KEY_ARCHIVE,
    KEY_PROGRAM,
    KEY_CHANNEL,
    KEY_FAVORITES,
    KEY_EPG,
    KEY_PVR,
    KEY_MHP,
    KEY_LANGUAGE,
    KEY_TITLE,
    KEY_SUBTITLE,
    KEY_ANGLE,
    KEY_ZOOM,
    KEY_MODE,
    KEY_KEYBOARD,
    KEY_SCREEN,
    KEY_PC,
    KEY_TV,
    KEY_TV2,
    KEY_VCR,
    KEY_VCR2,
    KEY_SAT,
    KEY_SAT2,
    KEY_CD,
    KEY_TAPE,
    KEY_RADIO,
    KEY_TUNER,
    KEY_PLAYER,
    KEY_TEXT,
    KEY_DVD,
    KEY_AUX,
    KEY_MP3,
    KEY_AUDIO,
    KEY_VIDEO,
    KEY_DIRECTORY,
    KEY_LIST,
    KEY_MEMO,
    KEY_CALENDAR,
    KEY_RED,
    KEY_GREEN,
    KEY_YELLOW,
    KEY_BLUE,
    KEY_CHANNELUP,
    KEY_CHANNELDOWN,
    KEY_FIRST,
    KEY_LAST,
    KEY_AB,
    KEY_NEXT,
    KEY_RESTART,
    KEY_SLOW,
    KEY_SHUFFLE,
    KEY_BREAK,
    KEY_PREVIOUS,
    KEY_DIGITS,
    KEY_TEEN,
    KEY_TWEN,
    KEY_VIDEOPHONE,
    KEY_GAMES,
    KEY_ZOOMIN,
    KEY_ZOOMOUT,
    KEY_ZOOMRESET,
    KEY_WORDPROCESSOR,
    KEY_EDITOR,
    KEY_SPREADSHEET,
    KEY_GRAPHICSEDITOR,
    KEY_PRESENTATION,
    KEY_DATABASE,
    KEY_NEWS,
    KEY_VOICEMAIL,
    KEY_ADDRESSBOOK,
    KEY_MESSENGER,
    KEY_DISPLAYTOGGLE,
    KEY_SPELLCHECK,
    KEY_LOGOFF,
    KEY_DOLLAR,
    KEY_EURO,
    KEY_FRAMEBACK,
    KEY_FRAMEFORWARD,
    KEY_CONTEXT_MENU,
    KEY_MEDIA_REPEAT,
    KEY_10CHANNELSUP,
    KEY_10CHANNELSDOWN,
    KEY_IMAGES,
    KEY_DEL_EOL,
    KEY_DEL_EOS,
    KEY_INS_LINE,
    KEY_DEL_LINE,
    KEY_FN,
    KEY_FN_ESC,
    KEY_FN_F1,
    KEY_FN_F2,
    KEY_FN_F3,
    KEY_FN_F4,
    KEY_FN_F5,
    KEY_FN_F6,
    KEY_FN_F7,
    KEY_FN_F8,
    KEY_FN_F9,
    KEY_FN_F10,
    KEY_FN_F11,
    KEY_FN_F12,
    KEY_FN_1,
    KEY_FN_2,
    KEY_FN_D,
    KEY_FN_E,
    KEY_FN_F,
    KEY_FN_S,
    KEY_FN_B,
    KEY_BRL_DOT1,
    KEY_BRL_DOT2,
    KEY_BRL_DOT3,
    KEY_BRL_DOT4,
    KEY_BRL_DOT5,
    KEY_BRL_DOT6,
    KEY_BRL_DOT7,
    KEY_BRL_DOT8,
    KEY_BRL_DOT9,
    KEY_BRL_DOT10,
    KEY_NUMERIC_0,
    KEY_NUMERIC_1,
    KEY_NUMERIC_2,
    KEY_NUMERIC_3,
    KEY_NUMERIC_4,
    KEY_NUMERIC_5,
    KEY_NUMERIC_6,
    KEY_NUMERIC_7,
    KEY_NUMERIC_8,
    KEY_NUMERIC_9,
    KEY_NUMERIC_STAR,
    KEY_NUMERIC_POUND,
    KEY_NUMERIC_A,
    KEY_NUMERIC_B,
    KEY_NUMERIC_C,
    KEY_NUMERIC_D,
    KEY_CAMERA_FOCUS,
    KEY_WPS_BUTTON,
    KEY_TOUCHPAD_TOGGLE,
    KEY_TOUCHPAD_ON,
    KEY_TOUCHPAD_OFF,
    KEY_CAMERA_ZOOMIN,
    KEY_CAMERA_ZOOMOUT,
    KEY_CAMERA_UP,
    KEY_CAMERA_DOWN,
    KEY_CAMERA_LEFT,
    KEY_CAMERA_RIGHT,
    KEY_ATTENDANT_ON,
    KEY_ATTENDANT_OFF,
    KEY_ATTENDANT_TOGGLE,
    KEY_LIGHTS_TOGGLE,
    KEY_ALS_TOGGLE,
    KEY_BUTTONCONFIG,
    KEY_TASKMANAGER,
    KEY_JOURNAL,
    KEY_CONTROLPANEL,
    KEY_APPSELECT,
    KEY_SCREENSAVER,
    KEY_VOICECOMMAND,
    KEY_BRIGHTNESS_MIN,
    KEY_BRIGHTNESS_MAX,
    KEY_KBDINPUTASSIST_PREV,
    KEY_KBDINPUTASSIST_NEXT,
    KEY_KBDINPUTASSIST_PREVGROUP,
    KEY_KBDINPUTASSIST_NEXTGROUP,
    KEY_KBDINPUTASSIST_ACCEPT,
    KEY_KBDINPUTASSIST_CANCEL,
    KEY_RIGHT_UP,
    KEY_RIGHT_DOWN,
    KEY_LEFT_UP,
    KEY_LEFT_DOWN,
    KEY_ROOT_MENU,
    KEY_MEDIA_TOP_MENU,
    KEY_NUMERIC_11,
    KEY_NUMERIC_12,
    KEY_AUDIO_DESC,
    KEY_3D_MODE,
    KEY_NEXT_FAVORITE,
    KEY_STOP_RECORD,
    KEY_PAUSE_RECORD,
    KEY_VOD,
    KEY_UNMUTE,
    KEY_FASTREVERSE,
    KEY_SLOWREVERSE,
    KEY_DATA,
    // KEY_MAX,
];

pub static ALL_BUTTONS: &[evdev_rs::enums::EV_KEY] = &[
    BTN_0,
    BTN_1,
    BTN_2,
    BTN_3,
    BTN_4,
    BTN_5,
    BTN_6,
    BTN_7,
    BTN_8,
    BTN_9,
    BTN_LEFT,
    BTN_RIGHT,
    BTN_MIDDLE,
    BTN_SIDE,
    BTN_EXTRA,
    BTN_FORWARD,
    BTN_BACK,
    BTN_TASK,
    BTN_TRIGGER,
    BTN_THUMB,
    BTN_THUMB2,
    BTN_TOP,
    BTN_TOP2,
    BTN_PINKIE,
    BTN_BASE,
    BTN_BASE2,
    BTN_BASE3,
    BTN_BASE4,
    BTN_BASE5,
    BTN_BASE6,
    BTN_DEAD,
    BTN_SOUTH,
    BTN_EAST,
    BTN_C,
    BTN_NORTH,
    BTN_WEST,
    BTN_Z,
    BTN_TL,
    BTN_TR,
    BTN_TL2,
    BTN_TR2,
    BTN_SELECT,
    BTN_START,
    BTN_MODE,
    BTN_THUMBL,
    BTN_THUMBR,
    // TODO figure out why this breaks mouse setups
    // BTN_TOOL_PEN,
    BTN_TOOL_RUBBER,
    BTN_TOOL_BRUSH,
    BTN_TOOL_PENCIL,
    BTN_TOOL_AIRBRUSH,
    BTN_TOOL_FINGER,
    BTN_TOOL_MOUSE,
    BTN_TOOL_LENS,
    BTN_TOOL_QUINTTAP,
    BTN_TOUCH,
    BTN_STYLUS,
    BTN_STYLUS2,
    BTN_TOOL_DOUBLETAP,
    BTN_TOOL_TRIPLETAP,
    BTN_TOOL_QUADTAP,
    BTN_GEAR_DOWN,
    BTN_GEAR_UP,
    BTN_DPAD_UP,
    BTN_DPAD_DOWN,
    BTN_DPAD_LEFT,
    BTN_DPAD_RIGHT,
    BTN_TRIGGER_HAPPY1,
    BTN_TRIGGER_HAPPY2,
    BTN_TRIGGER_HAPPY3,
    BTN_TRIGGER_HAPPY4,
    BTN_TRIGGER_HAPPY5,
    BTN_TRIGGER_HAPPY6,
    BTN_TRIGGER_HAPPY7,
    BTN_TRIGGER_HAPPY8,
    BTN_TRIGGER_HAPPY9,
    BTN_TRIGGER_HAPPY10,
    BTN_TRIGGER_HAPPY11,
    BTN_TRIGGER_HAPPY12,
    BTN_TRIGGER_HAPPY13,
    BTN_TRIGGER_HAPPY14,
    BTN_TRIGGER_HAPPY15,
    BTN_TRIGGER_HAPPY16,
    BTN_TRIGGER_HAPPY17,
    BTN_TRIGGER_HAPPY18,
    BTN_TRIGGER_HAPPY19,
    BTN_TRIGGER_HAPPY20,
    BTN_TRIGGER_HAPPY21,
    BTN_TRIGGER_HAPPY22,
    BTN_TRIGGER_HAPPY23,
    BTN_TRIGGER_HAPPY24,
    BTN_TRIGGER_HAPPY25,
    BTN_TRIGGER_HAPPY26,
    BTN_TRIGGER_HAPPY27,
    BTN_TRIGGER_HAPPY28,
    BTN_TRIGGER_HAPPY29,
    BTN_TRIGGER_HAPPY30,
    BTN_TRIGGER_HAPPY31,
    BTN_TRIGGER_HAPPY32,
    BTN_TRIGGER_HAPPY33,
    BTN_TRIGGER_HAPPY34,
    BTN_TRIGGER_HAPPY35,
    BTN_TRIGGER_HAPPY36,
    BTN_TRIGGER_HAPPY37,
    BTN_TRIGGER_HAPPY38,
    BTN_TRIGGER_HAPPY39,
    BTN_TRIGGER_HAPPY40,
];

pub static ALL_REL: &[evdev_rs::enums::EV_REL] = &[
    REL_X, REL_Y, REL_Z, REL_RX, REL_RY, REL_RZ, REL_HWHEEL, REL_DIAL, REL_WHEEL, REL_MISC,
    // REL_MAX,
];

pub static ALL_ABS: &[evdev_rs::enums::EV_ABS] = &[
    ABS_X,
    ABS_Y,
    ABS_Z,
    ABS_RX,
    ABS_RY,
    ABS_RZ,
    ABS_THROTTLE,
    ABS_RUDDER,
    ABS_WHEEL,
    ABS_GAS,
    ABS_BRAKE,
    ABS_HAT0X,
    ABS_HAT0Y,
    ABS_HAT1X,
    ABS_HAT1Y,
    ABS_HAT2X,
    ABS_HAT2Y,
    ABS_HAT3X,
    ABS_HAT3Y,
    ABS_PRESSURE,
    ABS_DISTANCE,
    ABS_TILT_X,
    ABS_TILT_Y,
    ABS_TOOL_WIDTH,
    ABS_VOLUME,
    ABS_MISC,
    ABS_MT_SLOT,
    ABS_MT_TOUCH_MAJOR,
    ABS_MT_TOUCH_MINOR,
    ABS_MT_WIDTH_MAJOR,
    ABS_MT_WIDTH_MINOR,
    ABS_MT_ORIENTATION,
    ABS_MT_POSITION_X,
    ABS_MT_POSITION_Y,
    ABS_MT_TOOL_TYPE,
    ABS_MT_BLOB_ID,
    ABS_MT_TRACKING_ID,
    ABS_MT_PRESSURE,
    ABS_MT_DISTANCE,
    ABS_MT_TOOL_X,
    ABS_MT_TOOL_Y,
    // ABS_MAX,
];

/// Extra human-friendly key names (beyond the evdev names, which always work with or without the `key_` prefix).
/// Names are matched case-insensitively, and `_`/`-` are ignored (`Page-Down` == `page_down` == `pagedown`).
/// Modifier names come from [`crate::modifier::HARDWARE_MODIFIERS`] and [`crate::modifier::MODIFIER_KINDS`]
/// (side-less names such as `ctrl` resolve to the left key).
pub static KEY_ALIASES: &[(&str, evdev_rs::enums::EV_KEY)] = &[
    ("escape", KEY_ESC),
    ("return", KEY_ENTER),
    ("del", KEY_DELETE),
    ("ins", KEY_INSERT),
    ("pgup", KEY_PAGEUP),
    ("page_up", KEY_PAGEUP),
    ("pgdn", KEY_PAGEDOWN),
    ("page_down", KEY_PAGEDOWN),
    ("bksp", KEY_BACKSPACE),
    ("caps", KEY_CAPSLOCK),
    ("print_screen", KEY_SYSRQ),
    ("prtsc", KEY_SYSRQ),
    ("kp_0", KEY_KP0),
    ("kp_1", KEY_KP1),
    ("kp_2", KEY_KP2),
    ("kp_3", KEY_KP3),
    ("kp_4", KEY_KP4),
    ("kp_5", KEY_KP5),
    ("kp_6", KEY_KP6),
    ("kp_7", KEY_KP7),
    ("kp_8", KEY_KP8),
    ("kp_9", KEY_KP9),
    ("keypad_0", KEY_KP0),
    ("keypad_1", KEY_KP1),
    ("keypad_2", KEY_KP2),
    ("keypad_3", KEY_KP3),
    ("keypad_4", KEY_KP4),
    ("keypad_5", KEY_KP5),
    ("keypad_6", KEY_KP6),
    ("keypad_7", KEY_KP7),
    ("keypad_8", KEY_KP8),
    ("keypad_9", KEY_KP9),
    ("left_brace", KEY_LEFTBRACE),
    ("right_brace", KEY_RIGHTBRACE),
];

/// Every EV_KEY code known to evdev with its evdev name (`"KEY_A"`, `"BTN_LEFT"`).
pub fn all_ev_keys() -> impl Iterator<Item = (evdev_rs::enums::EV_KEY, String)> {
    (0..0x300u32)
        .filter_map(evdev_rs::enums::int_to_ev_key)
        // the end marker of the kernel's list, not a key
        .filter(|k| *k != evdev_rs::enums::EV_KEY::KEY_MAX)
        .map(|k| (k, format!("{k:?}")))
}

/// All alias names (not evdev names) with their key, in a stable order: modifiers first, then [`KEY_ALIASES`].
pub fn key_alias_list() -> Vec<(&'static str, Key)> {
    use crate::modifier::{HARDWARE_MODIFIERS, MODIFIER_KINDS};
    let mut out = vec![];
    for hw in HARDWARE_MODIFIERS.iter() {
        for name in hw.names {
            out.push((*name, Key::from(hw.key)));
        }
    }
    for kind in MODIFIER_KINDS.iter() {
        for name in kind.names {
            out.push((*name, kind.kind.left().key()));
        }
    }
    for (name, key) in KEY_ALIASES {
        out.push((*name, Key::from(*key)));
    }
    out
}

/// Normalized name -> key. Contains the evdev names (with and without the `key_` prefix) and all aliases.
pub(crate) static KEY_NAME_TABLE: std::sync::LazyLock<HashMap<String, Key>> = std::sync::LazyLock::new(|| {
    use crate::modifier::normalize_name;
    let mut m = HashMap::new();
    for (key, name) in all_ev_keys() {
        let key = Key::from(key);
        let norm = normalize_name(&name);
        if let Some(short) = norm.strip_prefix("key") {
            m.entry(short.to_string()).or_insert(key);
        }
        m.entry(norm).or_insert(key);
    }
    for (name, key) in key_alias_list() {
        m.insert(normalize_name(name), key);
    }
    m
});

/// Resolves a key name (evdev name or alias). Case-insensitive; `_` and `-` are ignored. Does not consult the
/// keyboard layout (single characters are resolved through xkb by the parser before this is tried).
pub fn key_from_name(name: &str) -> Option<Key> {
    KEY_NAME_TABLE.get(&crate::modifier::normalize_name(name)).copied()
}

/// Up to `n` known key names close to `name` (edit distance), for error messages.
pub fn suggest_key_names(name: &str, n: usize) -> Vec<String> {
    use crate::modifier::normalize_name;
    let norm = normalize_name(name);
    // no key name is this long: suggestions would be noise and cost O(len) per candidate (the input may come
    // from a callback's return value, so this runs on a node's task)
    if norm.is_empty() || norm.chars().count() > 32 {
        return vec![];
    }
    let len = norm.chars().count();
    let max = (len / 3).max(1) + 1;
    // One entry per key (shown under its canonical name), ranked by its closest spelling.
    let mut best: Vec<(usize, String)> = vec![];
    let mut push = |spelling: &str, key: Key| {
        let other = normalize_name(spelling);
        // the edit distance is at least the length difference
        if other.chars().count().abs_diff(len) > max {
            return;
        }
        let d = levenshtein(&norm, &other);
        if d > max {
            return;
        }
        let canonical = key.canonical_name();
        match best.iter_mut().find(|(_, c)| *c == canonical) {
            Some(entry) => entry.0 = entry.0.min(d),
            None => best.push((d, canonical)),
        }
    };
    for (alias, key) in key_alias_list() {
        push(alias, key);
    }
    for (key, _) in all_ev_keys() {
        let key = Key::from(key);
        push(&key.canonical_name(), key);
    }
    best.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.len().cmp(&b.1.len())).then(a.1.cmp(&b.1)));
    best.into_iter().take(n).map(|(_, s)| s).collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// JSON dump of the key table for the docs (`ValidKeysTable`): a list of
/// `{"evdev": "KEY_A", "code": 30, "name": "a", "aliases": [...]}`, `name` being [`Key::canonical_name`].
pub fn key_table_json() -> String {
    let aliases = key_alias_list();
    let entries: Vec<serde_json::Value> = all_ev_keys()
        .map(|(key, evdev)| {
            let k = Key::from(key);
            let canonical = k.canonical_name();
            let mut names: Vec<String> = aliases
                .iter()
                .filter(|(_, ak)| *ak == k)
                .map(|(n, _)| n.to_string())
                .filter(|n| *n != canonical)
                .collect();
            names.dedup();
            serde_json::json!({ "evdev": evdev, "code": key as u32, "name": canonical, "aliases": names })
        })
        .collect();
    serde_json::to_string_pretty(&entries).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modifier::normalize_name;

    #[test]
    fn evdev_names_do_not_collide_after_normalization() {
        let mut seen: HashMap<String, String> = HashMap::new();
        for (_, name) in all_ev_keys() {
            let norm = normalize_name(&name);
            if let Some(prev) = seen.insert(norm.clone(), name.clone()) {
                panic!("{prev} and {name} both normalize to {norm}");
            }
        }
        // short forms (without key_) must not collide with other keys either
        for (key, name) in all_ev_keys() {
            if let Some(short) = normalize_name(&name).strip_prefix("key") {
                if let Some(other) = seen.get(short) {
                    panic!("short name of {name} collides with {other}");
                }
                assert_eq!(key_from_name(short), Some(Key::from(key)), "{name}");
            }
            assert_eq!(key_from_name(&name), Some(Key::from(key)), "{name}");
        }
    }

    #[test]
    fn aliases_resolve_to_their_key() {
        for (alias, key) in key_alias_list() {
            assert_eq!(key_from_name(alias), Some(key), "{alias}");
            // an alias must not shadow a different evdev key
            let norm = normalize_name(alias);
            for (ev, name) in all_ev_keys() {
                let n = normalize_name(&name);
                if n == norm || n.strip_prefix("key") == Some(norm.as_str()) {
                    assert_eq!(Key::from(ev), key, "alias {alias} shadows {name}");
                }
            }
        }
    }

    #[test]
    fn specific_aliases() {
        use evdev_rs::enums::EV_KEY::*;
        let cases: &[(&str, evdev_rs::enums::EV_KEY)] = &[
            ("LEFT_CTRL", KEY_LEFTCTRL),
            ("left_ctrl", KEY_LEFTCTRL),
            ("left-ctrl", KEY_LEFTCTRL),
            ("lctrl", KEY_LEFTCTRL),
            ("right_ctrl", KEY_RIGHTCTRL),
            ("left_shift", KEY_LEFTSHIFT),
            ("right_shift", KEY_RIGHTSHIFT),
            ("left_alt", KEY_LEFTALT),
            ("right_alt", KEY_RIGHTALT),
            ("altgr", KEY_RIGHTALT),
            ("left_meta", KEY_LEFTMETA),
            ("right_meta", KEY_RIGHTMETA),
            ("super", KEY_LEFTMETA),
            ("win", KEY_LEFTMETA),
            ("meta", KEY_LEFTMETA),
            ("ctrl", KEY_LEFTCTRL),
            ("control", KEY_LEFTCTRL),
            ("shift", KEY_LEFTSHIFT),
            ("alt", KEY_LEFTALT),
            ("return", KEY_ENTER),
            ("enter", KEY_ENTER),
            ("del", KEY_DELETE),
            ("delete", KEY_DELETE),
            ("ins", KEY_INSERT),
            ("pgup", KEY_PAGEUP),
            ("PgDn", KEY_PAGEDOWN),
            ("page_down", KEY_PAGEDOWN),
            ("kp_1", KEY_KP1),
            ("kp1", KEY_KP1),
            ("KEYPAD_9", KEY_KP9),
            ("esc", KEY_ESC),
            ("escape", KEY_ESC),
            ("btn_left", BTN_LEFT),
            ("BTN_FORWARD", BTN_FORWARD),
            ("key_a", KEY_A),
            ("f13", KEY_F13),
        ];
        for (name, key) in cases {
            assert_eq!(key_from_name(name), Some(Key::from(*key)), "{name}");
        }
        assert_eq!(key_from_name("notakey"), None);
    }

    #[test]
    fn canonical_names_round_trip() {
        for (key, _) in all_ev_keys() {
            let k = Key::from(key);
            assert_eq!(key_from_name(&k.canonical_name()), Some(k), "{}", k.canonical_name());
        }
    }

    #[test]
    fn suggestions() {
        let s = suggest_key_names("pagedwn", 3);
        assert!(s.iter().any(|x| normalize_name(x) == "pagedown"), "{s:?}");
        let s = suggest_key_names("lft_ctrl", 3);
        assert!(s.iter().any(|x| x == "left_ctrl"), "{s:?}");
    }

    #[test]
    fn a_default_writer_can_send_every_key() {
        let missing: Vec<_> =
            all_ev_keys().filter(|(k, name)| name.starts_with("KEY_") && !ALL_KEYS.contains(k)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn every_key_but_the_end_marker_has_a_name() {
        use evdev_rs::enums::EV_KEY::*;
        assert_eq!(key_from_name("brightness_max"), Some(KEY_BRIGHTNESS_MAX.into()));
        assert!(all_ev_keys().any(|(k, _)| k == KEY_BRIGHTNESS_MAX));
        assert!(all_ev_keys().all(|(k, _)| k != KEY_MAX));
        assert_eq!(key_from_name("max"), None);
    }

    /// Writes the docs key table: `MAP2_KEY_TABLE_JSON=/path/keys.json cargo test key_table_json_dump -- --ignored`
    #[test]
    #[ignore]
    fn key_table_json_dump() {
        let path = std::env::var("MAP2_KEY_TABLE_JSON").expect("set MAP2_KEY_TABLE_JSON");
        std::fs::write(path, key_table_json()).unwrap();
    }
}
