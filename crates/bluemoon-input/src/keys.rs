//! Canonical key names -> Windows virtual keys.
//!
//! Names follow the shared grammar (Freefall-compatible, MIT): `cmd` is the
//! Windows key, `option` is Alt, `control` is Ctrl, `delete` is Backspace and
//! `forwarddelete` is the Delete key - on Windows "delete" would otherwise be
//! ambiguous, so a literal `delete` normalizes to forward-delete like Freefall.

/// A virtual-key mapping result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vk {
    pub code: u16,
    pub extended: bool,
}

/// Keys that must be sent with KEYEVENTF_EXTENDEDKEY.
const EXTENDED: &[u16] = &[
    0x2D, 0x2E, 0x24, 0x23, 0x21, 0x22, 0x25, 0x26, 0x27, 0x28, 0x90, 0x2C, 0x91, 0x5B, 0x5C, 0xA3,
    0xA5, 0xB0, 0xB1, 0xB2, 0xB3,
];

/// Normalize a key name the way the shared grammar does.
pub fn normalize(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    match n.as_str() {
        "command" | "meta" | "super" | "win" | "⌘" | "windows" => "cmd".into(),
        "rightwin" => "rightcmd".into(),
        "alt" | "opt" | "⌥" | "menu" => "option".into(),
        "ctrl" | "ctl" | "⌃" => "control".into(),
        "⇧" => "shift".into(),
        "enter" | "ret" | "↩" => "return".into(),
        "esc" => "escape".into(),
        "backspace" | "bksp" => "delete".into(),
        "del" => "forwarddelete".into(),
        "pgup" => "pageup".into(),
        "pgdn" => "pagedown".into(),
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        "spacebar" => "space".into(),
        other => other.into(),
    }
}

/// True when `name` is a modifier (a held key that changes other keys).
pub fn is_modifier(name: &str) -> bool {
    matches!(
        normalize(name).as_str(),
        "cmd" | "control" | "option" | "shift" | "fn"
    )
}

/// Map one key name to its Windows virtual key. `None` for keys Windows has
/// no equivalent of (`fn`) or unknown names.
pub fn vk(name: &str) -> Option<Vk> {
    let n = normalize(name);
    let code: u16 = match n.as_str() {
        // letters and digits
        s if s.len() == 1 && s.chars().next().unwrap().is_ascii_alphabetic() => {
            s.chars().next().unwrap().to_ascii_uppercase() as u16
        }
        s if s.len() == 1 && s.chars().next().unwrap().is_ascii_digit() => {
            s.chars().next().unwrap() as u16
        }
        // punctuation (US layout OEM keys)
        "=" => 0xBB,
        "-" => 0xBD,
        "[" => 0xDB,
        "]" => 0xDD,
        "'" => 0xDE,
        ";" => 0xBA,
        "\\" => 0xDC,
        "," => 0xBC,
        "/" => 0xBF,
        "." => 0xBE,
        "`" => 0xC0,
        // named
        "return" => 0x0D,
        "tab" => 0x09,
        "space" => 0x20,
        "delete" => 0x08,        // Backspace on Windows
        "forwarddelete" => 0x2E, // the Delete key
        "escape" => 0x1B,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "right" => 0x27,
        "up" => 0x26,
        "down" => 0x28,
        "help" => 0x2F,
        "capslock" => 0x14,
        "volumeup" => 0xAF,
        "volumedown" => 0xAE,
        "mute" => 0xAD,
        // Media transport: play/pause is one toggle key on Windows.
        "playpause" | "mediaplaypause" | "play" | "pause" => 0xB3,
        "nexttrack" | "medianext" => 0xB0,
        "prevtrack" | "mediaprev" => 0xB1,
        "stopmedia" | "mediastop" => 0xB2,
        "cmd" => 0x5B,
        "rightcmd" => 0x5C,
        "shift" => 0xA0,
        "rightshift" => 0xA1,
        "option" => 0xA4,
        "rightoption" => 0xA5,
        "control" => 0xA2,
        "rightcontrol" => 0xA3,
        s if s.starts_with('f') && s[1..].parse::<u16>().is_ok_and(|n| (1..=24).contains(&n)) => {
            0x70 + s[1..].parse::<u16>().unwrap() - 1
        }
        _ => return None,
    };
    Some(Vk {
        code,
        extended: EXTENDED.contains(&code),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_punctuation() {
        assert_eq!(vk("a").unwrap().code, 0x41);
        assert_eq!(vk("Z").unwrap().code, 0x5A);
        assert_eq!(vk("5").unwrap().code, 0x35);
        assert_eq!(vk("=").unwrap().code, 0xBB);
        assert_eq!(vk("/").unwrap().code, 0xBF);
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(vk("ctrl").unwrap().code, 0xA2);
        assert_eq!(vk("alt").unwrap().code, 0xA4);
        assert_eq!(vk("win").unwrap().code, 0x5B);
        assert_eq!(vk("enter").unwrap().code, 0x0D);
        assert_eq!(vk("esc").unwrap().code, 0x1B);
    }

    #[test]
    fn delete_is_backspace_and_forward_delete_is_the_delete_key() {
        assert_eq!(vk("delete").unwrap().code, 0x08, "Backspace");
        assert_eq!(vk("backspace").unwrap().code, 0x08);
        assert_eq!(vk("del").unwrap().code, 0x2E, "the Delete key");
        assert_eq!(vk("forwarddelete").unwrap().code, 0x2E);
        assert!(vk("forwarddelete").unwrap().extended);
    }

    #[test]
    fn function_keys() {
        assert_eq!(vk("f1").unwrap().code, 0x70);
        assert_eq!(vk("f12").unwrap().code, 0x7B);
        assert!(vk("f25").is_none());
    }

    #[test]
    fn media_transport_keys() {
        assert_eq!(vk("playpause").unwrap().code, 0xB3);
        assert_eq!(vk("play").unwrap().code, 0xB3);
        assert_eq!(vk("pause").unwrap().code, 0xB3);
        assert_eq!(vk("nexttrack").unwrap().code, 0xB0);
        assert_eq!(vk("prevtrack").unwrap().code, 0xB1);
        assert_eq!(vk("stopmedia").unwrap().code, 0xB2);
        assert!(vk("playpause").unwrap().extended);
        assert_eq!(vk("volumeup").unwrap().code, 0xAF);
    }

    #[test]
    fn fn_has_no_windows_key() {
        assert!(vk("fn").is_none());
        assert!(is_modifier("fn"));
    }

    #[test]
    fn modifiers_are_modifiers() {
        for m in ["cmd", "ctrl", "alt", "shift", "win"] {
            assert!(is_modifier(m), "{m}");
        }
        assert!(!is_modifier("a"));
        assert!(!is_modifier("return"));
    }
}
