//! KiCad's `kiapi.backplane.embed.SetReservedKeys` and `ET_RESERVED_KEY` (30):
//! host-reserved key chords forwarded as events outside dialogs.
use super::*;

pub(super) const SET: &str = "kiapi.backplane.embed.SetReservedKeys";

pub(crate) const MOD_ALT: u32 = 1;
pub(crate) const MOD_CONTROL: u32 = 2;
pub(crate) const MOD_SHIFT: u32 = 4;
pub(crate) const MOD_META: u32 = 8;
/// Matches `wxMOD_RAW_CONTROL` (`wx/defs.h:2595-2604`): distinct on macOS, aliased to `MOD_CONTROL` elsewhere.
#[cfg(target_os = "macos")]
pub(crate) const MOD_RAW_CONTROL: u32 = 16;
#[cfg(not(target_os = "macos"))]
pub(crate) const MOD_RAW_CONTROL: u32 = MOD_CONTROL;

const WXK_BACK: u32 = 8;
const WXK_TAB: u32 = 9;
const WXK_RETURN: u32 = 13;
const WXK_ESCAPE: u32 = 27;
const WXK_SPACE: u32 = 32;
const WXK_DELETE: u32 = 127;
const WXK_END: u32 = 312;
const WXK_HOME: u32 = 313;
const WXK_LEFT: u32 = 314;
const WXK_UP: u32 = 315;
const WXK_RIGHT: u32 = 316;
const WXK_DOWN: u32 = 317;
const WXK_INSERT: u32 = 322;
const WXK_F1: u32 = 340;
const WXK_PAGEUP: u32 = 366;
const WXK_PAGEDOWN: u32 = 367;

const KEY_NAMES: [(&str, u32); 17] = [
    ("Tab", WXK_TAB),
    ("Esc", WXK_ESCAPE),
    ("Escape", WXK_ESCAPE),
    ("Enter", WXK_RETURN),
    ("Return", WXK_RETURN),
    ("Space", WXK_SPACE),
    ("Backspace", WXK_BACK),
    ("Delete", WXK_DELETE),
    ("Del", WXK_DELETE),
    ("Insert", WXK_INSERT),
    ("Home", WXK_HOME),
    ("End", WXK_END),
    ("PageUp", WXK_PAGEUP),
    ("PageDown", WXK_PAGEDOWN),
    ("Left", WXK_LEFT),
    ("Up", WXK_UP),
    ("Right", WXK_RIGHT),
];
const KEY_DOWN: (&str, u32) = ("Down", WXK_DOWN);

/// A parsed and normalized host-reserved key chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    pub modifiers: u32,
    pub key_code: u32,
    pub text: String,
}

/// KiCad's default reserved chords (`BACKPLANE_EMBED` constructor).
pub(crate) fn defaults() -> Vec<Chord> {
    ["Ctrl+K", "Ctrl+J", "Ctrl+Tab", "Ctrl+Shift+Tab", "Ctrl+`"]
        .into_iter()
        .map(|s| parse_chord(s).expect("default reserved chord must parse"))
        .collect()
}

/// Parse a chord using KiCad 17.4 `BACKPLANE_EMBED::ParseChord` syntax.
pub(crate) fn parse_chord(chord: &str) -> Option<Chord> {
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0usize;
    while start < chord.len() {
        let rest = &chord[start..];
        match rest.find('+') {
            Some(0) if rest.len() == 1 => {
                parts.push("+");
                break;
            }
            Some(pos) => {
                parts.push(&rest[..pos]);
                start += pos + 1;
            }
            None => {
                parts.push(rest);
                break;
            }
        }
    }
    if parts.is_empty() {
        return None;
    }

    let mut modifiers = 0u32;
    for part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" => modifiers |= MOD_CONTROL,
            "rawctrl" => modifiers |= MOD_RAW_CONTROL,
            "shift" => modifiers |= MOD_SHIFT,
            "alt" | "option" => modifiers |= MOD_ALT,
            "meta" | "super" | "win" => modifiers |= MOD_META,
            _ => return None,
        }
    }

    let key = *parts.last()?;
    let key_code = parse_key_name(key)?;
    Some(Chord {
        modifiers,
        key_code,
        text: format_chord(modifiers, key_code),
    })
}

