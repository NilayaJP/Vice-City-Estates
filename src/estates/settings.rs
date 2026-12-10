//! The `[estates]` section of the private settings file: the master switch and the menu keys.
//!
//! ```text
//! [estates]
//! estates_enabled = on      # default off: the mod does nothing in the game
//! menu_key   = F6           # opens and closes the menu
//! up_key     = NUMPAD8
//! down_key   = NUMPAD2
//! select_key = NUMPAD5
//! back_key   = NUMPAD4
//! wallet_limit = 0          # the most cash the game lets the player carry (credits above are refused)
//! ```
//!
//! Keys are names (`F1`..`F24`, `NUMPAD0`..`NUMPAD9`, `A`..`Z`, `0`..`9`, `HOME`, `END`,
//! `INSERT`, `DELETE`, `PAGEUP`, `PAGEDOWN`, `UP`, `DOWN`, `LEFT`, `RIGHT`) or a Windows
//! virtual-key code in hex (`0x75`).

use crate::overlay_menu::Keys;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub keys: Keys,
    /// The most cash the player can carry; `None` refuses every credit (it could be cut off).
    pub wallet_limit: Option<i64>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: false,
            keys: Keys {
                // F6: the probe keys are on the NumPad, the port's dev tools on F7 and F8
                toggle: 0x75,
                ..Keys::default()
            },
            wallet_limit: None,
        }
    }
}

const NAMED: [(&str, i32); 12] = [
    ("HOME", 0x24),
    ("END", 0x23),
    ("INSERT", 0x2D),
    ("DELETE", 0x2E),
    ("PAGEUP", 0x21),
    ("PAGEDOWN", 0x22),
    ("UP", 0x26),
    ("DOWN", 0x28),
    ("LEFT", 0x25),
    ("RIGHT", 0x27),
    ("ENTER", 0x0D),
    ("BACKSPACE", 0x08),
];

/// A key name or hex code as a virtual-key code.
pub fn key_code(text: &str) -> Option<i32> {
    let t = text.trim().to_ascii_uppercase().replace([' ', '_'], "");
    if let Some(h) = t.strip_prefix("0X") {
        return i32::from_str_radix(h, 16)
            .ok()
            .filter(|v| (1..=0xFE).contains(v));
    }
    if let Some(n) = t.strip_prefix("NUMPAD") {
        return n
            .parse::<i32>()
            .ok()
            .filter(|d| (0..=9).contains(d))
            .map(|d| 0x60 + d);
    }
    if let Some(n) = t.strip_prefix('F') {
        if let Ok(f) = n.parse::<i32>() {
            return (1..=24).contains(&f).then_some(0x6F + f);
        }
    }
    if t.len() == 1 {
        let c = t.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(i32::from(c));
        }
    }
    NAMED.iter().find(|(n, _)| *n == t).map(|(_, v)| *v)
}

