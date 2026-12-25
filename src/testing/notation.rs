//! Layout-independent event notation used by `map2.testing.ev()` and the Rust tests.
//!
//! ```text
//! events := item (WS item)*
//! item   := '+' key        down   (value 1)
//!         | '-' key        up     (value 0)
//!         | '=' key        repeat (value 2)
//!         | key            tap    (= +key -key)
//!         | TYPE ':' CODE ':' INT   any event, e.g. rel:x:-15, abs:hat0x:1, msc:scan:4
//!         | '|'            SYN_REPORT
//! key    := map2 key/button name (as in `pressed_keys`), case-insensitive, `_`/`-` interchangeable, aliases
//!           accepted: a, left_ctrl, left_meta, btn_left
//!         | '&' name       a virtual modifier (registered on first use): &nav
//!         | '%' name       a virtual key (registered on first use): %launch
//! ```
//!
//! Deliberately not map2's key-sequence parser: no layout, no circular oracle.

use evdev_rs::enums::{EV_SYN, EventCode, EventType};
use evdev_rs::{InputEvent as EvdevInputEvent, TimeVal};

fn mk(code: EventCode, value: i32) -> EvdevInputEvent {
    EvdevInputEvent::new(&TimeVal::new(0, 0), &code, value)
}

/// Resolve a key/button name (`a`, `left_ctrl`, `KEY_A`, `btn_left`) to an `EV_KEY` code, using the same name table
/// as the rest of the API, or `&name` / `%name` to a virtual modifier / key.
pub fn key_code(name: &str) -> Result<EventCode, String> {
    let name = name.trim();
    let mut chars = name.chars();
    if let Some(kind) = chars.next().and_then(crate::modifier::VirtualKind::from_sigil) {
        let id = crate::modifier::VirtualId::register(kind, chars.as_str()).map_err(|e| e.to_string())?;
        return Ok(id.key().event_code);
    }
    if name.is_empty() {
        return Err("empty key name".to_string());
    }
    match crate::key_defs::key_from_name(name) {
        Some(key) => match key.event_code {
            code @ EventCode::EV_KEY(_) => Ok(code),
            _ => Err(format!("'{name}' is not a key or button")),
        },
        None => {
            let hint = crate::key_defs::suggest_key_names(name, 1)
                .first()
                .map(|s| format!("; did you mean '{s}'?"))
                .unwrap_or_default();
            Err(format!("unknown key '{name}'{hint}"))
        }
    }
}

fn type_prefix(t: &EventType) -> String {
    let name = t.to_string(); // "EV_REL"
    name.strip_prefix("EV_").unwrap_or(&name).to_string()
}

fn generic(item: &str) -> Result<EvdevInputEvent, String> {
    let parts: Vec<&str> = item.split(':').collect();
    if parts.len() != 3 {
        return Err(format!("invalid event '{item}', expected TYPE:CODE:VALUE (e.g. rel:x:-15)"));
    }
    let tname = parts[0].trim().to_ascii_uppercase();
    let ev_type = EventType::from_str(&format!("EV_{}", tname.strip_prefix("EV_").unwrap_or(&tname)))
        .ok_or_else(|| format!("unknown event type '{}' in '{item}'", parts[0]))?;
    let prefix = type_prefix(&ev_type);
    let cname = parts[1].trim().to_ascii_uppercase();
    let code = if let Ok(n) = cname.parse::<u32>() {
        evdev_rs::util::int_to_event_code(ev_type as u32, n)
    } else if ev_type == EventType::EV_KEY {
        key_code(&cname)?
    } else {
        let full = if cname.starts_with(&format!("{prefix}_")) { cname.clone() } else { format!("{prefix}_{cname}") };
        EventCode::from_str(&ev_type, &full).ok_or_else(|| format!("unknown event code '{}' in '{item}'", parts[1]))?
    };
    let value: i32 = parts[2].trim().parse().map_err(|_| format!("invalid value '{}' in '{item}'", parts[2]))?;
    Ok(mk(code, value))
}