fn parse_key_name(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let b = key.as_bytes()[0].to_ascii_uppercase();
        return (b > 0x20 && b < 0x7f).then_some(u32::from(b));
    }
    for (name, code) in KEY_NAMES.into_iter().chain(std::iter::once(KEY_DOWN)) {
        if name.eq_ignore_ascii_case(key) {
            return Some(code);
        }
    }
    if let Some(rest) = key.strip_prefix('F').or_else(|| key.strip_prefix('f'))
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some(WXK_F1 + n - 1);
    }
    None
}

/// Format a chord canonically (`Ctrl+Alt+Shift+Meta+Key`, matching `BACKPLANE_EMBED::FormatChord`).
pub(crate) fn format_chord(modifiers: u32, key_code: u32) -> String {
    let mut text = String::new();
    if modifiers & MOD_CONTROL != 0 {
        text.push_str("Ctrl+");
    }
    #[cfg(target_os = "macos")]
    if modifiers & MOD_RAW_CONTROL != 0 {
        text.push_str("RawCtrl+");
    }
    if modifiers & MOD_ALT != 0 {
        text.push_str("Alt+");
    }
    if modifiers & MOD_SHIFT != 0 {
        text.push_str("Shift+");
    }
    if modifiers & MOD_META != 0 {
        text.push_str("Meta+");
    }
    for (name, code) in KEY_NAMES.into_iter().chain(std::iter::once(KEY_DOWN)) {
        if code == key_code {
            text.push_str(name);
            return text;
        }
    }
    if (WXK_F1..WXK_F1 + 24).contains(&key_code) {
        text.push('F');
        text.push_str(&(key_code - WXK_F1 + 1).to_string());
        return text;
    }
    if let Some(ch) = char::from_u32(key_code) {
        text.push(ch);
    }
    text
}

/// Map a GPUI `Keystroke` (`key` name + modifier flags) to `(wx_modifiers, wx_key_code)`.
pub(crate) fn gpui_key_to_wx(
    key: &str,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
) -> Option<(u32, u32)> {
    let mut modifiers = 0u32;
    if alt {
        modifiers |= MOD_ALT;
    }
    if shift {
        modifiers |= MOD_SHIFT;
    }
    if cfg!(target_os = "macos") {
        if platform {
            modifiers |= MOD_CONTROL;
        }
        if control {
            modifiers |= MOD_RAW_CONTROL;
        }
    } else {
        if control {
            modifiers |= MOD_CONTROL;
        }
        if platform {
            modifiers |= MOD_META;
        }
    }
    let key_code = match key.to_ascii_lowercase().as_str() {
        "tab" => WXK_TAB,
        "escape" | "esc" => WXK_ESCAPE,
        "enter" | "return" => WXK_RETURN,
        "space" | " " => WXK_SPACE,
        "backspace" => WXK_BACK,
        "delete" | "del" => WXK_DELETE,
        "insert" => WXK_INSERT,
        "home" => WXK_HOME,
        "end" => WXK_END,
        "pageup" => WXK_PAGEUP,
        "pagedown" => WXK_PAGEDOWN,
        "left" => WXK_LEFT,
        "up" => WXK_UP,
        "right" => WXK_RIGHT,
        "down" => WXK_DOWN,
        other => parse_key_name(other)?,
    };
    Some((modifiers, key_code))
}

/// Encode `kiapi.backplane.embed.ReservedKey` (`Event.reserved_key`, field 11).
pub(crate) fn encode_reserved_key(index: usize, chord: &Chord) -> Vec<u8> {
    [
        events::count(1, index as u64),
        events::count(2, u64::from(chord.key_code)),
        events::count(3, u64::from(chord.modifiers)),
        events::text(5, &chord.text),
    ]
    .concat()
}

fn parse_request(request: &[u8]) -> Option<Vec<String>> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let mut chords = Vec::new();
    let mut ok = true;
    plan::fields(raw, |key, _, data| {
        if key == 10 {
            match std::str::from_utf8(data) {
                Ok(s) => chords.push(s.to_owned()),
                Err(_) => ok = false,
            }
        }
    })?;
    ok.then_some(chords)
}

