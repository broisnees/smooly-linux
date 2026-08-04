//! Turning config strings into evdev key codes.
//!
//! evdev already knows every `KEY_*` name, so this is only the friendly layer on
//! top: `CTRL+SHIFT+T` instead of `KEY_LEFTCTRL+KEY_LEFTSHIFT+KEY_T`.

use anyhow::{bail, Result};
use evdev::KeyCode;

/// A parsed key combo: modifiers to hold, and the key to tap while they are down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Combo {
    pub mods: Vec<KeyCode>,
    pub key: KeyCode,
}

fn named(name: &str) -> Option<KeyCode> {
    let n = name.trim().to_ascii_uppercase().replace(['-', ' '], "_");
    // Friendly aliases first, then evdev's own KEY_* table.
    let canon = match n.as_str() {
        "CTRL" | "CONTROL" => "KEY_LEFTCTRL",
        "SHIFT" => "KEY_LEFTSHIFT",
        "ALT" | "OPT" | "OPTION" => "KEY_LEFTALT",
        "SUPER" | "WIN" | "META" | "CMD" | "MOD" => "KEY_LEFTMETA",
        "ALTGR" => "KEY_RIGHTALT",
        "ESC" => "KEY_ESC",
        "RETURN" => "KEY_ENTER",
        "PGUP" => "KEY_PAGEUP",
        "PGDN" | "PGDOWN" => "KEY_PAGEDOWN",
        "DEL" => "KEY_DELETE",
        "INS" => "KEY_INSERT",
        "PLUS" => "KEY_EQUAL",
        "MINUS" => "KEY_MINUS",
        "SPACE" => "KEY_SPACE",
        _ => "",
    };
    if !canon.is_empty() {
        return canon.parse().ok();
    }
    if let Ok(k) = n.parse::<KeyCode>() {
        return Some(k); // already a full KEY_* / BTN_* name
    }
    format!("KEY_{n}").parse().ok()
}

/// Parse `CTRL+SHIFT+T`. The last segment is the key; everything before it is held.
pub fn parse_combo(s: &str) -> Result<Combo> {
    let parts: Vec<&str> = s
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let Some((last, mods)) = parts.split_last() else {
        bail!("empty key combo");
    };
    let key = named(last).ok_or_else(|| anyhow::anyhow!("unknown key {last:?} in combo {s:?}"))?;
    let mods = mods
        .iter()
        .map(|m| named(m).ok_or_else(|| anyhow::anyhow!("unknown modifier {m:?} in combo {s:?}")))
        .collect::<Result<Vec<_>>>()?;
    Ok(Combo { mods, key })
}

/// The key (and whether Shift is needed) that types one ASCII character.
/// Anything outside this table is skipped rather than typed wrong — a US layout is
/// the only thing an evdev-level daemon can assume.
pub fn char_to_key(c: char) -> Option<(KeyCode, bool)> {
    let (name, shift) = match c {
        'a'..='z' => {
            return Some((
                format!("KEY_{}", c.to_ascii_uppercase()).parse().ok()?,
                false,
            ))
        }
        'A'..='Z' => return Some((format!("KEY_{c}").parse().ok()?, true)),
        '0' => ("KEY_0", false),
        '1'..='9' => return Some((format!("KEY_{c}").parse().ok()?, false)),
        ' ' => ("KEY_SPACE", false),
        '\n' => ("KEY_ENTER", false),
        '\t' => ("KEY_TAB", false),
        '-' => ("KEY_MINUS", false),
        '=' => ("KEY_EQUAL", false),
        '[' => ("KEY_LEFTBRACE", false),
        ']' => ("KEY_RIGHTBRACE", false),
        '\\' => ("KEY_BACKSLASH", false),
        ';' => ("KEY_SEMICOLON", false),
        '\'' => ("KEY_APOSTROPHE", false),
        '`' => ("KEY_GRAVE", false),
        ',' => ("KEY_COMMA", false),
        '.' => ("KEY_DOT", false),
        '/' => ("KEY_SLASH", false),
        '!' => ("KEY_1", true),
        '@' => ("KEY_2", true),
        '#' => ("KEY_3", true),
        '$' => ("KEY_4", true),
        '%' => ("KEY_5", true),
        '^' => ("KEY_6", true),
        '&' => ("KEY_7", true),
        '*' => ("KEY_8", true),
        '(' => ("KEY_9", true),
        ')' => ("KEY_0", true),
        '_' => ("KEY_MINUS", true),
        '+' => ("KEY_EQUAL", true),
        '{' => ("KEY_LEFTBRACE", true),
        '}' => ("KEY_RIGHTBRACE", true),
        '|' => ("KEY_BACKSLASH", true),
        ':' => ("KEY_SEMICOLON", true),
        '"' => ("KEY_APOSTROPHE", true),
        '~' => ("KEY_GRAVE", true),
        '<' => ("KEY_COMMA", true),
        '>' => ("KEY_DOT", true),
        '?' => ("KEY_SLASH", true),
        _ => return None,
    };
    Some((name.parse().ok()?, shift))
}

/// Is this key code one of the four modifier pairs we track for wheel behaviour?
pub fn modifier_of(k: KeyCode) -> Option<Modifier> {
    Some(match k {
        KeyCode::KEY_LEFTCTRL | KeyCode::KEY_RIGHTCTRL => Modifier::Ctrl,
        KeyCode::KEY_LEFTSHIFT | KeyCode::KEY_RIGHTSHIFT => Modifier::Shift,
        KeyCode::KEY_LEFTALT | KeyCode::KEY_RIGHTALT => Modifier::Alt,
        KeyCode::KEY_LEFTMETA | KeyCode::KEY_RIGHTMETA => Modifier::Super,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Super,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_parse() {
        let c = parse_combo("CTRL+SHIFT+T").unwrap();
        assert_eq!(c.mods, vec![KeyCode::KEY_LEFTCTRL, KeyCode::KEY_LEFTSHIFT]);
        assert_eq!(c.key, KeyCode::KEY_T);

        assert_eq!(parse_combo("super+1").unwrap().key, KeyCode::KEY_1);
        assert_eq!(parse_combo("F5").unwrap().key, KeyCode::KEY_F5);
        assert_eq!(parse_combo("alt+Left").unwrap().key, KeyCode::KEY_LEFT);
        assert!(parse_combo("ctrl+nope").is_err());
        assert!(parse_combo("").is_err());
    }

    #[test]
    fn text_maps_to_keys_with_shift() {
        assert_eq!(char_to_key('a'), Some((KeyCode::KEY_A, false)));
        assert_eq!(char_to_key('A'), Some((KeyCode::KEY_A, true)));
        assert_eq!(char_to_key('@'), Some((KeyCode::KEY_2, true)));
        assert_eq!(char_to_key('.'), Some((KeyCode::KEY_DOT, false)));
        assert_eq!(char_to_key('é'), None);
    }
}
