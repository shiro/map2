use std::collections::HashMap;
use std::convert::TryInto;
use std::io::{Seek, SeekFrom, Write};
use std::os::fd::AsFd;

use crate::python::*;
use anyhow::{Result, anyhow};
use itertools::Itertools;
use pyo3::types::PyDict;
use tempfile::tempfile;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::KeymapFormat::XkbV1;
use wayland_client::protocol::wl_seat;
use wayland_client::{Connection, EventQueue};
use wayland_client::{Dispatch, QueueHandle, protocol::wl_registry};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wl_seat::WlSeat;
use xkeysym::Keysym;
use zwp_virtual_keyboard_manager_v1::Event as KeyboardManagerEvent;

/// Types arbitrary text (any Unicode character) through the Wayland virtual-keyboard protocol
/// (`zwp_virtual_keyboard_v1`, wlroots compositors such as Sway and Hyprland). Raises
/// `map2.BackendUnavailable` where the protocol isn't available.
#[pyclass(module = "map2")]
pub struct VirtualWriter {
    /// callbacks on several threads may type at the same time
    keyboard: std::sync::Mutex<VirtualKeyboard>,
}

#[pymethods]
impl VirtualWriter {
    #[new]
    #[pyo3(signature = (**kwargs))]
    pub fn new(kwargs: Option<PyBound<PyDict>>) -> PyResult<Self> {
        let options: HashMap<String, Bound<PyAny>> = match kwargs {
            Some(py_dict) => py_dict.extract()?,
            None => HashMap::new(),
        };
        crate::conversions::check_kwargs(&options, &[], "VirtualWriter")?;
        let keyboard = VirtualKeyboard::new()?;
        Ok(Self { keyboard: keyboard.into() })
    }

    /// Types `val` through the compositor's virtual-keyboard protocol. Connects again if the compositor was restarted.
    pub fn send(&self, py: Python, val: String) -> PyResult<()> {
        py.allow_threads(|| {
            // threads wait for this lock without the GIL, so taking the GIL for an error is fine
            let mut keyboard = crate::node_util::lock(&self.keyboard);
            if keyboard.event_queue.roundtrip(&mut AppData).is_err() {
                *keyboard = VirtualKeyboard::new()?;
            }
            keyboard.send(&val).map_err(|err| {
                crate::error::map2_err(crate::error::Map2Exc::Error, format!("VirtualWriter.send failed: {err:#}"))
            })
        })
    }
}

struct AppData;