/// Parse the notation into events (timestamps zero).
pub fn parse(spec: &str) -> Result<Vec<EvdevInputEvent>, String> {
    let mut out = vec![];
    for item in spec.split_whitespace() {
        if item == "|" {
            out.push(mk(EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0));
            continue;
        }
        if item.contains(':') {
            out.push(generic(item)?);
            continue;
        }
        let (value, name) = match item.as_bytes()[0] {
            b'+' => (Some(1), &item[1..]),
            b'-' => (Some(0), &item[1..]),
            b'=' => (Some(2), &item[1..]),
            _ => (None, item),
        };
        let code = key_code(name)?;
        match value {
            Some(v) => out.push(mk(code, v)),
            None => {
                out.push(mk(code, 1));
                out.push(mk(code, 0));
            }
        }
    }
    Ok(out)
}

/// Render one event in the notation.
pub fn render_one(ev: &EvdevInputEvent) -> String {
    if let Some(id) = crate::modifier::VirtualId::from_event_code(&ev.event_code)
        && (0..=2).contains(&ev.value)
    {
        let sign = ["-", "+", "="][ev.value as usize];
        return format!("{sign}{}", id.display_name());
    }
    let code_name = ev.event_code.to_string();
    match ev.event_code {
        EventCode::EV_SYN(EV_SYN::SYN_REPORT) if ev.value == 0 => "|".to_string(),
        EventCode::EV_KEY(_) if !code_name.is_empty() && (0..=2).contains(&ev.value) => {
            let sign = match ev.value {
                0 => '-',
                1 => '+',
                _ => '=',
            };
            let name = match ev.event_code {
                EventCode::EV_KEY(k) => crate::key_primitives::Key::from(k).canonical_name(),
                _ => unreachable!(),
            };
            format!("{sign}{name}")
        }
        _ => {
            let (t, c) = evdev_rs::util::event_code_to_int(&ev.event_code);
            let ty = ev.event_type().map(|t| type_prefix(&t).to_ascii_lowercase()).unwrap_or_else(|| t.to_string());
            let prefix = format!("{}_", ty.to_ascii_uppercase());
            let code = if code_name.is_empty() {
                c.to_string()
            } else {
                code_name.strip_prefix(&prefix).unwrap_or(&code_name).to_ascii_lowercase()
            };
            format!("{ty}:{code}:{}", ev.value)
        }
    }
}

/// Render events space-separated (the exact inverse of [`parse`] for non-tap items).
pub fn render(evs: &[EvdevInputEvent]) -> String {
    evs.iter().map(render_one).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for s in
            ["+left_ctrl +a -a -left_ctrl", "=a", "+btn_left -btn_left", "rel:x:-15", "abs:hat0x:1", "|", "msc:scan:4"]
        {
            assert_eq!(render(&parse(s).unwrap()), s, "{s}");
        }
    }

    #[test]
    fn tap_and_aliases() {
        assert_eq!(render(&parse("a KEY_B").unwrap()), "+a -a +b -b");
        assert_eq!(render(&parse("+Left-Meta").unwrap()), "+left_meta");
        assert_eq!(render(&parse("key:a:1").unwrap()), "+a");
    }

    #[test]
    fn virtual_keys_and_modifiers() {
        assert_eq!(
            render(&parse("+&notation_mod a -&notation_mod =&notation_mod %notation_key").unwrap()),
            "+&notation_mod +a -a -&notation_mod =&notation_mod +%notation_key -%notation_key"
        );
        assert!(parse("+&Bad").unwrap_err().contains("invalid virtual modifier name '&Bad'"));
        assert!(parse("+%notation_mod").unwrap_err().contains("is already a virtual modifier"));
        assert!(parse("+&").unwrap_err().contains("invalid virtual modifier name"));
        // '@' is no longer special
        assert!(parse("+@nav").is_err());
    }

    #[test]
    fn errors() {
        assert!(parse("+notakey").unwrap_err().contains("notakey"));
        assert!(parse("+left_ctrll").unwrap_err().contains("did you mean"));
        assert!(parse("rel:x").is_err());
        assert!(parse("rel:x:abc").is_err());
        assert!(parse("foo:x:1").is_err());
    }
}