pub(super) fn set(request: &[u8], probe: &Vec<u8>, queue: &events::Queue) -> Vec<u8> {
    let Some(raw_chords) = parse_request(request) else {
        return action::refusal(probe, 3, "Malformed SetReservedKeys");
    };
    match queue.set_reserved_keys(&raw_chords) {
        Ok(normalized) => {
            let body: Vec<u8> = normalized
                .iter()
                .flat_map(|c| field(1, c.as_bytes()))
                .collect();
            plan::response(probe, "kiapi.backplane.embed.SetReservedKeysResponse", &body)
        }
        Err(why) => action::refusal(probe, 3, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_parser_normalizes_and_rejects_invalid_chords() {
        let c = parse_chord("shift+cmd+tab").unwrap();
        assert_eq!(c.text, "Ctrl+Shift+Tab");
        assert_eq!(c.modifiers, MOD_CONTROL | MOD_SHIFT);
        assert_eq!(c.key_code, WXK_TAB);

        let plus = parse_chord("ctrl++").unwrap();
        assert_eq!(plus.text, "Ctrl++");
        assert_eq!(plus.key_code, u32::from(b'+'));

        let fn_key = parse_chord("Alt+Option+f12").unwrap();
        assert_eq!(fn_key.text, "Alt+F12");
        assert_eq!(fn_key.key_code, WXK_F1 + 11);

        let del = parse_chord("Super+Del").unwrap();
        assert_eq!(del.text, "Meta+Delete");
        assert_eq!(del.key_code, WXK_DELETE);

        let raw = parse_chord("RawCtrl+X").unwrap();
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(raw.text, "Ctrl+X");
            assert_eq!(raw.modifiers, MOD_CONTROL);
            assert_eq!(gpui_key_to_wx("x", true, false, false, false), Some((raw.modifiers, raw.key_code)));
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(raw.text, "RawCtrl+X");
            assert_eq!(raw.modifiers, MOD_RAW_CONTROL);
        }

        assert!(parse_chord("").is_none());
        assert!(parse_chord("Bogus+K").is_none());
        assert!(parse_chord("Ctrl+F25").is_none());
        assert!(parse_chord("Ctrl+F0").is_none());
        assert!(parse_chord("Ctrl+F1x").is_none());
        assert!(parse_chord("Ctrl+ ").is_none());
    }

    #[test]
    fn set_reserved_keys_updates_queue_and_rejects_bad_chords_atomically() {
        let queue = events::Queue::default();
        let head = [field(1, b"token"), field(2, &[8, 1])].concat();
        let probe = plan::response(&head, "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |chords: &[&str]| {
            let body: Vec<u8> = chords.iter().flat_map(|c| field(1, c.as_bytes())).collect();
            field(2, &[field(1, SET.as_bytes()), field(2, &body)].concat())
        };

        // Defaults are present in GetFramesResponse field 6.
        let mut initial = Vec::new();
        plan::fields(&queue.frames(), |k, _, data| if k == 50 {
            initial.push(String::from_utf8_lossy(data).into_owned());
        });
        assert_eq!(initial, ["Ctrl+K", "Ctrl+J", "Ctrl+Tab", "Ctrl+Shift+Tab", "Ctrl+`"]);

        // Invalid chord fails with AS_BAD_REQUEST and leaves defaults intact.
        let bad = set(&ask(&["Ctrl+K", "Nope+X"]), &probe, &queue);
        assert_eq!(part(&bad, 2).unwrap()[..2], [8, 3]);
        assert!(String::from_utf8_lossy(part(part(&bad, 2).unwrap(), 2).unwrap()).contains("cannot parse key chord 'Nope+X'"));

        // Valid replacement normalizes and updates GetFramesResponse.
        let ok = set(&ask(&["shift+control+p", "alt+esc"]), &probe, &queue);
        let any = part(&ok, 3).unwrap();
        assert!(part(any, 1).unwrap().ends_with(b"/kiapi.backplane.embed.SetReservedKeysResponse"));
        let mut out = Vec::new();
        plan::fields(part(any, 2).unwrap(), |k, _, data| if k == 10 {
            out.push(String::from_utf8_lossy(data).into_owned());
        });
        assert_eq!(out, ["Ctrl+Shift+P", "Alt+Esc"]);

        // Empty list clears all reserved keys.
        let cleared = set(&ask(&[]), &probe, &queue);
        assert!(part(part(&cleared, 3).unwrap(), 2).unwrap_or_default().is_empty());
        let mut after_clear = Vec::new();
        plan::fields(&queue.frames(), |k, _, data| if k == 50 {
            after_clear.push(String::from_utf8_lossy(data).into_owned());
        });
        assert!(after_clear.is_empty());
    }
}