#[derive(Debug, Clone, Copy)]
enum KeyState {
    Pressed = 1,
    Released = 0,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for AppData {
    fn event(
        _state: &mut AppData,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qhandle: &QueueHandle<AppData>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for AppData {
    fn event(
        _state: &mut AppData,
        _proxy: &WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<AppData>,
    ) {
    }
}

impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for AppData {
    fn event(
        _state: &mut AppData,
        _proxy: &ZwpVirtualKeyboardManagerV1,
        _event: KeyboardManagerEvent,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<AppData>,
    ) {
    }
}

impl Dispatch<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, ()> for AppData {
    fn event(
        _state: &mut AppData,
        _proxy: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
        _event: zwp_virtual_keyboard_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<AppData>,
    ) {
    }
}

struct VirtualKeyboard {
    // kept alive for the lifetime of the virtual keyboard
    _con: Connection,
    _keyboard_manager: ZwpVirtualKeyboardManagerV1,
    keyboard: ZwpVirtualKeyboardV1,
    event_queue: EventQueue<AppData>,
}

impl VirtualKeyboard {
    pub fn new() -> PyResult<Self> {
        use crate::error::backend_unavailable;
        const NEEDS: &str = "VirtualWriter needs a Wayland compositor with the zwp_virtual_keyboard_v1 protocol \
                             (wlroots-based compositors such as Sway or Hyprland); use map2.Writer otherwise";

        let con = Connection::connect_to_env()
            .map_err(|err| backend_unavailable(format!("cannot connect to the Wayland compositor ({err}); {NEEDS}")))?;
        let (globals, mut event_queue) = registry_queue_init::<AppData>(&con)
            .map_err(|err| backend_unavailable(format!("Wayland registry error ({err}); {NEEDS}")))?;
        event_queue.roundtrip(&mut AppData).map_err(|err| backend_unavailable(format!("Wayland error: {err}")))?;

        let seat: WlSeat = globals
            .bind(&event_queue.handle(), 7..=8, ())
            .map_err(|err| backend_unavailable(format!("the compositor has no usable wl_seat ({err}); {NEEDS}")))?;
        let keybaord_manager: ZwpVirtualKeyboardManagerV1 =
            globals.bind(&event_queue.handle(), 1..=1, ()).map_err(|err| {
                backend_unavailable(format!("the compositor does not support zwp_virtual_keyboard_v1 ({err}); {NEEDS}"))
            })?;
        let keyboard = keybaord_manager.create_virtual_keyboard(&seat, &event_queue.handle(), ());

        event_queue.roundtrip(&mut AppData).map_err(|err| backend_unavailable(format!("Wayland error: {err}")))?;

        Ok(Self { _con: con, keyboard, _keyboard_manager: keybaord_manager, event_queue })
    }

    pub fn send(&mut self, input: &str) -> Result<()> {
        let keysyms = keysyms(input);
        if keysyms.is_empty() {
            return Ok(());
        }

        let mut keymap: HashMap<Keysym, u32> = HashMap::new();
        for keysym in &keysyms {
            let idx = keymap.len() as u32;
            keymap.entry(*keysym).or_insert(idx);
        }

        init_virtual_keyboard(&self.keyboard, &keymap)?;

        for keysym in &keysyms {
            let key_idx = keymap[keysym] + 1;

            self.keyboard.key(0, key_idx, KeyState::Pressed as u32);
            self.event_queue.roundtrip(&mut AppData)?;

            self.keyboard.key(0, key_idx, KeyState::Released as u32);
            self.event_queue.roundtrip(&mut AppData)?;
        }
        Ok(())
    }
}

/// One keysym per code point: flags, joined emoji and combining accents consist of several. A line break is Return, as
/// in key sequences: its own keysym, Linefeed, is a key that most applications ignore.
fn keysyms(input: &str) -> Vec<Keysym> {
    let input = input.replace("\r\n", "\n").replace('\n', "\r");
    input.chars().map(|c| xkbcommon::xkb::utf32_to_keysym(c as u32)).collect()
}

/// The name of a keysym in a keymap. Unicode keysyms go by number: the compositor's xkbcommon may not know newer names.
fn keysym_name(key: &Keysym) -> String {
    match key.name().filter(|_| key.raw() < 0x100_0000) {
        Some(name) => name[3..].to_string(),
        None => format!("U{:X}", key.raw() & 0xFF_FFFF),
    }
}

fn init_virtual_keyboard(keyboard: &ZwpVirtualKeyboardV1, keymap: &HashMap<Keysym, u32>) -> Result<()> {
    let mut keymap_file = tempfile().map_err(|_| anyhow!("unable to create temporary file"))?;

    keymap_file.write_all("xkb_keymap {\n".as_bytes())?;
    keymap_file.write_all("xkb_keycodes \"(unnamed)\" {\n".as_bytes())?;
    keymap_file.write_all("minimum = 8;\n".as_bytes())?;
    keymap_file.write_all(format!("maximum = {};\n", keymap.len() + 8 + 1).as_bytes())?;

    for i in 0..keymap.len() {
        keymap_file.write_all(format!("<K{}> = {};\n", i + 1, i + 8 + 1).as_bytes())?;
    }

    keymap_file.write_all("};\n".as_bytes())?;

    keymap_file.write_all("xkb_types \"(unnamed)\" { include \"complete\" };\n".as_bytes())?;
    keymap_file.write_all("xkb_compatibility \"(unnamed)\" { include \"complete\" };\n".as_bytes())?;

    keymap_file.write_all("xkb_symbols \"(unnamed)\" {\n".as_bytes())?;

    for (key, idx) in keymap.iter().sorted() {
        keymap_file.write_all(format!("key <K{}> {{[", idx + 1).as_bytes())?;

        keymap_file.write_all(keysym_name(key).as_bytes())?;

        keymap_file.write_all("]};\n".as_bytes())?;
    }

    keymap_file.write_all("};\n".as_bytes())?;
    keymap_file.write_all("};\n".as_bytes())?;
    // compositors map the file and read it as a C string
    keymap_file.write_all(b"\0")?;
    keymap_file.flush()?;

    keymap_file.seek(SeekFrom::Start(0))?;

    let keymap_fd = keymap_file.as_fd();
    let keymap_size: u32 = keymap_file.metadata()?.len().try_into()?;

    keyboard.keymap(XkbV1 as u32, keymap_fd, keymap_size);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_point_is_typed() {
        let names = |s: &str| keysyms(s).iter().map(keysym_name).collect::<Vec<_>>();
        assert_eq!(names("aé\r\n\n\t"), ["a", "eacute", "Return", "Return", "Tab"]);
        assert_eq!(names("e\u{301}"), ["e", "U301"]);
        assert_eq!(names("🇯🇵"), ["U1F1EF", "U1F1F5"]);
        assert_eq!(names("👩\u{200d}💻"), ["U1F469", "U200D", "U1F4BB"]);
        assert_eq!(names("\u{10fffd}"), ["U10FFFD"]);
        for (key, name) in keysyms("e\u{301}👩é\n").iter().zip(names("e\u{301}👩é\n")) {
            assert_eq!(xkbcommon::xkb::keysym_from_name(&name, 0), *key, "{name}");
        }
    }
}