/// A short readable name of a virtual-key code (for the hint line).
pub fn key_name(vk: i32) -> String {
    match vk {
        0x60..=0x69 => format!("NumPad {}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        _ => NAMED
            .iter()
            .find(|(_, v)| *v == vk)
            .map_or_else(|| format!("key {vk:#x}"), |(n, _)| n.to_string()),
    }
}

/// The hint line for these keys.
pub fn hint(k: &Keys) -> String {
    format!(
        "{} / {} move   {} select   {} back   {} close",
        key_name(k.up),
        key_name(k.down),
        key_name(k.select),
        key_name(k.back),
        key_name(k.toggle)
    )
}

/// Reads the section's lines; the notes say what was not understood.
pub fn parse(lines: &[(String, String)]) -> (Settings, Vec<String>) {
    let mut s = Settings::default();
    let mut notes = Vec::new();
    for (key, value) in lines {
        let v = value.trim();
        let on = || match v.to_ascii_lowercase().as_str() {
            "on" | "true" | "1" | "yes" => Some(true),
            "off" | "false" | "0" | "no" => Some(false),
            _ => None,
        };
        match key.as_str() {
            "estates_enabled" => match on() {
                Some(b) => s.enabled = b,
                None => notes.push(format!("[estates] estates_enabled: not on/off: {v}")),
            },
            "menu_key" | "up_key" | "down_key" | "select_key" | "back_key" => match key_code(v) {
                Some(code) => match key.as_str() {
                    "menu_key" => s.keys.toggle = code,
                    "up_key" => s.keys.up = code,
                    "down_key" => s.keys.down = code,
                    "select_key" => s.keys.select = code,
                    _ => s.keys.back = code,
                },
                None => notes.push(format!("[estates] {key}: unknown key {v}")),
            },
            "wallet_limit" => match v.parse::<i64>() {
                // the wallet is told from the bank stack by its size: no limit up there
                Ok(n) if n >= crate::money::BANK_MIN => {
                    s.wallet_limit = None;
                    notes.push(format!(
                        "[estates] wallet_limit {n}: must stay below {}, credits stay off",
                        crate::money::BANK_MIN
                    ));
                }
                Ok(n) if n > 0 => s.wallet_limit = Some(n),
                Ok(_) => s.wallet_limit = None,
                Err(_) => notes.push(format!("[estates] wallet_limit: not a whole number: {v}")),
            },
            _ => notes.push(format!("[estates] unknown key {key}")),
        }
    }
    let k = s.keys;
    let all = [k.toggle, k.up, k.down, k.select, k.back];
    if (1..all.len()).any(|i| all[..i].contains(&all[i])) {
        notes.push("[estates] two menu keys are the same: using the default keys".into());
        s.keys = Settings::default().keys;
    }
    (s, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[(&str, &str)]) -> Vec<(String, String)> {
        text.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn off_by_default_with_f6_and_the_numpad() {
        let (s, notes) = parse(&[]);
        assert!(!s.enabled && notes.is_empty());
        assert_eq!(s.keys.toggle, 0x75);
        assert_eq!(
            (s.keys.up, s.keys.down, s.keys.select, s.keys.back),
            (0x68, 0x62, 0x65, 0x64)
        );
        assert_eq!(s.wallet_limit, None);
        assert_eq!(
            hint(&s.keys),
            "NumPad 8 / NumPad 2 move   NumPad 5 select   NumPad 4 back   F6 close"
        );
    }

    #[test]
    fn keys_switch_and_limit_are_read_and_bad_lines_noted() {
        let (s, notes) = parse(&lines(&[
            ("estates_enabled", "on"),
            ("menu_key", "f10"),
            ("up_key", "0x26"),
            ("back_key", "Backspace"),
            ("wallet_limit", "20000"),
            ("select_key", "F99"),
            ("colour", "red"),
        ]));
        assert!(s.enabled);
        assert_eq!((s.keys.toggle, s.keys.up, s.keys.back), (0x79, 0x26, 0x08));
        assert_eq!(s.keys.select, 0x65, "a bad key keeps the default");
        assert_eq!(s.wallet_limit, Some(20_000));
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (s, _) = parse(&lines(&[("estates_enabled", "maybe")]));
        assert!(!s.enabled, "anything unclear stays off");
    }

    #[test]
    fn a_wallet_limit_at_the_bank_stack_size_is_refused() {
        // the wallet is told from the bank stack by its size: a limit up there would mix them
        let big = crate::money::BANK_MIN.to_string();
        let (s, notes) = parse(&lines(&[("wallet_limit", big.as_str())]));
        assert_eq!(s.wallet_limit, None);
        assert!(notes[0].contains("wallet_limit"), "{notes:?}");
        let below = (crate::money::BANK_MIN - 1).to_string();
        let (s, notes) = parse(&lines(&[("wallet_limit", below.as_str())]));
        assert_eq!(s.wallet_limit, Some(crate::money::BANK_MIN - 1));
        assert!(notes.is_empty());
    }

    #[test]
    fn the_same_key_twice_falls_back_to_the_defaults() {
        let (s, notes) = parse(&lines(&[("menu_key", "NUMPAD8")]));
        assert_eq!(s.keys, Settings::default().keys);
        assert!(notes[0].contains("same"));
    }

    #[test]
    fn key_names_round_trip() {
        for (name, code) in [
            ("NUMPAD0", 0x60),
            ("F1", 0x70),
            ("F24", 0x87),
            ("A", 0x41),
            ("7", 0x37),
            ("HOME", 0x24),
        ] {
            assert_eq!(key_code(name), Some(code), "{name}");
        }
        for bad in ["", "F0", "F25", "NUMPAD10", "0x0", "0x1FF", "SHIFTLOCK"] {
            assert_eq!(key_code(bad), None, "{bad}");
        }
        assert_eq!(key_name(0x75), "F6");
        assert_eq!(key_name(0x08), "BACKSPACE");
    }
}
